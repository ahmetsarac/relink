use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DbKind {
    Postgres,
    MySql,
    #[default]
    Sqlite,
}

impl DbKind {
    /// Ad (tablo, sütun) tırnağı: MySQL ters tırnak, diğerleri çift tırnak.
    pub fn quote_char(&self) -> char {
        match self {
            DbKind::MySql => '`',
            DbKind::Sqlite | DbKind::Postgres => '"',
        }
    }
}

impl std::fmt::Display for DbKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let text = match self {
            Self::Postgres => "PostgreSQL",
            Self::MySql => "MySQL",
            Self::Sqlite => "SQLite",
        };
        write!(f, "{}", text)
    }
}

/// Sunucuyla bağlantının şifrelenmesi (TLS/SSL). Postgres'in `sslmode` seçeneklerine karşılık gelir.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SslMode {
    /// Şifreleme yok.
    Disable,
    /// Sunucu destekliyorsa şifrele, desteklemiyorsa şifresiz devam et.
    #[default]
    Prefer,
    /// Şifreleme zorunlu; sertifika doğrulanmaz (kendinden imzalı sertifikalar da kabul).
    Require,
    /// Şifreleme zorunlu ve sertifika ile sunucu adı doğrulanır. En güvenlisi.
    VerifyFull,
}

impl SslMode {
    pub const ALL: [SslMode; 4] = [
        SslMode::Disable,
        SslMode::Prefer,
        SslMode::Require,
        SslMode::VerifyFull,
    ];

    pub fn label(self) -> &'static str {
        match self {
            SslMode::Disable => "Kapalı",
            SslMode::Prefer => "Tercih et",
            SslMode::Require => "Zorunlu",
            SslMode::VerifyFull => "Doğrula",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            SslMode::Disable => {
                "Bağlantı şifrelenmez. Yalnızca kendi bilgisayarındaki sunucular için."
            }
            SslMode::Prefer => {
                "Sunucu destekliyorsa şifrelenir, desteklemiyorsa şifresiz bağlanılır."
            }
            SslMode::Require => {
                "Şifreleme zorunlu, sertifika doğrulanmaz (kendinden imzalı olabilir)."
            }
            SslMode::VerifyFull => "Şifreleme zorunlu; sertifika ve sunucu adı doğrulanır.",
        }
    }
}

fn is_default_ssl(mode: &SslMode) -> bool {
    *mode == SslMode::default()
}

/// Diske (connections.json) yazılan bağlantı ayarları. Hangi alanların dolu olduğu türe
/// bağlıdır: SQLite için `path`, sunucu veritabanları için `host`/`port`/`database`/`user`.
///
/// `#[serde(default)]`: eski dosyalarda olmayan alanlar boş gelir; `skip_serializing_if`:
/// boş alanlar dosyaya hiç yazılmaz, dosya sade kalır.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ConnectionConfig {
    /// Kalıcı kimlik: sorgu geçmişi ve açık sekmeler bağlantıyı bununla bulur (ad
    /// değişebilir, iki bağlantı aynı adı taşıyabilir). Eski dosyalarda yoksa yüklenirken
    /// verilir.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub uid: String,
    pub name: String,
    pub kind: DbKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub database: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<String>,
    #[serde(default, skip_serializing_if = "is_default_ssl")]
    pub ssl_mode: SslMode,
    /// Şifre dosyaya YAZILMAZ; macOS Keychain'de bu anahtarla saklanır.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret_id: Option<String>,
    /// Kendi sertifika otoritesi (CA), PEM dosyası: sunucu sertifikası buna göre doğrulanır.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssl_ca: Option<String>,
    /// İstemci sertifikası (mTLS): PKCS#12 (.p12 / .pfx) dosyası. Şifresi Keychain'de.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssl_identity: Option<String>,
    /// Bağlanırken doldurulur (Keychain'den ya da formdan); dosyaya yazılmaz.
    #[serde(skip)]
    pub identity_password: Option<String>,
    /// Doluysa veritabanına bu SSH sunucusu üzerinden (tünelle) bağlanılır.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssh: Option<SshTunnel>,
}

/// SSH tüneli ayarları. `host` bir `~/.ssh/config` takma adı da olabilir; o zaman diğer
/// alanlar boş bırakılabilir.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SshTunnel {
    pub host: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<String>,
    /// Özel anahtar dosyası; boşsa ssh-agent / `~/.ssh/config` kullanılır.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_path: Option<String>,
}
