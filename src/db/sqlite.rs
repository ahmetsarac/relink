use super::{
    ColumnInfo, DbDriver, DbError, ForeignKeyInfo, IndexInfo, ObjectKind, QueryOutcome,
    QueryResult, RowChange, TableDetails, Value, change_sql, check_single_row,
};
use rusqlite::types::ValueRef;
use rusqlite::{Connection, InterruptHandle, OpenFlags};
use std::sync::Arc;

pub struct SqliteDriver {
    conn: Connection,
}

impl SqliteDriver {
    pub fn open(path: &str) -> Result<Self, DbError> {
        let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?; // 1) veritabanını aç
        Ok(Self { conn })
    }
}

/// SQLite'ta sorgu aynı süreçte çalışır; `interrupt` onu bir sonraki adımında durdurur.
struct SqliteCanceler(InterruptHandle);

impl super::Canceler for SqliteCanceler {
    fn cancel(&self) -> Result<(), DbError> {
        self.0.interrupt();
        Ok(())
    }
}

impl DbDriver for SqliteDriver {
    fn canceler(&self) -> Option<Arc<dyn super::Canceler>> {
        Some(Arc::new(SqliteCanceler(self.conn.get_interrupt_handle())))
    }

    fn table_ddl(&mut self, schema: &str, table: &str) -> Result<String, DbError> {
        // SQLite oluşturma SQL'ini olduğu gibi saklar: tablo, sonra index'ler ve trigger'lar.
        let quoted = super::quote_identifier(schema);
        let mut stmt = self.conn.prepare(&format!(
            "SELECT sql FROM {quoted}.sqlite_master \
             WHERE tbl_name = ?1 AND sql IS NOT NULL \
             ORDER BY type <> 'table', type <> 'view', type <> 'index', name"
        ))?;
        let parts = stmt
            .query_map([table], |row| row.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        if parts.is_empty() {
            return Err(DbError(format!("{table} bulunamadı")));
        }
        Ok(parts
            .iter()
            .map(|sql| format!("{};", sql.trim_end_matches(';')))
            .collect::<Vec<_>>()
            .join("\n\n"))
    }

    fn catalog(&mut self) -> Result<Vec<(String, String, String)>, DbError> {
        // Her tablo için `pragma_table_info` tablo-değerli fonksiyonuyla sütunlar, tek sorguda.
        let mut rows = Vec::new();
        for schema in self.list_schemas()? {
            let quoted = super::quote_identifier(&schema);
            let mut stmt = self.conn.prepare(&format!(
                "SELECT m.name, p.name FROM {quoted}.sqlite_master m \
                 JOIN pragma_table_info(m.name, ?1) p \
                 WHERE m.type IN ('table', 'view') AND m.name NOT LIKE 'sqlite\\_%' ESCAPE '\\' \
                 ORDER BY m.name, p.cid"
            ))?;
            let found = stmt.query_map([&schema], |row| {
                Ok((
                    schema.clone(),
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                ))
            })?;
            for row in found {
                rows.push(row?);
            }
        }
        Ok(rows)
    }

    fn list_schemas(&mut self) -> Result<Vec<String>, DbError> {
        // `main`: açılan dosya; ATTACH edilen veritabanları da burada görünür.
        // `temp` geçici nesneler içindir, ağaçta göstermiyoruz.
        let mut stmt = self
            .conn
            .prepare("SELECT name FROM pragma_database_list WHERE name <> 'temp' ORDER BY seq")?;
        let rows = stmt.query_map([], |row| row.get(0))?;
        Ok(rows.collect::<Result<Vec<String>, _>>()?)
    }

    fn list_objects(&mut self, schema: &str, kind: ObjectKind) -> Result<Vec<String>, DbError> {
        // sqlite_master'daki `type` sütununun değerleri.
        let type_name = match kind {
            ObjectKind::Table => "table",
            ObjectKind::View => "view",
            ObjectKind::Index => "index",
            ObjectKind::Trigger => "trigger",
        };
        // `sqlite_` ile başlayanlar SQLite'ın kendi iç nesneleri (örn. sqlite_autoindex_...).
        // `_` LIKE'ta "herhangi bir karakter" demek; ESCAPE ile düz alt çizgi olarak arıyoruz.
        // Her şemanın kendi `sqlite_master` tablosu var: `main.sqlite_master`, `diger.sqlite_master`.
        let sql = format!(
            "SELECT name FROM {}.sqlite_master \
             WHERE type = ?1 AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\' \
             ORDER BY name",
            super::quote_identifier(schema)
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map([type_name], |row| row.get(0))?;
        let names = rows.collect::<Result<Vec<String>, _>>()?;
        Ok(names)
    }

    fn describe_table(&mut self, schema: &str, table: &str) -> Result<TableDetails, DbError> {
        // pragma_* "tablo değerli fonksiyonlar": PRAGMA komutlarını SELECT ile sorgulamayı
        // sağlar, böylece tablo adını `?1` parametresiyle güvenle verebiliriz. İkinci
        // argüman şemadır (main ya da ATTACH edilmiş bir veritabanı).
        let mut stmt = self.conn.prepare(
            "SELECT name, type, \"notnull\", pk FROM pragma_table_info(?1, ?2) ORDER BY cid",
        )?;
        let columns = stmt
            .query_map([table, schema], |row| {
                let data_type: String = row.get(1)?;
                Ok(ColumnInfo {
                    name: row.get(0)?,
                    // SQLite'ta tip yazmak zorunlu değil; boşsa "(tipsiz)" diyelim.
                    data_type: if data_type.is_empty() {
                        "(tipsiz)".into()
                    } else {
                        data_type
                    },
                    nullable: row.get::<_, i64>(2)? == 0,
                    primary_key: row.get::<_, i64>(3)? > 0,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;

        let mut stmt = self.conn.prepare(
            "SELECT il.name, il.\"unique\", \
                    (SELECT group_concat(ii.name, ', ') FROM pragma_index_info(il.name, ?2) ii) \
             FROM pragma_index_list(?1, ?2) il ORDER BY il.name",
        )?;
        let indexes = stmt
            .query_map([table, schema], |row| {
                Ok(IndexInfo {
                    name: row.get(0)?,
                    unique: row.get::<_, i64>(1)? != 0,
                    columns: row.get::<_, Option<String>>(2)?.unwrap_or_default(),
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;

        // Bir yabancı anahtar birden çok sütundan oluşabilir: aynı `id`'li satırları birleştir.
        let mut stmt = self.conn.prepare(
            "SELECT id, \"table\", group_concat(\"from\", ', '), group_concat(\"to\", ', ') \
             FROM (SELECT * FROM pragma_foreign_key_list(?1, ?2) ORDER BY id, seq) \
             GROUP BY id ORDER BY id",
        )?;
        let foreign_keys = stmt
            .query_map([table, schema], |row| {
                let id: i64 = row.get(0)?;
                let target: String = row.get(1)?;
                let to: Option<String> = row.get(3)?;
                Ok(ForeignKeyInfo {
                    // SQLite yabancı anahtarlara ad vermez; sıra numarasıyla anıyoruz.
                    name: format!("fk_{id}"),
                    columns: row.get(2)?,
                    // `to` boşsa hedef tablonun birincil anahtarı kastedilir.
                    references: match to {
                        Some(to) => format!("{target}({to})"),
                        None => target,
                    },
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;

        Ok(TableDetails {
            columns,
            indexes,
            foreign_keys,
        })
    }

    fn apply_changes(
        &mut self,
        schema: &str,
        table: &str,
        _columns: &[ColumnInfo],
        changes: &[RowChange],
    ) -> Result<usize, DbError> {
        let table_ref = format!(
            "{}.{}",
            super::quote_identifier(schema),
            super::quote_identifier(table)
        );
        // Transaction `commit` edilmeden düşürülürse (örn. `?` ile erken dönüşte) otomatik
        // olarak geri alınır.
        let transaction = self.conn.transaction()?;
        let mut total = 0;
        for change in changes {
            let (sql, params) = change_sql(
                change,
                &table_ref,
                &|name| super::quote_identifier(name),
                // SQLite: ?1, ?2... Tipleri SQLite kendisi çevirir ("5" → INTEGER sütunda 5).
                &|n, _| format!("?{n}"),
                "DEFAULT VALUES",
            );
            let affected = transaction.execute(&sql, rusqlite::params_from_iter(params.iter()))?;
            check_single_row(change, affected)?;
            total += affected;
        }
        transaction.commit()?;
        Ok(total)
    }

    fn execute(&mut self, sql: &str, max_rows: usize) -> Result<QueryOutcome, DbError> {
        let mut stmt = self.conn.prepare(sql)?;

        // Sütunu olmayan ifade satır döndürmez (INSERT, UPDATE, CREATE...).
        if stmt.column_count() == 0 {
            let affected = stmt.execute([])?;
            return Ok(QueryOutcome::Affected(affected));
        }

        let columns: Vec<String> = stmt.column_names().map(|name| name.to_string()).collect();
        let mut rows = Vec::new();
        let mut truncated = false;
        let mut result = stmt.query([])?;
        while let Some(row) = result.next()? {
            if rows.len() == max_rows {
                // Sınırdan sonra hâlâ satır var: dur ve bunu bildir.
                truncated = true;
                break;
            }
            let mut values = Vec::new();
            for i in 0..columns.len() {
                values.push(to_value(row.get_ref(i)?));
            }
            rows.push(values);
        }
        Ok(QueryOutcome::Rows {
            result: QueryResult { columns, rows },
            truncated,
        })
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
