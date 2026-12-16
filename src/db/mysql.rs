//! MySQL sürücüsü (`mysql` crate'i, senkron istemci).
//!
//! Sorgular önce "hazırlanmış ifade" (prepared statement) olarak çalıştırılır: böylece
//! değerler ikili (binary) biçimde, tipleriyle gelir. MySQL bazı komutları hazırlamayı
//! desteklemez; o zaman düz metin protokolüne düşeriz.

use std::sync::Arc;
use std::time::Duration;

use mysql::consts::{CapabilityFlags, ColumnType};
use mysql::prelude::{Protocol, Queryable};
use mysql::{Column, Conn, Opts, OptsBuilder, SslOpts, TxOpts};

use super::{
    ColumnInfo, ConstraintInfo, DbDriver, DbError, ForeignKeyInfo, ForeignLink, IndexInfo,
    ObjectKind, QueryOutcome, QueryResult, RowChange, TableDetails, Value, change_sql,
    check_single_row,
};
use crate::connection::{ConnectionConfig, SslMode};

/// MySQL'in "bu komut hazırlanamaz" hata kodu (ER_UNSUPPORTED_PS).
const UNSUPPORTED_PREPARED: u16 = 1295;
/// Kolon karakter kümesi "binary": metin değil ham bayt.
const BINARY_CHARSET: u16 = 63;
/// Sistem veritabanları ağaçta gösterilmez.
const SYSTEM_SCHEMAS: &str = "('mysql', 'information_schema', 'performance_schema', 'sys')";

pub struct MySqlDriver {
    conn: Conn,
    /// Bağlanırken kullanılan ayarlar: iptal için ikinci bir bağlantı açılırken gerekir.
    opts: Opts,
}

/// MySQL'de iptal: ikinci bir bağlantı açıp `KILL QUERY <bağlantı no>` göndermek. Bu,
/// bağlantıyı değil yalnızca çalışan sorguyu durdurur.
struct MySqlCanceler {
    opts: Opts,
    connection_id: u32,
}

impl super::Canceler for MySqlCanceler {
    fn cancel(&self) -> Result<(), DbError> {
        let mut conn = Conn::new(self.opts.clone())?;
        conn.query_drop(format!("KILL QUERY {}", self.connection_id))?;
        Ok(())
    }
}

impl From<mysql::Error> for DbError {
    fn from(error: mysql::Error) -> Self {
        match error {
            // Sunucunun kendi mesajı en anlaşılır olanı: "Table 'x' doesn't exist".
            mysql::Error::MySqlError(server) => DbError(server.message),
            other => DbError(other.to_string()),
        }
    }
}

impl MySqlDriver {
    pub fn connect(config: &ConnectionConfig, password: Option<&str>) -> Result<Self, DbError> {
        let base = OptsBuilder::new()
            .ip_or_hostname(Some(config.host.as_deref().unwrap_or("localhost")))
            .tcp_port(config.port.unwrap_or(3306))
            .user(Some(config.user.as_deref().unwrap_or("root")))
            .pass(password)
            // Veritabanı boşsa herhangi birini seçmeden bağlan.
            .db_name(config.database.as_deref().filter(|name| !name.is_empty()))
            // "localhost" yazınca Unix soketine geçmesin: Docker'daki sunucuya TCP ile gidelim.
            .prefer_socket(false)
            // UPDATE'te "değişen" değil "eşleşen" satır sayısı gelsin: değeri aynı kalan satır
            // da sayılır. Düzenlemeyi kaydederken "tam bir satır etkilendi mi?" diye bakıyoruz.
            .additional_capabilities(CapabilityFlags::CLIENT_FOUND_ROWS)
            .tcp_connect_timeout(Some(Duration::from_secs(5)));

        // Postgres'teki "Tercih et" benzeri: önce şifreli dene, olmazsa şifresiz bağlan.
        // Kendi CA'sı ve istemci sertifikası (PKCS#12) varsa ekle.
        let ca = config.ssl_ca.clone().filter(|p| !p.is_empty());
        let identity = config
            .ssl_identity
            .clone()
            .filter(|p| !p.is_empty())
            .map(|path| {
                mysql::ClientIdentity::new(std::path::PathBuf::from(path))
                    .with_password(config.identity_password.clone().unwrap_or_default())
            });
        let tls = |verify: bool| {
            SslOpts::default()
                .with_danger_accept_invalid_certs(!verify)
                .with_danger_skip_domain_validation(!verify)
                .with_root_cert_path(ca.clone().map(std::path::PathBuf::from))
                .with_client_identity(identity.clone())
        };
        let opts: Opts = match config.ssl_mode {
            SslMode::Disable => base.into(),
            SslMode::Require => base.ssl_opts(tls(false)).into(),
            SslMode::VerifyFull => base.ssl_opts(tls(true)).into(),
            SslMode::Prefer => {
                let secure: Opts = base.clone().ssl_opts(tls(false)).into();
                match Conn::new(secure.clone()) {
                    Ok(conn) => return Ok(Self { conn, opts: secure }),
                    Err(_) => base.into(),
                }
            }
        };
        let conn = Conn::new(opts.clone())?;
        Ok(Self { conn, opts })
    }

