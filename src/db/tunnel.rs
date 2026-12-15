//! SSH tüneli: veritabanına bir sıçrama sunucusu (bastion) üzerinden bağlanmak.
//!
//! Tüneli sistemdeki `ssh` programı açar (`ssh -N -L yerel:hedef:port kullanıcı@sunucu`).
//! Kendi SSH kütüphanemizi kullanmak yerine bunu seçtik, çünkü böylece kullanıcının
//! `~/.ssh/config` ayarları (takma adlar, `ProxyJump`, `IdentityFile`), ssh-agent ve
//! `known_hosts` olduğu gibi çalışır. Şifre sorulmaz (`BatchMode`): anahtar ya da agent
//! gerekir.
//!
//! Tünel, onu kullanan sürücüyle birlikte yaşar: sürücü bırakılınca `ssh` süreci kapanır.

use std::io::Read;
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::{
    Canceler, ColumnInfo, DbDriver, DbError, ObjectKind, QueryOutcome, RowChange, TableDetails,
};
use crate::connection::SshTunnel;

/// Tünelin hazır olmasını en fazla bu kadar bekle.
const OPEN_TIMEOUT: Duration = Duration::from_secs(20);

pub struct Tunnel {
    child: Child,
    pub local_port: u16,
}

/// `~/` ile başlayan yolu ev klasörüne çevirir.
fn expand_home(path: &str) -> String {
    match (path.strip_prefix("~/"), std::env::var("HOME")) {
        (Some(rest), Ok(home)) => format!("{home}/{rest}"),
        _ => path.to_string(),
    }
}

/// `ssh` komutunun argümanları (test edilebilsin diye ayrı).
pub fn ssh_args(
    ssh: &SshTunnel,
    local_port: u16,
    target_host: &str,
    target_port: u16,
) -> Vec<String> {
    let mut args: Vec<String> = [
        "-N",
        "-T",
        // Yönlendirme kurulamazsa (port dolu, hedef reddetti) beklemeden çık.
        "-o",
        "ExitOnForwardFailure=yes",
        // Şifre/onay sorma: arka planda soru soracak bir terminal yok.
        "-o",
        "BatchMode=yes",
        "-o",
        "ConnectTimeout=10",
        // Boşta kalan tünel kopmasın.
        "-o",
        "ServerAliveInterval=30",
        // İlk bağlantıda sunucu anahtarını kabul et ve kaydet; değişmişse reddet.
        "-o",
        "StrictHostKeyChecking=accept-new",
        "-L",
    ]
    .iter()
    .map(|arg| arg.to_string())
    .collect();
    args.push(format!(
        "127.0.0.1:{local_port}:{target_host}:{target_port}"
    ));
    // Testler kullanıcının ~/.ssh/known_hosts dosyasına kayıt eklemesin.
    #[cfg(test)]
    if let Ok(path) = std::env::var("RELINK_TEST_KNOWN_HOSTS") {
        args.push("-o".into());
        args.push(format!("UserKnownHostsFile={path}"));
    }
    if let Some(port) = ssh.port {
        args.push("-p".into());
        args.push(port.to_string());
    }
    if let Some(key) = ssh.key_path.as_deref().filter(|key| !key.trim().is_empty()) {
        args.push("-i".into());
        args.push(expand_home(key.trim()));
        // Yalnızca bu anahtarı dene (agent'taki onlarca anahtar "çok fazla deneme"ye yol açar).
        args.push("-o".into());
        args.push("IdentitiesOnly=yes".into());
    }
    let destination = match ssh.user.as_deref().filter(|user| !user.trim().is_empty()) {
        Some(user) => format!("{}@{}", user.trim(), ssh.host.trim()),
        None => ssh.host.trim().to_string(),
    };
    args.push(destination);
    args
}

impl Tunnel {
    /// `target_host:target_port`'a (sunucunun gördüğü adres) giden bir tünel açar ve
    /// yerel uç hazır olana kadar bekler.
    pub fn open(ssh: &SshTunnel, target_host: &str, target_port: u16) -> Result<Self, DbError> {
        if ssh.host.trim().is_empty() {
            return Err(DbError("SSH sunucusu boş".into()));
        }
        // Boş bir yerel port: işletim sistemine sor, sonra bırak.
        let local_port = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .and_then(|listener| listener.local_addr())
            .map_err(|error| DbError(format!("yerel port bulunamadı: {error}")))?
            .port();
        let mut child = Command::new("/usr/bin/ssh")
            .args(ssh_args(ssh, local_port, target_host, target_port))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| DbError(format!("ssh başlatılamadı: {error}")))?;

