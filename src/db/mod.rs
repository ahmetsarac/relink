pub mod sqlite;

use crate::connection::{ConnectionConfig, DbKind};

#[derive(Debug)]
pub struct DbError(pub String);

impl std::fmt::Display for DbError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

pub trait DbDriver: Send {
    fn list_tables(&mut self) -> Result<Vec<String>, DbError>;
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