    /// Tek sütunlu (metin) bir sorgunun sonucunu listeye çevirir; `?` yerine `params` gelir.
    fn names(&mut self, sql: &str, params: Vec<String>) -> Result<Vec<String>, DbError> {
        Ok(self.conn.exec::<String, _, _>(sql, params)?)
    }

    /// Bir sonuç kümesini okur: en fazla `max_rows` satır.
    fn read<P: Protocol>(
        mut result: mysql::QueryResult<'_, '_, '_, P>,
        max_rows: usize,
    ) -> Result<QueryOutcome, DbError> {
        let columns: Vec<Column> = result.columns().as_ref().to_vec();
        if columns.is_empty() {
            return Ok(QueryOutcome::Affected(result.affected_rows() as usize));
        }
        let mut rows = Vec::new();
        let mut truncated = false;
        for row in result.by_ref() {
            if rows.len() == max_rows {
                truncated = true;
                break;
            }
            let values = row?.unwrap();
            rows.push(
                values
                    .into_iter()
                    .zip(&columns)
                    .map(|(value, column)| to_value(value, column))
                    .collect(),
            );
        }
        Ok(QueryOutcome::Rows {
            result: QueryResult {
                columns: columns.iter().map(|c| c.name_str().into_owned()).collect(),
                rows,
            },
            truncated,
        })
    }
}

impl DbDriver for MySqlDriver {
    fn canceler(&self) -> Option<Arc<dyn super::Canceler>> {
        Some(Arc::new(MySqlCanceler {
            opts: self.opts.clone(),
            connection_id: self.conn.connection_id(),
        }))
    }

    fn object_kinds(&self) -> Vec<ObjectKind> {
        let mut kinds = ObjectKind::COMMON.to_vec();
        kinds.push(ObjectKind::Function);
        kinds
    }

    fn object_definition(
        &mut self,
        schema: &str,
        name: &str,
        kind: ObjectKind,
    ) -> Result<String, DbError> {
        let qualified = format!("{}.{}", self.quote(schema), self.quote(name));
        // SHOW CREATE ... sonuçlarında tanım belli bir sütunda.
        let (sql, column) = match kind {
            ObjectKind::Table | ObjectKind::View => return self.table_ddl(schema, name),
            ObjectKind::Trigger => (format!("SHOW CREATE TRIGGER {qualified}"), 2),
            ObjectKind::Function => {
                let routine: Option<String> = self.conn.exec_first(
                    "SELECT routine_type FROM information_schema.routines \
                     WHERE routine_schema = ? AND routine_name = ?",
                    (schema, name),
                )?;
                let keyword = if routine.as_deref() == Some("PROCEDURE") {
                    "PROCEDURE"
                } else {
                    "FUNCTION"
                };
                (format!("SHOW CREATE {keyword} {qualified}"), 2)
            }
            ObjectKind::Index => {
                // Liste `tablo.index` gösteriyor: tablonun DDL'inde index de var.
                let table = name.split('.').next().unwrap_or(name);
                return self.table_ddl(schema, table);
            }
            ObjectKind::Sequence | ObjectKind::DataType => {
                return Err(DbError("MySQL'de bu nesne türü yok".into()));
            }
        };
        let row: Option<mysql::Row> = self.conn.query_first(sql)?;
        let body: Option<String> =
            row.and_then(|row| row.get::<Option<String>, usize>(column).flatten());
        body.map(|body| format!("{body};"))
            .ok_or_else(|| DbError(format!("{name} tanımı okunamadı (yetki gerekebilir)")))
    }