        let address = SocketAddr::from((Ipv4Addr::LOCALHOST, local_port));
        let started = Instant::now();
        loop {
            if let Ok(Some(status)) = child.try_wait() {
                let mut stderr = String::new();
                if let Some(mut pipe) = child.stderr.take() {
                    let _ = pipe.read_to_string(&mut stderr);
                }
                let reason = stderr
                    .lines()
                    .filter(|line| {
                        !line.trim().is_empty() && !line.starts_with("Warning: Permanently added")
                    })
                    .collect::<Vec<_>>()
                    .join(" ");
                return Err(DbError(format!(
                    "SSH tüneli açılamadı ({status}): {}",
                    if reason.is_empty() {
                        "ssh beklenmedik şekilde kapandı"
                    } else {
                        &reason
                    }
                )));
            }
            if TcpStream::connect_timeout(&address, Duration::from_millis(200)).is_ok() {
                return Ok(Self { child, local_port });
            }
            if started.elapsed() > OPEN_TIMEOUT {
                let _ = child.kill();
                let _ = child.wait();
                return Err(DbError("SSH tüneli zamanında açılmadı".into()));
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    pub fn is_running(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }
}

impl Drop for Tunnel {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Tünel üzerinden açılmış bir sürücü: her işi içteki sürücüye devreder, tüneli de
/// yaşattığı sürece açık tutar.
pub struct TunneledDriver {
    pub inner: Box<dyn DbDriver>,
    pub tunnel: Tunnel,
}

impl DbDriver for TunneledDriver {
    fn list_schemas(&mut self) -> Result<Vec<String>, DbError> {
        self.inner.list_schemas()
    }
    fn list_objects(&mut self, schema: &str, kind: ObjectKind) -> Result<Vec<String>, DbError> {
        self.inner.list_objects(schema, kind)
    }
    fn describe_table(&mut self, schema: &str, table: &str) -> Result<TableDetails, DbError> {
        self.inner.describe_table(schema, table)
    }
    fn apply_changes(
        &mut self,
        schema: &str,
        table: &str,
        columns: &[ColumnInfo],
        changes: &[RowChange],
    ) -> Result<usize, DbError> {
        self.inner.apply_changes(schema, table, columns, changes)
    }
    fn execute(&mut self, sql: &str, max_rows: usize) -> Result<QueryOutcome, DbError> {
        self.inner.execute(sql, max_rows)
    }
    fn begin(&mut self) -> Result<(), DbError> {
        self.inner.begin()
    }
    fn commit(&mut self) -> Result<(), DbError> {
        self.inner.commit()
    }
    fn rollback(&mut self) -> Result<(), DbError> {
        self.inner.rollback()
    }
    fn fetch_page(
        &mut self,
        sql: &str,
        set: usize,
        offset: usize,
        limit: usize,
    ) -> Result<QueryOutcome, DbError> {
        self.inner.fetch_page(sql, set, offset, limit)
    }
    /// Tünel kapandıysa bağlantı da ölmüştür: havuz yeniden bağlanır (tünel de yeniden açılır).
    fn is_alive(&mut self) -> bool {
        self.tunnel.is_running() && self.inner.is_alive()
    }
    fn catalog(&mut self) -> Result<Vec<(String, String, String)>, DbError> {
        self.inner.catalog()
    }
    fn table_ddl(&mut self, schema: &str, table: &str) -> Result<String, DbError> {
        self.inner.table_ddl(schema, table)
    }
    fn object_kinds(&self) -> Vec<ObjectKind> {
        self.inner.object_kinds()
    }
    fn object_definition(
        &mut self,
        schema: &str,
        name: &str,
        kind: ObjectKind,
    ) -> Result<String, DbError> {
        self.inner.object_definition(schema, name, kind)
    }
    fn canceler(&self) -> Option<Arc<dyn Canceler>> {
        self.inner.canceler()
    }
    fn quote(&self, identifier: &str) -> String {
        self.inner.quote(identifier)
    }
    fn select_sql(
        &self,
        schema: &str,
        table: &str,
        filter: Option<&str>,
        order_by: Option<(&str, bool)>,
    ) -> String {
        self.inner.select_sql(schema, table, filter, order_by)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_ssh_command() {
        let ssh = SshTunnel {
            host: "bastion.example.com".into(),
            port: Some(2222),
            user: Some("deploy".into()),
            key_path: Some("/keys/id_ed25519".into()),
        };
        let args = ssh_args(&ssh, 40001, "db.internal", 5432);
        let joined = args.join(" ");
        assert!(joined.contains("-L 127.0.0.1:40001:db.internal:5432"));
        assert!(joined.contains("-p 2222"));
        assert!(joined.contains("-i /keys/id_ed25519 -o IdentitiesOnly=yes"));
        assert!(joined.ends_with("deploy@bastion.example.com"));
        // ~/.ssh/config takma adı: yalnızca ad.
        let alias = SshTunnel {
            host: "prod-bastion".into(),
            ..Default::default()
        };
        assert_eq!(ssh_args(&alias, 1, "h", 1).last().unwrap(), "prod-bastion");
    }

    #[test]
    fn failed_tunnel_reports_reason() {
        // Var olmayan bir sunucu: ssh hemen çıkar, sebebi hataya yazılır.
        let ssh = SshTunnel {
            host: "relink-nonexistent-host.invalid".into(),
            ..Default::default()
        };
        let error = Tunnel::open(&ssh, "127.0.0.1", 5432).err().unwrap();
        assert!(error.0.contains("SSH tüneli açılamadı"), "{}", error.0);
    }
}
