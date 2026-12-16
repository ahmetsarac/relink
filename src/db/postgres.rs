//! PostgreSQL sürücüsü (`postgres` crate'i, senkron istemci).
//!
//! Satırlar "ikili" (binary) biçimde gelir; her sütunun tipine bakıp Rust tipine çeviririz.
//! Bilmediğimiz bir tip gelirse çökmek yerine `<tip_adı>` gösteririz.

use std::error::Error;
use std::sync::Arc;
use std::time::Duration;

use postgres::config::SslMode as PgSslMode;
use postgres::types::{FromSql, Type};
use postgres::{CancelToken, Client, Config, NoTls, Row};
use postgres_native_tls::MakeTlsConnector;

use super::{
    ColumnInfo, ConstraintInfo, DbDriver, DbError, ForeignKeyInfo, ForeignLink, IndexInfo,
    ObjectKind, QueryOutcome, QueryResult, RowChange, TableDetails, Value, change_sql,
    check_single_row, quote_identifier,
};
use crate::connection::{ConnectionConfig, SslMode};

pub struct PostgresDriver {
    client: Client,
    tls: Option<native_tls::TlsConnector>,
    /// Elle açılmış bir işlem var: sorgular kendi küçük işlemleriyle sarılmaz (sarılsaydı
    /// sarmalayıcının COMMIT'i kullanıcının işlemini erkenden onaylardı).
    in_transaction: bool,
}

/// Postgres'te iptal, sunucuya ayrı bir kısa bağlantıyla gönderilen "şu işlemi durdur"
/// isteğidir. Asıl bağlantıyla aynı şifreleme ayarı kullanılır.
struct PgCanceler {
    token: CancelToken,
    /// Asıl bağlantının TLS bağlayıcısı (yoksa şifresiz).
    tls: Option<native_tls::TlsConnector>,
}

impl super::Canceler for PgCanceler {
    fn cancel(&self) -> Result<(), DbError> {
        match &self.tls {
            None => self.token.cancel_query(NoTls)?,
            Some(tls) => self
                .token
                .cancel_query(MakeTlsConnector::new(tls.clone()))?,
        }
        Ok(())
    }
}

impl PostgresDriver {
    pub fn connect(config: &ConnectionConfig, password: Option<&str>) -> Result<Self, DbError> {
        let mut pg = Config::new();
        pg.host(config.host.as_deref().unwrap_or("localhost"))
            .port(config.port.unwrap_or(5432))
            .user(config.user.as_deref().unwrap_or("postgres"))
            .dbname(config.database.as_deref().unwrap_or("postgres"))
            .application_name(crate::app_info::APP_NAME)
            .connect_timeout(Duration::from_secs(5));
        if let Some(password) = password {
            pg.password(password);
        }

        // TLS: Postgres'in kendi sslmode seçeneği "şifreleme olsun mu?" sorusunu, bizim
        // bağlayıcımız (connector) ise "sertifikaya güvenelim mi?" sorusunu cevaplar.
        let (pg_mode, verify) = match config.ssl_mode {
            SslMode::Disable => (PgSslMode::Disable, false),
            SslMode::Prefer => (PgSslMode::Prefer, false),
            SslMode::Require => (PgSslMode::Require, false),
            SslMode::VerifyFull => (PgSslMode::Require, true),
        };
        pg.ssl_mode(pg_mode);

        let tls = if config.ssl_mode == SslMode::Disable {
            None
        } else {
            Some(super::native_tls_connector(config, verify)?)
        };
        let client = match &tls {
            None => pg.connect(NoTls)?,
            Some(tls) => pg.connect(MakeTlsConnector::new(tls.clone()))?,
        };
        Ok(Self {
            client,
            tls,
            in_transaction: false,
        })
    }

    /// Tek sütunlu (metin) sorgu sonucunu listeye çevirir. `$1` parametresi şema adıdır.
    fn names(&mut self, sql: &str, schema: Option<&str>) -> Result<Vec<String>, DbError> {
        let rows = match schema {
            Some(schema) => self.client.query(sql, &[&schema])?,
            None => self.client.query(sql, &[])?,
        };
        Ok(rows.iter().map(|row| row.get::<_, String>(0)).collect())
    }
}

/// Adı yalnızca gerekirse tırnaklar: küçük harf, rakam ve `_` ise olduğu gibi (pg_dump gibi).
fn pg_ident(name: &str) -> String {
    let plain = name
        .chars()
        .next()
        .is_some_and(|ch| ch.is_ascii_lowercase() || ch == '_')
        && name
            .chars()
            .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '_');
    if plain {
        name.to_string()
    } else {
        quote_identifier(name)
    }
}