    fn table_ddl(&mut self, schema: &str, table: &str) -> Result<String, DbError> {
        // Tablo için ikinci sütun "Create Table", görünüm için "Create View".
        let sql = format!(
            "SHOW CREATE TABLE {}.{}",
            self.quote(schema),
            self.quote(table)
        );
        let row: Option<mysql::Row> = self.conn.query_first(sql)?;
        let ddl: Option<String> = row.and_then(|row| row.get(1));
        ddl.map(|ddl| format!("{ddl};"))
            .ok_or_else(|| DbError(format!("{table} bulunamadı")))
    }

    fn catalog(&mut self) -> Result<Vec<(String, String, String)>, DbError> {
        Ok(self.conn.query(format!(
            "SELECT table_schema, table_name, column_name FROM information_schema.columns \
             WHERE table_schema NOT IN {SYSTEM_SCHEMAS} \
             ORDER BY table_schema, table_name, ordinal_position"
        ))?)
    }

    fn list_schemas(&mut self) -> Result<Vec<String>, DbError> {
        // MySQL'de "şema" = veritabanı. Bağlanılan veritabanı en üstte.
        self.names(
            &format!(
                "SELECT schema_name FROM information_schema.schemata \
                 WHERE schema_name NOT IN {SYSTEM_SCHEMAS} \
                 ORDER BY schema_name <> COALESCE(DATABASE(), ''), schema_name"
            ),
            vec![],
        )
    }

    fn list_objects(&mut self, schema: &str, kind: ObjectKind) -> Result<Vec<String>, DbError> {
        let sql = match kind {
            ObjectKind::Table => {
                "SELECT table_name FROM information_schema.tables \
                 WHERE table_schema = ? AND table_type = 'BASE TABLE' ORDER BY table_name"
            }
            ObjectKind::View => {
                "SELECT table_name FROM information_schema.tables \
                 WHERE table_schema = ? AND table_type = 'VIEW' ORDER BY table_name"
            }
            // MySQL'de index adları tablo içinde benzersizdir (her tablonun bir PRIMARY'si
            // var); karışmasın diye `tablo.index` olarak gösteriyoruz.
            ObjectKind::Index => {
                "SELECT DISTINCT CONCAT(table_name, '.', index_name) FROM information_schema.statistics \
                 WHERE table_schema = ? ORDER BY 1"
            }
            ObjectKind::Trigger => {
                "SELECT trigger_name FROM information_schema.triggers \
                 WHERE trigger_schema = ? ORDER BY trigger_name"
            }
            ObjectKind::Function => {
                "SELECT routine_name FROM information_schema.routines \
                 WHERE routine_schema = ? ORDER BY routine_name"
            }
            ObjectKind::Sequence | ObjectKind::DataType => return Ok(Vec::new()),
        };
        self.names(sql, vec![schema.to_string()])
    }

