use super::{DbDriver, DbError, ObjectKind, QueryResult, Value};
use rusqlite::types::ValueRef;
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
    fn list_objects(&mut self, kind: ObjectKind) -> Result<Vec<String>, DbError> {
        // sqlite_master'daki `type` sütununun değerleri.
        let type_name = match kind {
            ObjectKind::Table => "table",
            ObjectKind::View => "view",
            ObjectKind::Index => "index",
            ObjectKind::Trigger => "trigger",
        };
        // `sqlite_` ile başlayanlar SQLite'ın kendi iç nesneleri (örn. sqlite_autoindex_...).
        // `_` LIKE'ta "herhangi bir karakter" demek; ESCAPE ile düz alt çizgi olarak arıyoruz.
        let mut stmt = self.conn.prepare(
            "SELECT name FROM sqlite_master \
             WHERE type = ?1 AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\' \
             ORDER BY name",
        )?;
        let rows = stmt.query_map([type_name], |row| row.get(0))?;
        let names = rows.collect::<Result<Vec<String>, _>>()?;
        Ok(names)
    }

    fn query(&mut self, sql: &str) -> Result<QueryResult, DbError> {
        let mut stmt = self.conn.prepare(sql)?;
        let columns: Vec<String> = stmt.column_names().map(|name| name.to_string()).collect();
        let mut rows = Vec::new();
        let mut result = stmt.query([])?;
        while let Some(row) = result.next()? {
            let mut values = Vec::new();
            for i in 0..columns.len() {
                values.push(to_value(row.get_ref(i)?));
            }
            rows.push(values);
        }
        Ok(QueryResult { columns, rows })
    }
}

impl From<rusqlite::Error> for DbError {
    fn from(error: rusqlite::Error) -> Self {
        DbError(error.to_string())
    }
}

fn to_value(value: ValueRef<'_>) -> Value {
    match value {
        ValueRef::Null => Value::Null,
        ValueRef::Integer(n) => Value::Integer(n),
        ValueRef::Real(x) => Value::Real(x),
        ValueRef::Text(bytes) => Value::Text(String::from_utf8_lossy(bytes).into_owned()),
        ValueRef::Blob(bytes) => Value::Blob(bytes.to_vec()),
    }
}