impl From<postgres::Error> for DbError {
    fn from(error: postgres::Error) -> Self {
        // Sunucunun kendi mesajı (örn. `relation "x" does not exist`) en anlaşılır olanı.
        if let Some(db) = error.as_db_error() {
            return DbError(db.message().to_string());
        }
        // Bağlantı/TLS hatalarında asıl sebep zincirin altında: "error performing TLS
        // handshake" tek başına anlatmıyor, altındaki "certificate was not trusted" anlatıyor.
        let mut message = error.to_string();
        let mut source = std::error::Error::source(&error);
        while let Some(cause) = source {
            let cause_text = cause.to_string();
            if !message.contains(&cause_text) {
                message.push_str(": ");
                message.push_str(&cause_text);
            }
            source = cause.source();
        }
        DbError(message)
    }
}

impl DbDriver for PostgresDriver {
    fn canceler(&self) -> Option<Arc<dyn super::Canceler>> {
        Some(Arc::new(PgCanceler {
            token: self.client.cancel_token(),
            tls: self.tls.clone(),
        }))
    }

    fn object_kinds(&self) -> Vec<ObjectKind> {
        let mut kinds = ObjectKind::COMMON.to_vec();
        kinds.extend([
            ObjectKind::Sequence,
            ObjectKind::Function,
            ObjectKind::DataType,
        ]);
        kinds
    }

    fn object_definition(
        &mut self,
        schema: &str,
        name: &str,
        kind: ObjectKind,
    ) -> Result<String, DbError> {
        let qualified = format!("{}.{}", pg_ident(schema), pg_ident(name));
        let not_found = || DbError(format!("{name} bulunamadı"));
        match kind {
            ObjectKind::Table | ObjectKind::View => self.table_ddl(schema, name),
            ObjectKind::Index => {
                let row = self.client.query_opt(
                    "SELECT indexdef FROM pg_indexes WHERE schemaname = $1 AND indexname = $2",
                    &[&schema, &name],
                )?;
                row.map(|row| format!("{};", row.get::<_, String>(0)))
                    .ok_or_else(not_found)
            }
            ObjectKind::Trigger => {
                let rows = self.client.query(
                    "SELECT pg_get_triggerdef(t.oid, true) FROM pg_trigger t \
                     JOIN pg_class c ON c.oid = t.tgrelid \
                     JOIN pg_namespace n ON n.oid = c.relnamespace \
                     WHERE n.nspname = $1 AND t.tgname = $2 AND NOT t.tgisinternal",
                    &[&schema, &name],
                )?;
                let defs: Vec<String> = rows
                    .iter()
                    .map(|row| format!("{};", row.get::<_, String>(0)))
                    .collect();
                if defs.is_empty() {
                    return Err(not_found());
                }
                Ok(defs.join("\n\n"))
            }
            ObjectKind::Function => {
                let rows = self.client.query(
                    "SELECT pg_get_functiondef(p.oid) FROM pg_proc p \
                     JOIN pg_namespace n ON n.oid = p.pronamespace \
                     WHERE n.nspname = $1 AND p.proname = $2 AND p.prokind IN ('f', 'p') \
                     ORDER BY p.oid",
                    &[&schema, &name],
                )?;
                let defs: Vec<String> = rows
                    .iter()
                    .map(|row| format!("{};", row.get::<_, String>(0).trim_end()))
                    .collect();
                if defs.is_empty() {
                    return Err(not_found());
                }
                Ok(defs.join("\n\n"))
            }
            ObjectKind::Sequence => {
                let row = self
                    .client
                    .query_opt(
                        "SELECT data_type::text, start_value, increment_by, min_value, max_value, \
                                cache_size, cycle \
                         FROM pg_sequences WHERE schemaname = $1 AND sequencename = $2",
                        &[&schema, &name],
                    )?
                    .ok_or_else(not_found)?;
                let data_type: String = row.get(0);
                let (start, step, min, max, cache): (i64, i64, i64, i64, i64) =
                    (row.get(1), row.get(2), row.get(3), row.get(4), row.get(5));
                let cycle: bool = row.get(6);
                Ok(format!(
                    "CREATE SEQUENCE {qualified}\n    AS {data_type}\n    START WITH {start}\n    \
                     INCREMENT BY {step}\n    MINVALUE {min}\n    MAXVALUE {max}\n    CACHE {cache}{};",
                    if cycle { "\n    CYCLE" } else { "" }
                ))
            }
            ObjectKind::DataType => {
                let row = self
                    .client
                    .query_opt(
                        "SELECT t.oid, t.typtype::text, format_type(t.typbasetype, t.typtypmod), \
                                t.typnotnull, t.typdefault, t.typrelid \
                         FROM pg_type t JOIN pg_namespace n ON n.oid = t.typnamespace \
                         WHERE n.nspname = $1 AND t.typname = $2",
                        &[&schema, &name],
                    )?
                    .ok_or_else(not_found)?;
                let oid: u32 = row.get(0);
                let kind: String = row.get(1);
                match kind.as_str() {
                    "e" => {
                        let labels: Vec<String> = self
                            .client
                            .query(
                                "SELECT enumlabel::text FROM pg_enum WHERE enumtypid = $1::oid \
                                 ORDER BY enumsortorder",
                                &[&oid],
                            )?
                            .iter()
                            .map(|row| format!("'{}'", row.get::<_, String>(0).replace('\'', "''")))
                            .collect();
                        Ok(format!(
                            "CREATE TYPE {qualified} AS ENUM (\n    {}\n);",
                            labels.join(",\n    ")
                        ))
                    }
                    "d" => {
                        let base: String = row.get(2);
                        let not_null: bool = row.get(3);
                        let default: Option<String> = row.get(4);
                        let checks: Vec<String> = self
                            .client
                            .query(
                                "SELECT conname::text, pg_get_constraintdef(oid, true) FROM pg_constraint \
                                 WHERE contypid = $1::oid ORDER BY conname",
                                &[&oid],
                            )?
                            .iter()
                            .map(|row| {
                                format!("\n    CONSTRAINT {} {}", pg_ident(&row.get::<_, String>(0)), row.get::<_, String>(1))
                            })
                            .collect();
                        Ok(format!(
                            "CREATE DOMAIN {qualified} AS {base}{}{}{};",
                            default
                                .map(|d| format!("\n    DEFAULT {d}"))
                                .unwrap_or_default(),
                            if not_null { "\n    NOT NULL" } else { "" },
                            checks.concat()
                        ))
                    }
                    _ => {
                        let relid: u32 = row.get(5);
                        let fields: Vec<String> = self
                            .client
                            .query(
                                "SELECT attname::text, format_type(atttypid, atttypmod) FROM pg_attribute \
                                 WHERE attrelid = $1::oid AND attnum > 0 AND NOT attisdropped ORDER BY attnum",
                                &[&relid],
                            )?
                            .iter()
                            .map(|row| format!("{} {}", pg_ident(&row.get::<_, String>(0)), row.get::<_, String>(1)))
                            .collect();
                        Ok(format!(
                            "CREATE TYPE {qualified} AS (\n    {}\n);",
                            fields.join(",\n    ")
                        ))
                    }
                }
            }
        }
    }