    fn describe_table(&mut self, schema: &str, table: &str) -> Result<TableDetails, DbError> {
        let params = || vec![schema.to_string(), table.to_string()];

        let columns = self
            .conn
            .exec::<(String, String, String, String, Option<String>), _, _>(
                "SELECT column_name, column_type, is_nullable, column_key, column_default \
                 FROM information_schema.columns \
                 WHERE table_schema = ? AND table_name = ? ORDER BY ordinal_position",
                params(),
            )?
            .into_iter()
            .map(|(name, data_type, nullable, key, default)| ColumnInfo {
                name,
                data_type,
                nullable: nullable == "YES",
                primary_key: key == "PRI",
                default,
            })
            .collect();

        let indexes = self
            .conn
            .exec::<(String, i64, String), _, _>(
                "SELECT index_name, MIN(non_unique), \
                        GROUP_CONCAT(column_name ORDER BY seq_in_index SEPARATOR ', ') \
                 FROM information_schema.statistics \
                 WHERE table_schema = ? AND table_name = ? \
                 GROUP BY index_name ORDER BY index_name",
                params(),
            )?
            .into_iter()
            .map(|(name, non_unique, columns)| IndexInfo {
                name,
                unique: non_unique == 0,
                columns,
            })
            .collect();

        // Her satır anahtarın bir sütunu; aynı adlı art arda satırlar tek anahtardır.
        let rows = self
            .conn
            .exec::<(String, String, String, String, String), _, _>(
                "SELECT constraint_name, column_name, \
                        referenced_table_schema, referenced_table_name, referenced_column_name \
                 FROM information_schema.key_column_usage \
                 WHERE table_schema = ? AND table_name = ? AND referenced_table_name IS NOT NULL \
                 ORDER BY constraint_name, ordinal_position",
                params(),
            )?;
        let mut links: Vec<(String, ForeignLink)> = Vec::new();
        for (name, column, target_schema, target_table, target_column) in rows {
            if links.last().is_none_or(|(last, _)| *last != name) {
                let link = ForeignLink {
                    target_schema,
                    target_table,
                    ..Default::default()
                };
                links.push((name, link));
            }
            if let Some((_, link)) = links.last_mut() {
                link.columns.push(column);
                link.target_columns.push(target_column);
            }
        }
        let foreign_keys = links
            .into_iter()
            .map(|(name, link)| {
                // Başka bir veritabanındaki tabloya bağlanıyorsa adını da yaz.
                let target = if link.target_schema == schema {
                    link.target_table.clone()
                } else {
                    format!("{}.{}", link.target_schema, link.target_table)
                };
                ForeignKeyInfo {
                    name,
                    columns: link.columns.join(", "),
                    references: format!("{target}({})", link.target_columns.join(", ")),
                    link,
                }
            })
            .collect();

        // UNIQUE ve CHECK kısıtları (CHECK, MySQL 8.0.16'dan beri).
        let constraints = self
            .conn
            .exec::<(String, String, Option<String>, Option<String>), _, _>(
                "SELECT tc.constraint_name, tc.constraint_type, cc.check_clause, \
                        GROUP_CONCAT(kcu.column_name ORDER BY kcu.ordinal_position SEPARATOR ', ') \
                 FROM information_schema.table_constraints tc \
                 LEFT JOIN information_schema.check_constraints cc \
                   ON cc.constraint_schema = tc.constraint_schema \
                  AND cc.constraint_name = tc.constraint_name \
                 LEFT JOIN information_schema.key_column_usage kcu \
                   ON kcu.constraint_schema = tc.constraint_schema \
                  AND kcu.table_name = tc.table_name \
                  AND kcu.constraint_name = tc.constraint_name \
                 WHERE tc.table_schema = ? AND tc.table_name = ? \
                   AND tc.constraint_type IN ('UNIQUE', 'CHECK') \
                 GROUP BY tc.constraint_name, tc.constraint_type, cc.check_clause \
                 ORDER BY tc.constraint_type, tc.constraint_name",
                params(),
            )?
            .into_iter()
            .map(|(name, kind, check, columns)| ConstraintInfo {
                name,
                definition: match (check, columns) {
                    (Some(check), _) => check,
                    (None, Some(columns)) => format!("({columns})"),
                    _ => String::new(),
                },
                kind,
            })
            .collect();

        Ok(TableDetails {
            columns,
            indexes,
            foreign_keys,
            constraints,
        })
    }

    fn apply_changes(
        &mut self,
        schema: &str,
        table: &str,
        _columns: &[ColumnInfo],
        changes: &[RowChange],
    ) -> Result<usize, DbError> {
        let table_ref = format!("{}.{}", self.quote(schema), self.quote(table));
        let quote = |name: &str| format!("`{}`", name.replace('`', "``"));
        let mut transaction = self.conn.start_transaction(TxOpts::default())?;
        let mut total = 0;
        for change in changes {
            // MySQL metin parametrelerini sütun tipine kendisi çevirir.
            let (sql, params) = change_sql(
                change,
                &table_ref,
                &quote,
                &|_, _| "?".into(),
                "() VALUES ()",
            );
            let params: Vec<mysql::Value> = params.into_iter().map(mysql::Value::from).collect();
            transaction.exec_drop(&sql, params)?;
            let affected = transaction.affected_rows() as usize;
            check_single_row(change, affected)?;
            total += affected;
        }
        transaction.commit()?;
        Ok(total)
    }

