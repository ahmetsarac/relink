use super::{DbDriver, DbError};
use rusqlite::{Connection, OpenFlags};

pub struct SqliteDriver {
    conn: Connection,
}

impl SqliteDriver {
    pub fn open(path: &str) -> Result<Self, DbError> {
        let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?; // 1) veritabanını aç
        Ok(Self { conn })
    }
}

impl DbDriver for SqliteDriver {
    fn list_tables(&mut self) -> Result<Vec<String>, DbError> {
        let mut stmt = self
            .conn
            .prepare("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")?; // 2) sorguyu hazırla (SQL burada ayrıştırılır)
        let rows = stmt.query_map([], |row| row.get(0))?; // 3) çalıştır; her satırdan 0. sütunu al
        let tables = rows.collect::<Result<Vec<String>, _>>()?;
        Ok(tables)
    }
}

impl From<rusqlite::Error> for DbError {
    fn from(error: rusqlite::Error) -> Self {
        DbError(error.to_string())
    }
}