    fn table_ddl(&mut self, schema: &str, table: &str) -> Result<String, DbError> {
        // Postgres'in hazır "SHOW CREATE TABLE"ı yok: katalogdan kuruyoruz.
        let found = self.client.query_opt(
            "SELECT c.oid, c.relkind::text FROM pg_class c \
             JOIN pg_namespace n ON n.oid = c.relnamespace \
             WHERE n.nspname = $1 AND c.relname = $2",
            &[&schema, &table],
        )?;
        let Some(found) = found else {
            return Err(DbError(format!("{table} bulunamadı")));
        };
        let oid: u32 = found.get(0);
        let kind: String = found.get(1);
        let name = format!("{}.{}", pg_ident(schema), pg_ident(table));

        // Görünüm / materialized view: tanımı olduğu gibi.
        if kind == "v" || kind == "m" {
            let row = self
                .client
                .query_one("SELECT pg_get_viewdef($1::oid, true)", &[&oid])?;
            let body: String = row.get(0);
            let keyword = if kind == "m" {
                "MATERIALIZED VIEW"
            } else {
                "VIEW"
            };
            return Ok(format!(
                "CREATE {keyword} {name} AS\n{};",
                body.trim_end().trim_end_matches(';')
            ));
        }

        let mut lines = Vec::new();
        for row in self.client.query(
            "SELECT a.attname::text, format_type(a.atttypid, a.atttypmod), a.attnotnull, \
                    pg_get_expr(d.adbin, d.adrelid), a.attidentity::text, a.attgenerated::text \
             FROM pg_attribute a \
             LEFT JOIN pg_attrdef d ON d.adrelid = a.attrelid AND d.adnum = a.attnum \
             WHERE a.attrelid = $1::oid AND a.attnum > 0 AND NOT a.attisdropped \
             ORDER BY a.attnum",
            &[&oid],
        )? {
            let column: String = row.get(0);
            let data_type: String = row.get(1);
            let not_null: bool = row.get(2);
            let default: Option<String> = row.get(3);
            let identity: String = row.get(4);
            let generated: String = row.get(5);
            let mut line = format!("    {} {data_type}", pg_ident(&column));
            match (identity.as_str(), generated.as_str(), default) {
                ("a", _, _) => line.push_str(" GENERATED ALWAYS AS IDENTITY"),
                ("d", _, _) => line.push_str(" GENERATED BY DEFAULT AS IDENTITY"),
                (_, "s", Some(expr)) => {
                    line.push_str(&format!(" GENERATED ALWAYS AS ({expr}) STORED"))
                }
                (_, _, Some(expr)) => line.push_str(&format!(" DEFAULT {expr}")),
                _ => {}
            }
            if not_null && identity.is_empty() {
                line.push_str(" NOT NULL");
            }
            lines.push(line);
        }
        // Kısıtlar: birincil anahtar, benzersiz, yabancı anahtar, check.
        for row in self.client.query(
            "SELECT conname::text, pg_get_constraintdef(oid, true) FROM pg_constraint \
             WHERE conrelid = $1::oid \
             ORDER BY position(contype::text in 'pufcx'), conname",
            &[&oid],
        )? {
            let constraint: String = row.get(0);
            let definition: String = row.get(1);
            lines.push(format!(
                "    CONSTRAINT {} {definition}",
                pg_ident(&constraint)
            ));
        }
        let mut ddl = format!("CREATE TABLE {name} (\n{}\n);", lines.join(",\n"));

        // Kısıtlara ait olmayan index'ler.
        for row in self.client.query(
            "SELECT pg_get_indexdef(i.indexrelid) FROM pg_index i \
             WHERE i.indrelid = $1::oid \
               AND NOT EXISTS (SELECT 1 FROM pg_constraint c WHERE c.conindid = i.indexrelid) \
             ORDER BY i.indexrelid",
            &[&oid],
        )? {
            let index: String = row.get(0);
            ddl.push_str(&format!("\n\n{index};"));
        }
        // Yorumlar.
        let table_comment = self
            .client
            .query_one("SELECT obj_description($1::oid, 'pg_class')", &[&oid])?;
        if let Some(comment) = table_comment.get::<_, Option<String>>(0) {
            ddl.push_str(&format!(
                "\n\nCOMMENT ON TABLE {name} IS '{}';",
                comment.replace('\'', "''")
            ));
        }
        for row in self.client.query(
            "SELECT a.attname::text, col_description($1::oid, a.attnum) FROM pg_attribute a \
             WHERE a.attrelid = $1::oid AND a.attnum > 0 AND NOT a.attisdropped \
               AND col_description($1::oid, a.attnum) IS NOT NULL ORDER BY a.attnum",
            &[&oid],
        )? {
            let column: String = row.get(0);
            let comment: String = row.get(1);
            ddl.push_str(&format!(
                "\nCOMMENT ON COLUMN {name}.{} IS '{}';",
                pg_ident(&column),
                comment.replace('\'', "''")
            ));
        }
        Ok(ddl)
    }