    fn execute(&mut self, sql: &str, max_rows: usize) -> Result<QueryOutcome, DbError> {
        match self.conn.prep(sql) {
            Ok(statement) => {
                let result = self.conn.exec_iter(&statement, ())?;
                Self::read(result, max_rows)
            }
            // Hazırlanamayan komut: düz metin protokolüyle çalıştır (değerler metin gelir).
            Err(mysql::Error::MySqlError(error)) if error.code == UNSUPPORTED_PREPARED => {
                let result = self.conn.query_iter(sql)?;
                Self::read(result, max_rows)
            }
            Err(error) => Err(error.into()),
        }
    }

    fn is_alive(&mut self) -> bool {
        self.conn.ping().is_ok()
    }

    /// MySQL adları ters tırnakla (`) tırnaklar; içindeki ` işareti ikilenir.
    fn quote(&self, identifier: &str) -> String {
        format!("`{}`", identifier.replace('`', "``"))
    }
}

/// Bir hücreyi sütunun tipine göre bizim `Value`'muza çevirir.
fn to_value(value: mysql::Value, column: &Column) -> Value {
    use mysql::Value as My;
    match value {
        My::NULL => Value::Null,
        My::Int(n) => Value::Integer(n),
        // i64'e sığmayan çok büyük işaretsiz sayılar metin olarak (hassasiyet kaybolmasın).
        My::UInt(n) => i64::try_from(n)
            .map(Value::Integer)
            .unwrap_or_else(|_| Value::Numeric(n.to_string())),
        My::Float(x) => Value::Real(x.into()),
        My::Double(x) => Value::Real(x),
        My::Date(year, month, day, hour, minute, second, micros) => {
            let date = format!("{year:04}-{month:02}-{day:02}");
            if column.column_type() == ColumnType::MYSQL_TYPE_DATE {
                Value::Text(date)
            } else if micros == 0 {
                Value::Text(format!("{date} {hour:02}:{minute:02}:{second:02}"))
            } else {
                Value::Text(format!(
                    "{date} {hour:02}:{minute:02}:{second:02}.{micros:06}"
                ))
            }
        }
        My::Time(negative, days, hours, minutes, seconds, micros) => {
            let sign = if negative { "-" } else { "" };
            let hours = days * 24 + u32::from(hours);
            let mut text = format!("{sign}{hours:02}:{minutes:02}:{seconds:02}");
            if micros != 0 {
                text.push_str(&format!(".{micros:06}"));
            }
            Value::Text(text)
        }
        My::Bytes(bytes) => match column.column_type() {
            ColumnType::MYSQL_TYPE_NEWDECIMAL | ColumnType::MYSQL_TYPE_DECIMAL => {
                Value::Numeric(String::from_utf8_lossy(&bytes).into_owned())
            }
            // JSON sütunları "binary" karakter kümesiyle işaretli ama içerik metin.
            ColumnType::MYSQL_TYPE_JSON => {
                Value::Text(String::from_utf8_lossy(&bytes).into_owned())
            }
            // BLOB / VARBINARY gibi ham bayt sütunları.
            ColumnType::MYSQL_TYPE_TINY_BLOB
            | ColumnType::MYSQL_TYPE_MEDIUM_BLOB
            | ColumnType::MYSQL_TYPE_LONG_BLOB
            | ColumnType::MYSQL_TYPE_BLOB
            | ColumnType::MYSQL_TYPE_VAR_STRING
            | ColumnType::MYSQL_TYPE_STRING
            | ColumnType::MYSQL_TYPE_VARCHAR
                if column.character_set() == BINARY_CHARSET =>
            {
                Value::Blob(bytes)
            }
            _ => Value::Text(String::from_utf8_lossy(&bytes).into_owned()),
        },
    }
}
