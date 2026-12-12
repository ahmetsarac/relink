pub mod pool;
pub mod postgres;
pub mod sqlite;

use std::fmt::Display;

use crate::connection::{ConnectionConfig, DbKind};

#[derive(Debug)]
pub struct DbError(pub String);

impl std::fmt::Display for DbError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

#[derive(Debug, Clone)]
pub enum Value {
    Null,
    Integer(i64),
    Real(f64),
    /// Tam hassasiyetli ondalık sayı (Postgres NUMERIC). Metin olarak tutulur ki
    /// `0.1` gibi değerler kayan noktaya çevrilip bozulmasın.
    Numeric(String),
    Text(String),
    Blob(Vec<u8>),
}

impl Display for Value {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Value::Null => write!(f, "NULL"),
            Value::Integer(n) => write!(f, "{n}"),
            Value::Real(x) => write!(f, "{x}"),
            Value::Numeric(text) => write!(f, "{text}"),
            Value::Text(s) => write!(f, "{s}"),
            Value::Blob(bytes) => write!(f, "<blob {} bayt>", bytes.len()),
        }
    }
}

#[derive(Debug, Clone)]
pub struct QueryResult {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Value>>,
}

/// Bir sorgudan en fazla bu kadar satır okunur. Grid virtualize olduğu için büyük tutabiliyoruz.
pub const ROW_LIMIT: usize = 10_000;

/// Bir SQL ifadesini çalıştırmanın sonucu.
pub enum QueryOutcome {
    /// SELECT gibi satır döndüren ifadeler. `truncated`: satır sınırına ulaşıldı, devamı var.
    Rows {
        result: QueryResult,
        truncated: bool,
    },
    /// INSERT / UPDATE / DELETE / CREATE gibi ifadeler: etkilenen satır sayısı.
    Affected(usize),
}

/// Ağaçta klasör olarak gösterilen nesne türleri.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ObjectKind {
    Table,
    View,
    Index,
    Trigger,
}

impl ObjectKind {
    /// Ağaçta bu sırayla gösterilir.
    pub const ALL: [ObjectKind; 4] = [
        ObjectKind::Table,
        ObjectKind::View,
        ObjectKind::Index,
        ObjectKind::Trigger,
    ];

    /// Klasörün ekranda görünen adı.
    pub fn label(self) -> &'static str {
        match self {
            ObjectKind::Table => "Tables",
            ObjectKind::View => "Views",
            ObjectKind::Index => "Indexes",
            ObjectKind::Trigger => "Triggers",
        }
    }
}

pub trait DbDriver: Send {
    /// Verilen türdeki nesnelerin adlarını (alfabetik) döndürür.
    /// Veritabanındaki şemalar (Postgres: `public`, `sales`...; SQLite: `main` ve
    /// varsa ATTACH edilmiş veritabanları). Ağaçta bağlantının altında görünürler.
    fn list_schemas(&mut self) -> Result<Vec<String>, DbError>;

    /// Bir şemadaki, verilen türdeki nesnelerin adlarını (alfabetik) döndürür.
    fn list_objects(&mut self, schema: &str, kind: ObjectKind) -> Result<Vec<String>, DbError>;
    /// TEK bir SQL ifadesini çalıştırır. Satır döndürüyorsa en fazla `max_rows` satır okur.
    fn execute(&mut self, sql: &str, max_rows: usize) -> Result<QueryOutcome, DbError>;

    /// Ağaçta görünen bir tablo adı için "tablonun içeriğini getir" SQL'i. Adın nasıl
    /// tırnaklanacağını (ve şema içerip içermediğini) her sürücü kendisi bilir.
    /// Bağlantı hâlâ kullanılabilir mi? Havuz, bir işlem hata verdiğinde bunu sorar:
    /// bağlantı kopmuşsa yeniden bağlanıp işlemi bir kez daha dener.
    fn is_alive(&mut self) -> bool {
        true
    }

    /// Bir tablonun içeriğini getiren SQL. Şema ve tablo adı ayrı ayrı tırnaklanır, böylece
    /// adlarında nokta, boşluk ya da tırnak olsa bile doğru çalışır.
    fn preview_sql(&self, schema: &str, table: &str) -> String {
        format!(
            "SELECT * FROM {}.{}",
            quote_identifier(schema),
            quote_identifier(table)
        )
    }
}

/// Bağlantı ayarına göre doğru sürücüyü açar. UI yalnızca bu fonksiyonu ve
/// `DbDriver` trait'ini bilir; hangi veritabanı türü olduğunu bilmez.
/// SQL tanımlayıcısını çift tırnağa alır; içindeki `"` işaretleri `""` olur. Böylece adı
/// ne olursa olsun (boşluk, tırnak, ayrılmış sözcük) güvenle sorguya konur.
pub fn quote_identifier(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// Bağlantı ayarına göre doğru sürücüyü açar. Şifre gerekiyorsa Keychain'den okunur.
pub fn connect(config: &ConnectionConfig) -> Result<Box<dyn DbDriver>, DbError> {
    let password = config
        .secret_id
        .as_deref()
        .and_then(crate::secrets::load_password);
    connect_with_password(config, password.as_deref())
}

/// `connect` ile aynı, ama şifreyi dışarıdan alır ("Bağlantıyı test et" henüz kaydedilmemiş
/// şifreyle çalışır).
pub fn connect_with_password(
    config: &ConnectionConfig,
    password: Option<&str>,
) -> Result<Box<dyn DbDriver>, DbError> {
    match config.kind {
        DbKind::Sqlite => {
            let path = config
                .path
                .as_deref()
                .ok_or_else(|| DbError("SQLite bağlantısının dosya yolu yok".to_string()))?;
            let driver = sqlite::SqliteDriver::open(path)?;
            Ok(Box::new(driver))
        }
        DbKind::Postgres => {
            let driver = postgres::PostgresDriver::connect(config, password)?;
            Ok(Box::new(driver))
        }
        DbKind::MySql => Err(DbError(format!("{} henüz desteklenmiyor", config.kind))),
    }
}