    fn catalog(&mut self) -> Result<Vec<(String, String, String)>, DbError> {
        // information_schema adları `sql_identifier` tipinde gelir; metne çeviriyoruz.
        let rows = self.client.query(
            "SELECT table_schema::text, table_name::text, column_name::text \
             FROM information_schema.columns \
             WHERE table_schema NOT IN ('pg_catalog', 'information_schema') \
               AND table_schema NOT LIKE 'pg\\_%' \
             ORDER BY table_schema, table_name, ordinal_position",
            &[],
        )?;
        Ok(rows
            .iter()
            .map(|row| (row.get(0), row.get(1), row.get(2)))
            .collect())
    }

    fn list_schemas(&mut self) -> Result<Vec<String>, DbError> {
        // pg_namespace: tüm şemalar. `pg_` ile başlayanlar ve information_schema sistemin.
        // `public` en üstte, gerisi alfabetik.
        self.names(
            "SELECT nspname::text FROM pg_namespace \
             WHERE nspname NOT LIKE 'pg\\_%' AND nspname <> 'information_schema' \
             ORDER BY nspname <> 'public', nspname",
            None,
        )
    }

    fn list_objects(&mut self, schema: &str, kind: ObjectKind) -> Result<Vec<String>, DbError> {
        // Şema adı SQL'e metin olarak eklenmez, `$1` parametresiyle gönderilir.
        let sql = match kind {
            ObjectKind::Table => {
                "SELECT table_name::text FROM information_schema.tables \
                 WHERE table_type = 'BASE TABLE' AND table_schema = $1 ORDER BY 1"
            }
            ObjectKind::View => {
                "SELECT table_name::text FROM information_schema.views \
                 WHERE table_schema = $1 ORDER BY 1"
            }
            ObjectKind::Index => {
                "SELECT indexname::text FROM pg_indexes WHERE schemaname = $1 ORDER BY 1"
            }
            // DISTINCT: aynı trigger her olay (INSERT/UPDATE...) için ayrı satır döner.
            ObjectKind::Trigger => {
                "SELECT DISTINCT trigger_name::text FROM information_schema.triggers \
                 WHERE trigger_schema = $1 ORDER BY 1"
            }
            ObjectKind::Sequence => {
                "SELECT c.relname::text FROM pg_class c \
                 JOIN pg_namespace n ON n.oid = c.relnamespace \
                 WHERE n.nspname = $1 AND c.relkind = 'S' ORDER BY 1"
            }
            // Aşırı yüklenmiş (aynı adlı) fonksiyonlar tek satır.
            ObjectKind::Function => {
                "SELECT DISTINCT p.proname::text FROM pg_proc p \
                 JOIN pg_namespace n ON n.oid = p.pronamespace \
                 WHERE n.nspname = $1 AND p.prokind IN ('f', 'p') ORDER BY 1"
            }
            // Kullanıcı tipleri: enum, domain, bileşik (tablo satır tipleri hariç).
            ObjectKind::DataType => {
                "SELECT t.typname::text FROM pg_type t \
                 JOIN pg_namespace n ON n.oid = t.typnamespace \
                 LEFT JOIN pg_class c ON c.oid = t.typrelid \
                 WHERE n.nspname = $1 \
                   AND (t.typtype IN ('e', 'd') OR (t.typtype = 'c' AND c.relkind = 'c')) \
                 ORDER BY 1"
            }
        };
        self.names(sql, Some(schema))
    }

