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
    Text(String),
    Blob(Vec<u8>),
}

impl Display for Value {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Value::Null => write!(f, "NULL"),
            Value::Integer(n) => write!(f, "{n}"),
            Value::Real(x) => write!(f, "{x}"),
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
    fn list_objects(&mut self, kind: ObjectKind) -> Result<Vec<String>, DbError>;
    /// TEK bir SQL ifadesini çalıştırır. Satır döndürüyorsa en fazla `max_rows` satır okur.
    fn execute(&mut self, sql: &str, max_rows: usize) -> Result<QueryOutcome, DbError>;
}

/// Bağlantı ayarına göre doğru sürücüyü açar. UI yalnızca bu fonksiyonu ve
/// `DbDriver` trait'ini bilir; hangi veritabanı türü olduğunu bilmez.
pub fn connect(config: &ConnectionConfig) -> Result<Box<dyn DbDriver>, DbError> {
    match config.kind {
        DbKind::Sqlite => {
            let path = config
                .path
                .as_deref()
                .ok_or_else(|| DbError("SQLite bağlantısının dosya yolu yok".to_string()))?;
            let driver = sqlite::SqliteDriver::open(path)?;
            Ok(Box::new(driver))
        }
        DbKind::Postgres | DbKind::MySql => {
            Err(DbError(format!("{} henüz desteklenmiyor", config.kind)))
        }
    }
}
