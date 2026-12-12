//! PostgreSQL sürücüsü (`postgres` crate'i, senkron istemci).
//!
//! Satırlar "ikili" (binary) biçimde gelir; her sütunun tipine bakıp Rust tipine çeviririz.
//! Bilmediğimiz bir tip gelirse çökmek yerine `<tip_adı>` gösteririz.

use std::error::Error;
use std::time::Duration;

use postgres::config::SslMode as PgSslMode;
use postgres::types::{FromSql, Type};
use postgres::{Client, Config, NoTls, Row};
use postgres_native_tls::MakeTlsConnector;

use super::{DbDriver, DbError, ObjectKind, QueryOutcome, QueryResult, Value, quote_identifier};
use crate::connection::{ConnectionConfig, SslMode};

pub struct PostgresDriver {
    client: Client,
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

        let client = if config.ssl_mode == SslMode::Disable {
            pg.connect(NoTls)?
        } else {
            // macOS'un kendi TLS altyapısı (Security framework); OpenSSL gerekmez.
            let connector = native_tls::TlsConnector::builder()
                .danger_accept_invalid_certs(!verify)
                .danger_accept_invalid_hostnames(!verify)
                .build()
                .map_err(|error| DbError(format!("TLS hazırlanamadı: {error}")))?;
            pg.connect(MakeTlsConnector::new(connector))?
        };
        Ok(Self { client })
    }

    /// İki sütunlu (şema, ad) sonuçları ağaçta gösterilecek adlara çevirir.
    /// `public` şemasındakiler yalın ad, diğerleri `şema.ad` olarak görünür.
    fn schema_names(&mut self, sql: &str) -> Result<Vec<String>, DbError> {
        let rows = self.client.query(sql, &[])?;
        Ok(rows
            .iter()
            .map(|row| {
                let schema: String = row.get(0);
                let name: String = row.get(1);
                if schema == "public" {
                    name
                } else {
                    format!("{schema}.{name}")
                }
            })
            .collect())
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

/// Sistem şemaları ağaçta gösterilmez.
const USER_SCHEMAS: &str = "NOT IN ('pg_catalog', 'information_schema', 'pg_toast')";

impl DbDriver for PostgresDriver {
    fn list_objects(&mut self, kind: ObjectKind) -> Result<Vec<String>, DbError> {
        let sql = match kind {
            ObjectKind::Table => format!(
                "SELECT table_schema, table_name FROM information_schema.tables \
                 WHERE table_type = 'BASE TABLE' AND table_schema {USER_SCHEMAS} \
                 ORDER BY table_schema <> 'public', table_schema, table_name"
            ),
            ObjectKind::View => format!(
                "SELECT table_schema, table_name FROM information_schema.views \
                 WHERE table_schema {USER_SCHEMAS} \
                 ORDER BY table_schema <> 'public', table_schema, table_name"
            ),
            ObjectKind::Index => format!(
                "SELECT schemaname::text, indexname::text FROM pg_indexes \
                 WHERE schemaname {USER_SCHEMAS} \
                 ORDER BY schemaname <> 'public', schemaname, indexname"
            ),
            ObjectKind::Trigger => format!(
                // DISTINCT: aynı trigger her olay (INSERT/UPDATE...) için ayrı satır döner.
                // Sıralama, DISTINCT kuralları yüzünden dıştaki sorguda.
                "SELECT schema, name FROM ( \
                   SELECT DISTINCT trigger_schema::text AS schema, trigger_name::text AS name \
                   FROM information_schema.triggers WHERE trigger_schema {USER_SCHEMAS} \
                 ) AS t ORDER BY schema <> 'public', schema, name"
            ),
        };
        self.schema_names(&sql)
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

        // "Portal": sunucudan satırları parça parça ister. Tüm sonucu çekmeden yalnızca
        // `max_rows + 1` satır alırız; +1, "devamı var mı?" sorusunun cevabı.
        let mut transaction = self.client.transaction()?;
        let portal = transaction.bind(&statement, &[])?;
        let fetched = transaction.query_portal(&portal, (max_rows + 1) as i32)?;
        drop(portal);
        transaction.commit()?;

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

    fn preview_sql(&self, table: &str) -> String {
        // Ağaçta `şema.ad` diye gösterilen tablolar (public dışı) için şemayı ayır.
        // Not: public'te adında nokta olan bir tablo varsa yanlış ayrılır; nadir bir durum.
        match table.split_once('.') {
            Some((schema, name)) => format!(
                "SELECT * FROM {}.{}",
                quote_identifier(schema),
                quote_identifier(name)
            ),
            None => format!("SELECT * FROM {}", quote_identifier(table)),
        }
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