    fn describe_table(&mut self, schema: &str, table: &str) -> Result<TableDetails, DbError> {
        // Sistem kataloğundan (pg_catalog) okuyoruz: information_schema'dan daha ayrıntılı
        // (örn. `varchar(120)` gibi tam tip yazımı) ve daha hızlı.
        let columns = self
            .client
            .query(
                "SELECT a.attname::text, format_type(a.atttypid, a.atttypmod), \
                        NOT a.attnotnull, \
                        EXISTS (SELECT 1 FROM pg_index i \
                                WHERE i.indrelid = c.oid AND i.indisprimary \
                                  AND a.attnum = ANY (i.indkey)), \
                        pg_get_expr(d.adbin, d.adrelid) \
                 FROM pg_attribute a \
                 JOIN pg_class c ON c.oid = a.attrelid \
                 JOIN pg_namespace n ON n.oid = c.relnamespace \
                 LEFT JOIN pg_attrdef d ON d.adrelid = a.attrelid AND d.adnum = a.attnum \
                 WHERE n.nspname = $1 AND c.relname = $2 \
                   AND a.attnum > 0 AND NOT a.attisdropped \
                 ORDER BY a.attnum",
                &[&schema, &table],
            )?
            .iter()
            .map(|row| ColumnInfo {
                name: row.get(0),
                data_type: row.get(1),
                nullable: row.get(2),
                primary_key: row.get(3),
                default: row.get(4),
            })
            .collect();

        let indexes = self
            .client
            .query(
                "SELECT ic.relname::text, ix.indisunique, \
                        array_to_string(ARRAY( \
                          SELECT pg_get_indexdef(ix.indexrelid, k + 1, true) \
                          FROM generate_subscripts(ix.indkey, 1) AS k ORDER BY k), ', ') \
                 FROM pg_index ix \
                 JOIN pg_class ic ON ic.oid = ix.indexrelid \
                 JOIN pg_class c ON c.oid = ix.indrelid \
                 JOIN pg_namespace n ON n.oid = c.relnamespace \
                 WHERE n.nspname = $1 AND c.relname = $2 \
                 ORDER BY 1",
                &[&schema, &table],
            )?
            .iter()
            .map(|row| IndexInfo {
                name: row.get(0),
                unique: row.get(1),
                columns: row.get(2),
            })
            .collect();

        // Sütun adlarını sıralarıyla birleştirmek için `unnest ... WITH ORDINALITY`.
        let foreign_keys = self
            .client
            .query(
                "SELECT con.conname::text, \
                        (SELECT array_agg(a.attname::text ORDER BY k.ord) \
                         FROM unnest(con.conkey) WITH ORDINALITY AS k(num, ord) \
                         JOIN pg_attribute a ON a.attrelid = con.conrelid AND a.attnum = k.num), \
                        con.confrelid::regclass::text, \
                        (SELECT array_agg(a.attname::text ORDER BY k.ord) \
                         FROM unnest(con.confkey) WITH ORDINALITY AS k(num, ord) \
                         JOIN pg_attribute a ON a.attrelid = con.confrelid AND a.attnum = k.num), \
                        tn.nspname::text, tc.relname::text \
                 FROM pg_constraint con \
                 JOIN pg_class c ON c.oid = con.conrelid \
                 JOIN pg_namespace n ON n.oid = c.relnamespace \
                 JOIN pg_class tc ON tc.oid = con.confrelid \
                 JOIN pg_namespace tn ON tn.oid = tc.relnamespace \
                 WHERE con.contype = 'f' AND n.nspname = $1 AND c.relname = $2 \
                 ORDER BY 1",
                &[&schema, &table],
            )?
            .iter()
            .map(|row| {
                let target: String = row.get(2);
                let link = ForeignLink {
                    columns: row.get(1),
                    target_columns: row.get(3),
                    target_schema: row.get(4),
                    target_table: row.get(5),
                };
                ForeignKeyInfo {
                    name: row.get(0),
                    columns: link.columns.join(", "),
                    references: format!("{target}({})", link.target_columns.join(", ")),
                    link,
                }
            })
            .collect();

        let constraints = self
            .client
            .query(
                "SELECT con.conname::text, con.contype::text, pg_get_constraintdef(con.oid, true) \
                 FROM pg_constraint con \
                 JOIN pg_class c ON c.oid = con.conrelid \
                 JOIN pg_namespace n ON n.oid = c.relnamespace \
                 WHERE n.nspname = $1 AND c.relname = $2 AND con.contype IN ('c', 'u', 'x') \
                 ORDER BY con.contype, con.conname",
                &[&schema, &table],
            )?
            .iter()
            .map(|row| {
                let kind: String = row.get(1);
                let definition: String = row.get(2);
                ConstraintInfo {
                    name: row.get(0),
                    kind: match kind.as_str() {
                        "c" => "CHECK",
                        "u" => "UNIQUE",
                        _ => "EXCLUDE",
                    }
                    .into(),
                    // "CHECK ((price >= 0))" → "(price >= 0)": tür ayrı gösteriliyor.
                    definition: definition
                        .strip_prefix("CHECK ")
                        .or_else(|| definition.strip_prefix("UNIQUE "))
                        .unwrap_or(&definition)
                        .to_string(),
                }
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
        columns: &[ColumnInfo],
        changes: &[RowChange],
    ) -> Result<usize, DbError> {
        let table_ref = format!("{}.{}", quote_identifier(schema), quote_identifier(table));
        // Postgres tipleri sıkı denetler: metin parametresi doğrudan integer sütuna yazılamaz.
        // Her değeri `$n::text::<sütun tipi>` diye çeviriyoruz (tip adı `format_type`'tan).
        let type_of = |column: &str| {
            columns
                .iter()
                .find(|info| info.name == column)
                .map(|info| info.data_type.clone())
                .unwrap_or_else(|| "text".to_string())
        };
        let mut transaction = self.client.transaction()?;
        let mut total = 0;
        for change in changes {
            let (sql, params) = change_sql(
                change,
                &table_ref,
                &|name| quote_identifier(name),
                &|n, column| format!("${n}::text::{}", type_of(column)),
                "DEFAULT VALUES",
            );
            let params: Vec<&(dyn postgres::types::ToSql + Sync)> = params
                .iter()
                .map(|value| value as &(dyn postgres::types::ToSql + Sync))
                .collect();
            let affected = transaction.execute(&sql, &params)? as usize;
            check_single_row(change, affected)?;
            total += affected;
        }
        transaction.commit()?;
        Ok(total)
    }

    fn execute(&mut self, sql: &str, max_rows: usize) -> Result<QueryOutcome, DbError> {
        let statement = self.client.prepare(sql)?;

        // Sütunu olmayan ifade satır döndürmez (INSERT, UPDATE, CREATE...).
        if statement.columns().is_empty() {
            let affected = self.client.execute(&statement, &[])?;
            return Ok(QueryOutcome::Affected(affected as usize));
        }

        let columns: Vec<String> = statement
            .columns()
            .iter()
            .map(|column| column.name().to_string())
            .collect();

        let fetched = if self.in_transaction {
            // Açık işlemde: satırları akış olarak oku, `max_rows + 1`'den sonrasını bırak.
            use postgres::fallible_iterator::FallibleIterator;
            let rows = self.client.query_raw(
                &statement,
                std::iter::empty::<&(dyn postgres::types::ToSql + Sync)>(),
            )?;
            rows.take(max_rows + 1).collect::<Vec<_>>()?
        } else {
            // "Portal": sunucudan satırları parça parça ister. Tüm sonucu çekmeden yalnızca
            // `max_rows + 1` satır alırız; +1, "devamı var mı?" sorusunun cevabı.
            let mut transaction = self.client.transaction()?;
            let portal = transaction.bind(&statement, &[])?;
            let fetched = transaction.query_portal(&portal, (max_rows + 1) as i32)?;
            drop(portal);
            transaction.commit()?;
            fetched
        };

        let truncated = fetched.len() > max_rows;
        let rows = fetched
            .iter()
            .take(max_rows)
            .map(|row| {
                (0..columns.len())
                    .map(|ix| to_value(row, ix))
                    .collect::<Result<Vec<_>, _>>()
            })
            .collect::<Result<Vec<_>, _>>()?;

        Ok(QueryOutcome::Rows {
            result: QueryResult { columns, rows },
            truncated,
        })
    }

    fn is_alive(&mut self) -> bool {
        !self.client.is_closed()
    }

    fn begin(&mut self) -> Result<(), DbError> {
        self.client.batch_execute("BEGIN")?;
        self.in_transaction = true;
        Ok(())
    }

    fn commit(&mut self) -> Result<(), DbError> {
        self.in_transaction = false;
        self.client.batch_execute("COMMIT")?;
        Ok(())
    }

    fn rollback(&mut self) -> Result<(), DbError> {
        self.in_transaction = false;
        self.client.batch_execute("ROLLBACK")?;
        Ok(())
    }
}

/// Bir hücreyi sütunun tipine göre okur.
fn to_value(row: &Row, ix: usize) -> Result<Value, DbError> {
    fn get<'a, T: FromSql<'a>>(row: &'a Row, ix: usize) -> Result<Option<T>, DbError> {
        row.try_get::<_, Option<T>>(ix)
            .map_err(|error| DbError(format!("sütun {ix} okunamadı: {error}")))
    }

    let ty = row.columns()[ix].type_().clone();
    let value = match ty {
        Type::BOOL => get::<bool>(row, ix)?.map(|b| Value::Text(b.to_string())),
        Type::INT2 => get::<i16>(row, ix)?.map(|n| Value::Integer(n.into())),
        Type::INT4 => get::<i32>(row, ix)?.map(|n| Value::Integer(n.into())),
        Type::INT8 => get::<i64>(row, ix)?.map(Value::Integer),
        Type::OID => get::<u32>(row, ix)?.map(|n| Value::Integer(n.into())),
        Type::FLOAT4 => get::<f32>(row, ix)?.map(|x| Value::Real(x.into())),
        Type::FLOAT8 => get::<f64>(row, ix)?.map(Value::Real),
        Type::NUMERIC => get::<PgNumeric>(row, ix)?.map(|n| Value::Numeric(n.0)),
        Type::TEXT | Type::VARCHAR | Type::BPCHAR | Type::NAME | Type::UNKNOWN => {
            get::<String>(row, ix)?.map(Value::Text)
        }
        Type::BYTEA => get::<Vec<u8>>(row, ix)?.map(Value::Blob),
        Type::JSON | Type::JSONB => {
            get::<serde_json::Value>(row, ix)?.map(|json| Value::Text(json.to_string()))
        }
        Type::UUID => get::<uuid::Uuid>(row, ix)?.map(|id| Value::Text(id.to_string())),
        Type::DATE => get::<chrono::NaiveDate>(row, ix)?.map(|d| Value::Text(d.to_string())),
        Type::TIME => get::<chrono::NaiveTime>(row, ix)?.map(|t| Value::Text(t.to_string())),
        Type::TIMESTAMP => {
            get::<chrono::NaiveDateTime>(row, ix)?.map(|t| Value::Text(t.to_string()))
        }
        Type::TIMESTAMPTZ => get::<chrono::DateTime<chrono::Utc>>(row, ix)?
            .map(|t| Value::Text(t.format("%Y-%m-%d %H:%M:%S%.f UTC").to_string())),
        // Bilinmeyen tip: NULL mı değil mi bilebiliyoruz, değerini gösteremiyoruz.
        other => get::<AnyValue>(row, ix)?.map(|_| Value::Text(format!("<{}>", other.name()))),
    };
    Ok(value.unwrap_or(Value::Null))
}

/// Her tipi kabul eden ama içeriğine bakmayan okuyucu: yalnızca NULL kontrolü için.
struct AnyValue;

impl<'a> FromSql<'a> for AnyValue {
    fn from_sql(_: &Type, _: &'a [u8]) -> Result<Self, Box<dyn Error + Sync + Send>> {
        Ok(AnyValue)
    }

    fn accepts(_: &Type) -> bool {
        true
    }
}

/// Postgres NUMERIC'in ikili biçimini metne çevirir (`postgres` crate'i bunu kendisi yapmaz).
///
/// Biçim: 4 adet 16 bitlik başlık (basamak sayısı, ağırlık, işaret, ondalık hane) ve ardından
/// 10000 tabanında "basamaklar". Örn. 12345678.9 → [1234, 5678, 9000], ağırlık 1.
struct PgNumeric(String);

impl<'a> FromSql<'a> for PgNumeric {
    fn from_sql(_: &Type, raw: &'a [u8]) -> Result<Self, Box<dyn Error + Sync + Send>> {
        Ok(PgNumeric(
            decode_numeric(raw).ok_or("bozuk NUMERIC verisi")?,
        ))
    }

    fn accepts(ty: &Type) -> bool {
        *ty == Type::NUMERIC
    }
}

fn decode_numeric(raw: &[u8]) -> Option<String> {
    let read =
        |at: usize| -> Option<u16> { Some(u16::from_be_bytes([*raw.get(at)?, *raw.get(at + 1)?])) };
    let count = read(0)? as usize;
    let weight = read(2)? as i16 as i32;
    let sign = read(4)?;
    let scale = read(6)? as usize;
    match sign {
        0xC000 => return Some("NaN".into()),
        0xD000 => return Some("Infinity".into()),
        0xF000 => return Some("-Infinity".into()),
        _ => {}
    }
    let digits: Vec<u16> = (0..count).map(|k| read(8 + k * 2)).collect::<Option<_>>()?;
    let digit = |position: i32| -> u16 {
        if position < 0 {
            0
        } else {
            digits.get(position as usize).copied().unwrap_or(0)
        }
    };

    let mut integer = String::new();
    if weight < 0 {
        integer.push('0');
    } else {
        for position in 0..=weight {
            if position == 0 {
                integer.push_str(&digit(position).to_string());
            } else {
                integer.push_str(&format!("{:04}", digit(position)));
            }
        }
    }

    let mut fraction = String::new();
    let mut position = weight + 1;
    while fraction.len() < scale {
        fraction.push_str(&format!("{:04}", digit(position)));
        position += 1;
    }
    fraction.truncate(scale);

    let mut text = String::new();
    if sign == 0x4000 {
        text.push('-');
    }
    text.push_str(&integer);
    if scale > 0 {
        text.push('.');
        text.push_str(&fraction);
    }
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::decode_numeric;

    fn encode(count: u16, weight: i16, sign: u16, scale: u16, digits: &[u16]) -> Vec<u8> {
        let mut raw = Vec::new();
        for part in [count, weight as u16, sign, scale] {
            raw.extend_from_slice(&part.to_be_bytes());
        }
        for digit in digits {
            raw.extend_from_slice(&digit.to_be_bytes());
        }
        raw
    }

    #[test]
    fn decodes_numeric() {
        assert_eq!(
            decode_numeric(&encode(3, 1, 0, 1, &[1234, 5678, 9000])).unwrap(),
            "12345678.9"
        );
        assert_eq!(
            decode_numeric(&encode(1, -1, 0x4000, 2, &[500])).unwrap(),
            "-0.05"
        );
        assert_eq!(decode_numeric(&encode(0, 0, 0, 2, &[])).unwrap(), "0.00");
        assert_eq!(
            decode_numeric(&encode(1, -2, 0, 5, &[5000])).unwrap(),
            "0.00005"
        );
        assert_eq!(decode_numeric(&encode(1, 1, 0, 0, &[1])).unwrap(), "10000");
        assert_eq!(
            decode_numeric(&encode(0, 0, 0xC000, 0, &[])).unwrap(),
            "NaN"
        );
    }
}
