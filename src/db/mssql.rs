//! SQL Server sürücüsü (`tiberius` crate'i; TDS protokolü, ODBC kurulumu gerekmez).
//!
//! tiberius asenkrondur, `DbDriver` ise senkron: her bağlantının kendi tek iş parçacıklı
//! tokio çalışma zamanı var ve işlemler `block_on` ile beklenir.
//!
//! Kullanıcının SQL'i düz "batch" olarak gönderilir (`simple_query`). Parametreli yol
//! (`sp_executesql`) kendi kapsamında çalıştığı için geçici tablolar ve `SET` ayarları
//! ifadeler arasında kaybolurdu.

use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, FixedOffset, NaiveDate, NaiveDateTime, NaiveTime, Timelike};
use futures_util::TryStreamExt;
use tiberius::{
    AuthMethod, Client, ColumnData, ColumnType, Config, EncryptionLevel, FromSql, QueryItem,
};
use tokio::net::TcpStream;
use tokio::runtime::Runtime;
use tokio::sync::Notify;
use tokio_util::compat::{Compat, TokioAsyncWriteCompatExt};

use super::{
    ColumnInfo, ConstraintInfo, DbDriver, DbError, ForeignKeyInfo, ForeignLink, IndexInfo,
    ObjectKind, QueryOutcome, QueryResult, RowChange, TableDetails, Value, change_sql,
    check_single_row, is_modifying, sql_words,
};
use crate::connection::{ConnectionConfig, DbKind, SqlLogin, SslMode};

type SqlClient = Client<Compat<TcpStream>>;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(15);
const CANCEL_TIMEOUT: Duration = Duration::from_secs(10);
const DEFAULT_PORT: u16 = 1433;
const NTLM_REFUSED: u32 = 18452;
/// SQL Server Browser hizmetinin UDP portu.
const BROWSER_PORT: u16 = 1434;

/// Bir sütunun tipi, SQL'de yazıldığı gibi (`nvarchar(120)`, `decimal(10,2)`).
/// `c`: sys.columns ya da sys.types benzeri satır, `t`: sys.types.
const TYPE_SQL: &str = "CASE \
    WHEN t.is_user_defined = 1 THEN QUOTENAME(SCHEMA_NAME(t.schema_id)) + '.' + QUOTENAME(t.name) \
    WHEN t.name IN ('varchar', 'char', 'varbinary', 'binary') THEN t.name + '(' + \
         CASE c.max_length WHEN -1 THEN 'max' ELSE CAST(c.max_length AS varchar(10)) END + ')' \
    WHEN t.name IN ('nvarchar', 'nchar') THEN t.name + '(' + \
         CASE c.max_length WHEN -1 THEN 'max' ELSE CAST(c.max_length / 2 AS varchar(10)) END + ')' \
    WHEN t.name IN ('decimal', 'numeric') THEN t.name + '(' + \
         CAST(c.precision AS varchar(10)) + ',' + CAST(c.scale AS varchar(10)) + ')' \
    WHEN t.name IN ('datetime2', 'datetimeoffset', 'time') THEN t.name + '(' + \
         CAST(c.scale AS varchar(10)) + ')' \
    ELSE t.name END";

pub struct MsSqlDriver {
    // Alanlar yazıldıkları sırayla yok edilir: istemci, çalışma zamanından önce kapanmalı.
    client: SqlClient,
    runtime: Runtime,
    cancel: Arc<Notify>,
    read_only: bool,
    /// Elle açılmış işlem var mı (`begin` ile).
    in_transaction: bool,
}

/// İptal: çalışan sorguyu bekleyen `guarded`'ı uyandırır; o da sunucuya TDS "attention"
/// sinyali yollar. Çalışan bir şey yoksa etkisizdir (`notify_waiters` iz bırakmaz).
struct MsSqlCanceler(Arc<Notify>);

impl super::Canceler for MsSqlCanceler {
    fn cancel(&self) -> Result<(), DbError> {
        self.0.notify_waiters();
        Ok(())
    }
}

impl From<tiberius::error::Error> for DbError {
    fn from(error: tiberius::error::Error) -> Self {
        match error {
            // Sunucunun kendi mesajı, numarası ve satırıyla (SSMS'teki gibi aranabilsin).
            tiberius::error::Error::Server(token) => DbError(format!(
                "{} (hata {}, satır {})",
                token.message(),
                token.code(),
                token.line()
            )),
            tiberius::error::Error::Tls(detail) if detail.contains("certificate") => {
                let reason = detail.split(". ").next().unwrap_or(&detail).to_string();
                DbError(format!(
                    "Sunucu sertifikası doğrulanamadı. Sunucunun CA sertifikasını \"Sertifikalar\" \
                     bölümünden seçin ya da SSL'i \"Zorunlu\" yapın (şifreli, doğrulamasız).\n{reason}"
                ))
            }
            other => DbError(other.to_string()),
        }
    }
}

impl MsSqlDriver {
    pub fn connect(config: &ConnectionConfig, password: Option<&str>) -> Result<Self, DbError> {
        if config
            .ssl_identity
            .as_deref()
            .is_some_and(|p| !p.is_empty())
        {
            return Err(DbError(
                "SQL Server girişte istemci sertifikası kullanmaz; \"Sertifikalar\" bölümünde \
                 bu alanı boş bırakın."
                    .into(),
            ));
        }
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|error| DbError(format!("Çalışma zamanı açılamadı: {error}")))?;
        let mut client = runtime.block_on(open(config, password))?;
        // Bağlantı gerçekten kullanılabiliyor mu ve tarih yazımı dilden bağımsız olsun.
        runtime.block_on(run_batch(&mut client, "SET DATEFORMAT ymd"))?;
        Ok(Self {
            client,
            runtime,
            cancel: Arc::new(Notify::new()),
            read_only: config.read_only,
            in_transaction: false,
        })
    }

    /// `operation`'ı çalıştırır; bu sırada iptal istenirse sorguyu sunucuda da durdurur.
    /// Bağlantı açık kalır.
    fn guarded<T>(
        &mut self,
        operation: impl AsyncFnOnce(&mut SqlClient) -> Result<T, DbError>,
    ) -> Result<T, DbError> {
        let Self {
            client,
            runtime,
            cancel,
            ..
        } = self;
        runtime.block_on(async {
            let cancelled = cancel.notified();
            tokio::pin!(cancelled);
            cancelled.as_mut().enable();
            let finished = tokio::select! {
                result = operation(&mut *client) => Some(result),
                _ = &mut cancelled => None,
            };
            match finished {
                Some(result) => result,
                None => {
                    stop_query(client).await?;
                    Err(DbError("sorgu durduruldu".into()))
                }
            }
        })
    }

    fn batch(&mut self, sql: &str) -> Result<(), DbError> {
        self.guarded(async |client| run_batch(client, sql).await)
    }

    /// Katalog sorguları: `@P1`, `@P2`... yerine metin parametreleri.
    fn rows(&mut self, sql: &str, params: &[&str]) -> Result<Vec<Vec<Value>>, DbError> {
        self.guarded(async |client| parameterized(client, sql, params).await)
    }

    fn names(&mut self, sql: &str, params: &[&str]) -> Result<Vec<String>, DbError> {
        Ok(self
            .rows(sql, params)?
            .into_iter()
            .map(|row| text(&row, 0))
            .collect())
    }

    /// Nesnenin kimliği (`object_id`); SQL'de metin olarak taşınır.
    fn object_id(&mut self, schema: &str, name: &str) -> Result<String, DbError> {
        self.rows(
            "SELECT CAST(OBJECT_ID(QUOTENAME(@P1) + '.' + QUOTENAME(@P2)) AS varchar(20))",
            &[schema, name],
        )?
        .first()
        .and_then(|row| optional(row, 0))
        .ok_or_else(|| DbError(format!("{schema}.{name} bulunamadı")))
    }

    /// Görünüm, fonksiyon, prosedür ya da tetikleyicinin kaynak metni.
    fn module_source(&mut self, id: &str, name: &str) -> Result<String, DbError> {
        self.rows(
            "SELECT definition FROM sys.sql_modules WHERE object_id = CAST(@P1 AS int)",
            &[id],
        )?
        .first()
        .and_then(|row| optional(row, 0))
        .map(|source| format!("{}\n", source.trim()))
        .ok_or_else(|| {
            DbError(format!(
                "{name} tanımı okunamadı (şifrelenmiş ya da yetki gerekiyor)"
            ))
        })
    }

    fn indexes(&mut self, id: &str) -> Result<Vec<IndexRow>, DbError> {
        let rows = self.rows(
            "SELECT i.name, CAST(i.is_unique AS int), i.type_desc, \
                    CASE WHEN i.is_primary_key = 1 THEN 'PRIMARY KEY' \
                         WHEN i.is_unique_constraint = 1 THEN 'UNIQUE' END, \
                    i.filter_definition, c.name, CAST(ic.is_descending_key AS int), \
                    CAST(ic.is_included_column AS int) \
             FROM sys.indexes i \
             JOIN sys.index_columns ic ON ic.object_id = i.object_id AND ic.index_id = i.index_id \
             JOIN sys.columns c ON c.object_id = ic.object_id AND c.column_id = ic.column_id \
             WHERE i.object_id = CAST(@P1 AS int) AND i.name IS NOT NULL \
             ORDER BY i.is_primary_key DESC, i.name, ic.is_included_column, ic.key_ordinal, \
                      ic.index_column_id",
            &[id],
        )?;
        let mut indexes: Vec<IndexRow> = Vec::new();
        for row in &rows {
            let name = text(row, 0);
            if indexes.last().is_none_or(|last| last.name != name) {
                indexes.push(IndexRow {
                    name,
                    unique: flag(row, 1),
                    kind: text(row, 2),
                    constraint: optional(row, 3),
                    filter: optional(row, 4),
                    keys: Vec::new(),
                    included: Vec::new(),
                });
            }
            let index = indexes.last_mut().expect("az önce eklendi");
            if flag(row, 7) {
                index.included.push(text(row, 5));
            } else {
                index.keys.push((text(row, 5), flag(row, 6)));
            }
        }
        Ok(indexes)
    }

    fn foreign_keys(&mut self, id: &str) -> Result<Vec<ForeignKeyRow>, DbError> {
        let rows = self.rows(
            "SELECT fk.name, pc.name, SCHEMA_NAME(rt.schema_id), rt.name, rc.name, \
                    fk.delete_referential_action_desc, fk.update_referential_action_desc \
             FROM sys.foreign_keys fk \
             JOIN sys.foreign_key_columns k ON k.constraint_object_id = fk.object_id \
             JOIN sys.columns pc ON pc.object_id = k.parent_object_id \
                                AND pc.column_id = k.parent_column_id \
             JOIN sys.tables rt ON rt.object_id = k.referenced_object_id \
             JOIN sys.columns rc ON rc.object_id = k.referenced_object_id \
                                AND rc.column_id = k.referenced_column_id \
             WHERE fk.parent_object_id = CAST(@P1 AS int) \
             ORDER BY fk.name, k.constraint_column_id",
            &[id],
        )?;
        let mut keys: Vec<ForeignKeyRow> = Vec::new();
        for row in &rows {
            let name = text(row, 0);
            if keys.last().is_none_or(|last| last.name != name) {
                keys.push(ForeignKeyRow {
                    name,
                    columns: Vec::new(),
                    target: (text(row, 2), text(row, 3)),
                    target_columns: Vec::new(),
                    on_delete: text(row, 5),
                    on_update: text(row, 6),
                });
            }
            let key = keys.last_mut().expect("az önce eklendi");
            key.columns.push(text(row, 1));
            key.target_columns.push(text(row, 4));
        }
        Ok(keys)
    }

    /// (ad, koşul) çiftleri.
    fn checks(&mut self, id: &str) -> Result<Vec<(String, String)>, DbError> {
        Ok(self
            .rows(
                "SELECT name, definition FROM sys.check_constraints \
                 WHERE parent_object_id = CAST(@P1 AS int) ORDER BY name",
                &[id],
            )?
            .iter()
            .map(|row| (text(row, 0), text(row, 1)))
            .collect())
    }
}

struct IndexRow {
    name: String,
    unique: bool,
    /// CLUSTERED, NONCLUSTERED, ...
    kind: String,
    /// Bir kısıta aitse türü: PRIMARY KEY / UNIQUE.
    constraint: Option<String>,
    filter: Option<String>,
    /// (sütun, azalan mı)
    keys: Vec<(String, bool)>,
    included: Vec<String>,
}

impl IndexRow {
    fn key_list(&self) -> String {
        self.keys
            .iter()
            .map(|(name, descending)| {
                format!(
                    "{}{}",
                    bracket(name),
                    if *descending { " DESC" } else { "" }
                )
            })
            .collect::<Vec<_>>()
            .join(", ")
    }

    fn create_sql(&self, table: &str) -> String {
        // Columnstore index'lerinin sütunları "anahtar" değildir.
        if self.kind.contains("COLUMNSTORE") {
            let columns = if self.kind.starts_with("NONCLUSTERED") {
                format!(" ({})", bracket_list(&self.included))
            } else {
                String::new()
            };
            return format!(
                "CREATE {} INDEX {} ON {table}{columns};",
                self.kind,
                bracket(&self.name)
            );
        }
        let mut sql = format!(
            "CREATE {}{} INDEX {} ON {table} ({})",
            if self.unique { "UNIQUE " } else { "" },
            self.kind,
            bracket(&self.name),
            self.key_list()
        );
        if !self.included.is_empty() {
            sql.push_str(&format!(" INCLUDE ({})", bracket_list(&self.included)));
        }
        if let Some(filter) = &self.filter {
            sql.push_str(&format!(" WHERE {filter}"));
        }
        sql.push(';');
        sql
    }
}

struct ForeignKeyRow {
    name: String,
    columns: Vec<String>,
    target: (String, String),
    target_columns: Vec<String>,
    on_delete: String,
    on_update: String,
}

impl DbDriver for MsSqlDriver {
    fn canceler(&self) -> Option<Arc<dyn super::Canceler>> {
        Some(Arc::new(MsSqlCanceler(self.cancel.clone())))
    }

    fn object_kinds(&self) -> Vec<ObjectKind> {
        let mut kinds = ObjectKind::COMMON.to_vec();
        kinds.extend([
            ObjectKind::Function,
            ObjectKind::Sequence,
            ObjectKind::DataType,
        ]);
        kinds
    }

    fn list_schemas(&mut self) -> Result<Vec<String>, DbError> {
        // Sabit veritabanı rollerinin şemaları (db_owner...) boş durur; gösterilmez.
        // Varsayılan şema en üstte.
        self.names(
            "SELECT name FROM sys.schemas \
             WHERE name NOT IN ('sys', 'INFORMATION_SCHEMA', 'guest') \
               AND schema_id NOT BETWEEN 16384 AND 16399 \
             ORDER BY CASE WHEN name = SCHEMA_NAME() THEN 0 ELSE 1 END, name",
            &[],
        )
    }

    fn list_objects(&mut self, schema: &str, kind: ObjectKind) -> Result<Vec<String>, DbError> {
        let sql = match kind {
            ObjectKind::Table => {
                "SELECT name FROM sys.tables \
                 WHERE SCHEMA_NAME(schema_id) = @P1 AND is_ms_shipped = 0 ORDER BY name"
            }
            ObjectKind::View => {
                "SELECT name FROM sys.views \
                 WHERE SCHEMA_NAME(schema_id) = @P1 AND is_ms_shipped = 0 ORDER BY name"
            }
            // Index adları tablo içinde benzersizdir: `tablo.index`.
            ObjectKind::Index => {
                "SELECT o.name + '.' + i.name FROM sys.indexes i \
                 JOIN sys.objects o ON o.object_id = i.object_id \
                 WHERE SCHEMA_NAME(o.schema_id) = @P1 AND o.type IN ('U', 'V') \
                   AND o.is_ms_shipped = 0 AND i.name IS NOT NULL ORDER BY 1"
            }
            ObjectKind::Trigger => {
                "SELECT tr.name FROM sys.triggers tr \
                 JOIN sys.objects o ON o.object_id = tr.parent_id \
                 WHERE SCHEMA_NAME(o.schema_id) = @P1 AND tr.is_ms_shipped = 0 ORDER BY tr.name"
            }
            ObjectKind::Function => {
                "SELECT name FROM sys.objects \
                 WHERE SCHEMA_NAME(schema_id) = @P1 AND type IN ('P', 'FN', 'IF', 'TF') \
                   AND is_ms_shipped = 0 ORDER BY name"
            }
            ObjectKind::Sequence => {
                "SELECT name FROM sys.sequences WHERE SCHEMA_NAME(schema_id) = @P1 ORDER BY name"
            }
            ObjectKind::DataType => {
                "SELECT name FROM sys.types \
                 WHERE SCHEMA_NAME(schema_id) = @P1 AND is_user_defined = 1 ORDER BY name"
            }
        };
        self.names(sql, &[schema])
    }

    fn object_definition(
        &mut self,
        schema: &str,
        name: &str,
        kind: ObjectKind,
    ) -> Result<String, DbError> {
        let qualified = format!("{}.{}", bracket(schema), bracket(name));
        match kind {
            ObjectKind::Table | ObjectKind::View => self.table_ddl(schema, name),
            ObjectKind::Function | ObjectKind::Trigger => {
                let id = self.object_id(schema, name)?;
                self.module_source(&id, name)
            }
            ObjectKind::Index => {
                let found = self.rows(
                    "SELECT o.name, i.name FROM sys.indexes i \
                     JOIN sys.objects o ON o.object_id = i.object_id \
                     WHERE SCHEMA_NAME(o.schema_id) = @P1 AND o.name + '.' + i.name = @P2",
                    &[schema, name],
                )?;
                let row = found
                    .first()
                    .ok_or_else(|| DbError(format!("{name} bulunamadı")))?;
                let (table, index) = (text(row, 0), text(row, 1));
                let id = self.object_id(schema, &table)?;
                let table_ref = format!("{}.{}", bracket(schema), bracket(&table));
                let indexes = self.indexes(&id)?;
                match indexes.iter().find(|candidate| candidate.name == index) {
                    // Kısıtın (birincil anahtar, UNIQUE) index'i tablonun DDL'inde durur.
                    Some(found) if found.constraint.is_none() => Ok(found.create_sql(&table_ref)),
                    _ => self.table_ddl(schema, &table),
                }
            }
            ObjectKind::Sequence => {
                let rows = self.rows(
                    "SELECT TYPE_NAME(user_type_id), CAST(start_value AS varchar(50)), \
                            CAST(increment AS varchar(50)), CAST(minimum_value AS varchar(50)), \
                            CAST(maximum_value AS varchar(50)), CAST(is_cycling AS int), \
                            CAST(current_value AS varchar(50)) \
                     FROM sys.sequences WHERE SCHEMA_NAME(schema_id) = @P1 AND name = @P2",
                    &[schema, name],
                )?;
                let row = rows
                    .first()
                    .ok_or_else(|| DbError(format!("{name} bulunamadı")))?;
                Ok(format!(
                    "CREATE SEQUENCE {qualified} AS {}\n    START WITH {}\n    INCREMENT BY {}\n    \
                     MINVALUE {}\n    MAXVALUE {}\n    {};\n-- Şu anki değer: {}",
                    text(row, 0),
                    text(row, 1),
                    text(row, 2),
                    text(row, 3),
                    text(row, 4),
                    if flag(row, 5) { "CYCLE" } else { "NO CYCLE" },
                    text(row, 6),
                ))
            }
            ObjectKind::DataType => {
                let rows = self.rows(
                    &format!(
                        "SELECT {TYPE_SQL}, CAST(c.is_nullable AS int), \
                                CAST(c.is_table_type AS int), \
                                CAST(tt.type_table_object_id AS varchar(20)) \
                         FROM sys.types c \
                         LEFT JOIN sys.types t ON t.user_type_id = c.system_type_id \
                         LEFT JOIN sys.table_types tt ON tt.user_type_id = c.user_type_id \
                         WHERE SCHEMA_NAME(c.schema_id) = @P1 AND c.name = @P2 \
                           AND c.is_user_defined = 1"
                    ),
                    &[schema, name],
                )?;
                let row = rows
                    .first()
                    .ok_or_else(|| DbError(format!("{name} bulunamadı")))?;
                if flag(row, 2) {
                    let id = text(row, 3);
                    let mut lines = self.column_lines(&id, false)?;
                    // Tablo tiplerinde kısıtlara ad verilemez.
                    for index in self.indexes(&id)? {
                        if let Some(constraint) = &index.constraint {
                            lines.push(format!(
                                "    {constraint} {} ({})",
                                index.kind,
                                index.key_list()
                            ));
                        }
                    }
                    return Ok(format!(
                        "CREATE TYPE {qualified} AS TABLE (\n{}\n);",
                        lines.join(",\n")
                    ));
                }
                Ok(format!(
                    "CREATE TYPE {qualified} FROM {} {};",
                    text(row, 0),
                    if flag(row, 1) { "NULL" } else { "NOT NULL" }
                ))
            }
        }
    }

    fn table_ddl(&mut self, schema: &str, table: &str) -> Result<String, DbError> {
        let id = self.object_id(schema, table)?;
        let is_view = !self
            .rows(
                "SELECT 1 FROM sys.views WHERE object_id = CAST(@P1 AS int)",
                &[&id],
            )?
            .is_empty();
        if is_view {
            return self.module_source(&id, table);
        }

        let name = format!("{}.{}", bracket(schema), bracket(table));
        let mut lines = self.column_lines(&id, true)?;
        let indexes = self.indexes(&id)?;
        for index in &indexes {
            if let Some(constraint) = &index.constraint {
                lines.push(format!(
                    "    CONSTRAINT {} {constraint} {} ({})",
                    bracket(&index.name),
                    index.kind,
                    index.key_list()
                ));
            }
        }
        for key in self.foreign_keys(&id)? {
            let mut line = format!(
                "    CONSTRAINT {} FOREIGN KEY ({}) REFERENCES {}.{} ({})",
                bracket(&key.name),
                bracket_list(&key.columns),
                bracket(&key.target.0),
                bracket(&key.target.1),
                bracket_list(&key.target_columns)
            );
            for (event, action) in [("DELETE", &key.on_delete), ("UPDATE", &key.on_update)] {
                if action != "NO_ACTION" {
                    line.push_str(&format!(" ON {event} {}", action.replace('_', " ")));
                }
            }
            lines.push(line);
        }
        for (check, definition) in self.checks(&id)? {
            lines.push(format!(
                "    CONSTRAINT {} CHECK {definition}",
                bracket(&check)
            ));
        }
        let mut ddl = format!("CREATE TABLE {name} (\n{}\n);", lines.join(",\n"));
        for index in indexes.iter().filter(|index| index.constraint.is_none()) {
            ddl.push_str("\n\n");
            ddl.push_str(&index.create_sql(&name));
        }
        Ok(ddl)
    }

    fn catalog(&mut self) -> Result<Vec<(String, String, String)>, DbError> {
        Ok(self
            .rows(
                "SELECT SCHEMA_NAME(o.schema_id), o.name, c.name FROM sys.objects o \
                 JOIN sys.columns c ON c.object_id = o.object_id \
                 WHERE o.type IN ('U', 'V') AND o.is_ms_shipped = 0 \
                 ORDER BY 1, 2, c.column_id",
                &[],
            )?
            .iter()
            .map(|row| (text(row, 0), text(row, 1), text(row, 2)))
            .collect())
    }

    fn describe_table(&mut self, schema: &str, table: &str) -> Result<TableDetails, DbError> {
        let id = self.object_id(schema, table)?;
        let indexes = self.indexes(&id)?;
        let primary: Vec<String> = indexes
            .iter()
            .filter(|index| index.constraint.as_deref() == Some("PRIMARY KEY"))
            .flat_map(|index| index.keys.iter().map(|(name, _)| name.clone()))
            .collect();
        let columns = self
            .columns(&id)?
            .into_iter()
            .map(|column| ColumnInfo {
                primary_key: primary.contains(&column.name),
                default: column
                    .identity
                    .map(|identity| format!("IDENTITY({identity})"))
                    .or(column.computed.map(|expression| format!("AS {expression}")))
                    .or(column
                        .default
                        .map(|(_, value)| strip_parentheses(&value).to_string())),
                name: column.name,
                data_type: column.data_type,
                nullable: column.nullable,
            })
            .collect();

        let mut constraints: Vec<ConstraintInfo> = self
            .checks(&id)?
            .into_iter()
            .map(|(name, definition)| ConstraintInfo {
                name,
                kind: "CHECK".into(),
                definition,
            })
            .collect();
        let key_names = |index: &IndexRow| {
            index
                .keys
                .iter()
                .map(|(name, _)| name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        };
        constraints.extend(
            indexes
                .iter()
                .filter(|index| index.constraint.as_deref() == Some("UNIQUE"))
                .map(|index| ConstraintInfo {
                    name: index.name.clone(),
                    kind: "UNIQUE".into(),
                    definition: format!("({})", key_names(index)),
                }),
        );
        let foreign_keys = self
            .foreign_keys(&id)?
            .into_iter()
            .map(|key| {
                // Başka bir şemadaki tabloya bağlanıyorsa adını da yaz.
                let target = if key.target.0 == schema {
                    key.target.1.clone()
                } else {
                    format!("{}.{}", key.target.0, key.target.1)
                };
                ForeignKeyInfo {
                    name: key.name,
                    columns: key.columns.join(", "),
                    references: format!("{target}({})", key.target_columns.join(", ")),
                    link: ForeignLink {
                        columns: key.columns,
                        target_schema: key.target.0,
                        target_table: key.target.1,
                        target_columns: key.target_columns,
                    },
                }
            })
            .collect();
        Ok(TableDetails {
            columns,
            indexes: indexes
                .iter()
                .map(|index| IndexInfo {
                    name: index.name.clone(),
                    columns: if index.keys.is_empty() {
                        index.included.join(", ")
                    } else {
                        key_names(index)
                    },
                    unique: index.unique,
                })
                .collect(),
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
        if self.read_only {
            return Err(DbError("Bu bağlantı salt okunur.".into()));
        }
        let table_ref = format!("{}.{}", bracket(schema), bracket(table));
        let placeholder = |n: usize, column: &str| {
            let data_type = columns
                .iter()
                .find(|info| info.name == column)
                .map(|info| info.data_type.as_str())
                .unwrap_or_default();
            typed_placeholder(n, data_type)
        };
        self.batch("BEGIN TRANSACTION")?;
        let applied = self.guarded(async |client| {
            let mut total = 0;
            for change in changes {
                let (sql, params) =
                    change_sql(change, &table_ref, &bracket, &placeholder, "DEFAULT VALUES");
                // Etkilenen satırı sunucunun sayaçlarından değil @@ROWCOUNT'tan okuyoruz:
                // tablodaki bir tetikleyicinin değiştirdiği satırlar sayıya karışmasın.
                let sql = format!("SET NOCOUNT ON; {sql}; SELECT @@ROWCOUNT");
                let params: Vec<&dyn tiberius::ToSql> = params
                    .iter()
                    .map(|param| param as &dyn tiberius::ToSql)
                    .collect();
                let results = client.query(sql, &params).await?.into_results().await?;
                let affected = results
                    .last()
                    .and_then(|rows| rows.first())
                    .and_then(|row| row.get::<i32, _>(0))
                    .unwrap_or(0) as usize;
                check_single_row(change, affected)?;
                total += affected;
            }
            run_batch(client, "COMMIT TRANSACTION").await?;
            Ok(total)
        });
        if applied.is_err() {
            // Bazı hatalarda sunucu işlemi kendisi geri alır.
            self.batch("IF @@TRANCOUNT > 0 ROLLBACK TRANSACTION").ok();
        }
        applied
    }

    fn execute(&mut self, sql: &str, max_rows: usize) -> Result<QueryOutcome, DbError> {
        // SQL Server'da "salt okunur oturum" yok. Arayüz yazan ifadeleri zaten reddediyor;
        // buna ek olarak her ifade, sonunda geri alınan bir işlem içinde çalışır.
        let wrap = self.read_only && !self.in_transaction;
        if wrap {
            self.batch("BEGIN TRANSACTION")?;
        }
        let modifying = is_modifying(&DbKind::MsSql, sql);
        let outcome =
            self.guarded(async |client| read_batch(client, sql, max_rows, None, modifying).await);
        if wrap {
            let undone = self.batch("IF @@TRANCOUNT > 0 ROLLBACK TRANSACTION");
            if outcome.is_ok() {
                undone?;
            }
        }
        outcome
    }

    fn begin(&mut self) -> Result<(), DbError> {
        self.batch("BEGIN TRANSACTION")?;
        self.in_transaction = true;
        Ok(())
    }

    fn commit(&mut self) -> Result<(), DbError> {
        if self.read_only {
            return self.rollback();
        }
        // Hata bazı durumlarda işlemi sunucuda geri almış olabilir; o zaman COMMIT hata verir
        // ve kullanıcı hiçbir şeyin kaydedilmediğini görür.
        self.in_transaction = false;
        self.batch("COMMIT TRANSACTION")
    }

    fn rollback(&mut self) -> Result<(), DbError> {
        self.in_transaction = false;
        self.batch("IF @@TRANCOUNT > 0 ROLLBACK TRANSACTION")
    }

    fn fetch_page(
        &mut self,
        sql: &str,
        set: usize,
        offset: usize,
        limit: usize,
    ) -> Result<QueryOutcome, DbError> {
        // Devamı okumak sorguyu yeniden çalıştırır; yazan bir ifadede bu kabul edilemez.
        if is_modifying(&DbKind::MsSql, sql) {
            return Err(DbError(
                "Veriyi değiştiren bir ifadenin devamı yüklenemez (yeniden çalıştırmak gerekirdi)"
                    .into(),
            ));
        }
        if let Some(paged) = offset_sql(sql, offset, limit).filter(|_| set == 0) {
            return self.execute(&paged, limit);
        }
        // OFFSET eklenemeyen sorgular (TOP, DISTINCT, UNION, DECLARE...): baştan oku, atla.
        // Yazan ifadeler yukarıda elendi; salt okunur işlem sarmalına gerek yok.
        let outcome = self.guarded(async |client| {
            read_batch(client, sql, offset + limit, Some(set), false).await
        })?;
        Ok(match outcome {
            QueryOutcome::Rows {
                mut result,
                truncated,
            } => {
                result.rows.drain(..offset.min(result.rows.len()));
                QueryOutcome::Rows { result, truncated }
            }
            other => other,
        })
    }

    fn is_alive(&mut self) -> bool {
        let Self {
            client, runtime, ..
        } = self;
        runtime.block_on(async {
            matches!(
                tokio::time::timeout(CONNECT_TIMEOUT, run_batch(client, "SELECT 1")).await,
                Ok(Ok(()))
            )
        })
    }

    fn quote(&self, identifier: &str) -> String {
        bracket(identifier)
    }
}

/// sys.columns'tan bir sütun.
struct ColumnRow {
    name: String,
    data_type: String,
    nullable: bool,
    /// (kısıt adı, ifade)
    default: Option<(String, String)>,
    /// `1,1`
    identity: Option<String>,
    /// Hesaplanan sütunun ifadesi (`PERSISTED` dahil).
    computed: Option<String>,
}

impl MsSqlDriver {
    fn columns(&mut self, id: &str) -> Result<Vec<ColumnRow>, DbError> {
        Ok(self
            .rows(
                &format!(
                    "SELECT c.name, {TYPE_SQL}, CAST(c.is_nullable AS int), \
                            d.name, d.definition, \
                            CAST(i.seed_value AS varchar(50)) + ',' + \
                                CAST(i.increment_value AS varchar(50)), \
                            k.definition + CASE k.is_persisted WHEN 1 THEN ' PERSISTED' ELSE '' END \
                     FROM sys.columns c \
                     JOIN sys.types t ON t.user_type_id = c.user_type_id \
                     LEFT JOIN sys.default_constraints d ON d.object_id = c.default_object_id \
                     LEFT JOIN sys.identity_columns i ON i.object_id = c.object_id \
                                                     AND i.column_id = c.column_id \
                     LEFT JOIN sys.computed_columns k ON k.object_id = c.object_id \
                                                     AND k.column_id = c.column_id \
                     WHERE c.object_id = CAST(@P1 AS int) ORDER BY c.column_id"
                ),
                &[id],
            )?
            .iter()
            .map(|row| ColumnRow {
                name: text(row, 0),
                data_type: text(row, 1),
                nullable: flag(row, 2),
                default: optional(row, 3).zip(optional(row, 4)),
                identity: optional(row, 5),
                computed: optional(row, 6),
            })
            .collect())
    }

    /// CREATE TABLE gövdesindeki sütun satırları.
    fn column_lines(&mut self, id: &str, named_defaults: bool) -> Result<Vec<String>, DbError> {
        Ok(self
            .columns(id)?
            .into_iter()
            .map(|column| {
                let name = bracket(&column.name);
                if let Some(expression) = column.computed {
                    return format!("    {name} AS {expression}");
                }
                let mut line = format!("    {name} {}", column.data_type);
                if let Some(identity) = column.identity {
                    line.push_str(&format!(" IDENTITY({identity})"));
                }
                line.push_str(if column.nullable {
                    " NULL"
                } else {
                    " NOT NULL"
                });
                if let Some((constraint, value)) = column.default {
                    if named_defaults {
                        line.push_str(&format!(" CONSTRAINT {}", bracket(&constraint)));
                    }
                    line.push_str(&format!(" DEFAULT {value}"));
                }
                line
            })
            .collect())
    }
}

// ---- Bağlantı ----

/// Formdaki "Sunucu" alanının çözümlenmiş hali. SSMS'teki yazımlar kabul edilir:
/// `sunucu`, `sunucu\\ORNEK`, `sunucu,1450`, `tcp:sunucu`, `.` ve `(local)`.
#[derive(Debug, PartialEq)]
pub struct Server {
    pub host: String,
    /// Portu SQL Server Browser'a sorulacak örnek. Port elle yazıldıysa `None`.
    pub instance: Option<String>,
    pub port: u16,
}

impl Server {
    pub fn parse(config: &ConnectionConfig) -> Self {
        let written = config.host.as_deref().unwrap_or("localhost").trim();
        let written = written.strip_prefix("tcp:").unwrap_or(written);
        let (address, comma_port) = match written.rsplit_once(',') {
            Some((address, port)) if port.trim().parse::<u16>().is_ok() => {
                (address.trim(), port.trim().parse().ok())
            }
            _ => (written, None),
        };
        let (host, instance) = match address.split_once('\\') {
            Some((host, instance)) => (host.trim(), Some(instance.trim())),
            None => (address, None),
        };
        let port = comma_port.or(config.port).unwrap_or(DEFAULT_PORT);
        Self {
            host: match host {
                "" | "." | "(local)" => "localhost".into(),
                host => host.into(),
            },
            // Form portu hep 1433 ile açılır: değiştirilmediyse örneğin kendi portu sorulur.
            // MSSQLSERVER varsayılan örneğin adıdır, Browser'a sorulmaz.
            instance: instance
                .filter(|name| !name.is_empty() && !name.eq_ignore_ascii_case("MSSQLSERVER"))
                .filter(|_| port == DEFAULT_PORT && comma_port.is_none())
                .map(str::to_string),
            port,
        }
    }
}

/// Örneğin TCP portunu sunucudaki SQL Server Browser hizmetine sorar (MS-SQLR).
async fn instance_port(host: &str, instance: &str, browser_port: u16) -> Result<u16, DbError> {
    let unreachable = || {
        DbError(format!(
            "\"{instance}\" örneğinin portu öğrenilemedi: {host} üzerindeki SQL Server Browser \
             yanıt vermedi (UDP {browser_port}). Hizmet kapalı ya da güvenlik duvarı engelliyor \
             olabilir; örneğin portunu Port alanına yazın."
        ))
    };
    let addresses = tokio::net::lookup_host((host, browser_port))
        .await
        .map_err(|error| DbError(format!("{host} bulunamadı: {error}")))?;
    let mut request = vec![4u8];
    request.extend_from_slice(instance.as_bytes());
    request.push(0);
    for address in addresses {
        let local = if address.is_ipv4() {
            "0.0.0.0:0"
        } else {
            "[::]:0"
        };
        let Ok(socket) = tokio::net::UdpSocket::bind(local).await else {
            continue;
        };
        // UDP paketi kaybolabilir: iki kez dene.
        for _ in 0..2 {
            let mut reply = [0u8; 4096];
            let received = async {
                socket.connect(address).await?;
                socket.send(&request).await?;
                socket.recv(&mut reply).await
            };
            match tokio::time::timeout(Duration::from_secs(1), received).await {
                Ok(Ok(length)) => {
                    return browser_reply_port(&reply[..length]).ok_or_else(|| {
                        DbError(format!(
                            "\"{instance}\" örneği TCP bağlantısı kabul etmiyor (SQL Server \
                             Configuration Manager'da TCP/IP kapalı olabilir)"
                        ))
                    });
                }
                // Port kapalı (ICMP reddi): beklemeye gerek yok.
                Ok(Err(_)) => break,
                Err(_) => {}
            }
        }
    }
    Err(unreachable())
}

/// Yanıt: 0x05, u16 uzunluk, `ServerName;DB;InstanceName;X;...;tcp;51433;...;;`.
fn browser_reply_port(reply: &[u8]) -> Option<u16> {
    let body = String::from_utf8_lossy(reply.get(3..)?);
    let mut fields = body.split(';');
    while let (Some(key), Some(value)) = (fields.next(), fields.next()) {
        if key.eq_ignore_ascii_case("tcp") {
            return value.trim().parse().ok();
        }
    }
    None
}

fn login_method(config: &ConnectionConfig, password: Option<&str>) -> AuthMethod {
    let password = password.unwrap_or("");
    match config.login {
        SqlLogin::Password => {
            AuthMethod::sql_server(config.user.as_deref().unwrap_or("sa"), password)
        }
        SqlLogin::Windows => {
            AuthMethod::windows(config.user.as_deref().unwrap_or_default(), password)
        }
        SqlLogin::Integrated => AuthMethod::Integrated,
    }
}

async fn open(config: &ConnectionConfig, password: Option<&str>) -> Result<SqlClient, DbError> {
    let server = Server::parse(config);
    let (mut host, mut port) = (server.host, server.port);
    if let Some(instance) = &server.instance {
        port = instance_port(&host, instance, BROWSER_PORT).await?;
    }
    // "Tercih et": sunucu şifreleme desteklemiyorsa şifresiz yeniden denenir.
    let mut plain = false;
    // Azure SQL girişten sonra başka bir adrese yönlendirebilir (en fazla birkaç kez).
    for _ in 0..4 {
        let mut options = Config::new();
        options.host(&host);
        options.port(port);
        options.application_name(crate::app_info::APP_NAME);
        options.handshake_timeout(Some(HANDSHAKE_TIMEOUT));
        options.authentication(login_method(config, password));
        if let Some(database) = config.database.as_deref().filter(|name| !name.is_empty()) {
            options.database(database);
        }
        options.encryption(match config.ssl_mode {
            // "Off": yalnızca giriş paketi (şifre) korunur, veri şifresiz gider.
            SslMode::Disable => EncryptionLevel::Off,
            SslMode::Prefer if plain => EncryptionLevel::NotSupported,
            SslMode::Prefer => EncryptionLevel::On,
            SslMode::Require | SslMode::VerifyFull => EncryptionLevel::Required,
        });
        if config.ssl_mode == SslMode::VerifyFull {
            if let Some(path) = config.ssl_ca.as_deref().filter(|path| !path.is_empty()) {
                options.trust_cert_ca(path);
            }
        } else {
            options.trust_cert();
        }

        // Tünel varsa yerel ucuna bağlan; sunucunun adı yine `options.host`'ta.
        let (dial_host, dial_port) = match &config.dial {
            Some((host, port)) => (host.as_str(), *port),
            None => (host.as_str(), port),
        };
        let tcp = tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect((dial_host, dial_port)))
            .await
            .map_err(|_| DbError(format!("{host}:{port} yanıt vermedi (zaman aşımı)")))?
            .map_err(|error| DbError(format!("{host}:{port} adresine bağlanılamadı: {error}")))?;
        tcp.set_nodelay(true).ok();
        match Client::connect(options, tcp.compat_write()).await {
            Ok(client) => return Ok(client),
            Err(tiberius::error::Error::Routing {
                host: next_host,
                port: next_port,
            }) => {
                if config.dial.is_some() {
                    return Err(DbError(format!(
                        "Sunucu bağlantıyı {next_host}:{next_port} adresine yönlendiriyor; SSH \
                         tüneli yalnızca {host} adresine gidiyor. Azure SQL'de sunucunun bağlantı \
                         ilkesini \"Proxy\" yapın."
                    )));
                }
                (host, port) = (next_host, next_port);
                plain = false;
            }
            Err(tiberius::error::Error::Protocol(reason))
                if config.ssl_mode == SslMode::Prefer
                    && !plain
                    && reason.contains("encryption level") =>
            {
                plain = true;
            }
            Err(tiberius::error::Error::Gssapi(reason)) => {
                return Err(DbError(format!(
                    "Kerberos ile girilemedi. Geçerli bir bilet olduğundan (`klist`) ve sunucu \
                     adının tam yazıldığından emin olun; gerekirse `kinit kullanıcı@ALAN` \
                     çalıştırın.\n{reason}"
                )));
            }
            // 18452 "untrusted domain": Linux'taki SQL Server, NTLM'i şifreye bakmadan reddeder.
            Err(error)
                if config.login == SqlLogin::Windows && error.code() == Some(NTLM_REFUSED) =>
            {
                return Err(DbError(format!(
                    "{}\nSunucu bu etki alanına güvenmiyor ya da NTLM kabul etmiyor (Linux'taki SQL \
                     Server kabul etmez). \"Bu oturum\" (Kerberos) ile girmeyi deneyin.",
                    DbError::from(error)
                )));
            }
            Err(error) => return Err(error.into()),
        }
    }
    Err(DbError("Sunucu bağlantıyı sürekli yönlendiriyor".into()))
}

// ---- Çalıştırma ----

/// Sunucuda çalışan sorguyu durdurur ve onayını bekler. Onay gelmezse bağlantı bir daha
/// kullanılamaz duruma geçer; havuz `is_alive` ile bunu görüp yeniden bağlanır.
async fn stop_query(client: &mut SqlClient) -> Result<(), DbError> {
    tokio::time::timeout(CANCEL_TIMEOUT, client.cancel_query())
        .await
        .map_err(|_| DbError("Sunucu iptal isteğini onaylamadı; bağlantı yenilenecek".into()))??;
    Ok(())
}

/// Sonucu önemsiz bir batch'i sonuna kadar çalıştırır.
async fn run_batch(client: &mut SqlClient, sql: &str) -> Result<(), DbError> {
    client.simple_query(sql).await?.into_results().await?;
    Ok(())
}

async fn parameterized(
    client: &mut SqlClient,
    sql: &str,
    params: &[&str],
) -> Result<Vec<Vec<Value>>, DbError> {
    let params: Vec<&dyn tiberius::ToSql> = params
        .iter()
        .map(|param| param as &dyn tiberius::ToSql)
        .collect();
    let rows = client
        .query(sql, &params)
        .await?
        .into_first_result()
        .await?;
    Ok(rows.iter().map(row_values).collect())
}

/// Batch'i çalıştırıp sonuç kümelerini okur, her birinden en fazla `max_rows` satır.
/// `only` verildiyse yalnızca o sıradakini. Gerisine gerek kalmadığında sunucu durdurulur;
/// batch yazan bir ifade de içeriyorsa sonuna kadar yürütülür (yazma yarım kalmasın).
async fn read_batch(
    client: &mut SqlClient,
    sql: &str,
    max_rows: usize,
    only: Option<usize>,
    modifying: bool,
) -> Result<QueryOutcome, DbError> {
    struct Set {
        columns: Vec<String>,
        rows: Vec<Vec<Value>>,
        truncated: bool,
    }
    let can_stop = !modifying && (only.is_some() || is_single_select(sql));
    let mut sets: Vec<Set> = Vec::new();
    let mut stopped = false;
    let mut stream = client.simple_query(sql).await?;
    while let Some(item) = stream.try_next().await? {
        match item {
            QueryItem::Metadata(metadata) => {
                let columns = metadata.columns().iter().map(|column| match column.name() {
                    "" => "(adsız)".to_string(),
                    name => name.to_string(),
                });
                sets.push(Set {
                    columns: columns.collect(),
                    rows: Vec::new(),
                    truncated: false,
                });
            }
            QueryItem::Row(row) => {
                let ix = sets.len().saturating_sub(1);
                if only.is_some_and(|wanted| wanted != ix) {
                    continue;
                }
                let Some(set) = sets.last_mut() else {
                    continue;
                };
                if set.rows.len() < max_rows {
                    set.rows.push(row_values(&row));
                } else {
                    set.truncated = true;
                    if can_stop {
                        stopped = true;
                        break;
                    }
                }
            }
        }
    }
    drop(stream);
    if stopped {
        // Kalan satırları okuyup atmak yerine sunucuya "yeter" de.
        stop_query(client).await?;
    }
    let mut outcomes: Vec<QueryOutcome> = sets
        .into_iter()
        .map(|set| QueryOutcome::Rows {
            result: QueryResult {
                columns: set.columns,
                rows: set.rows,
            },
            truncated: set.truncated,
        })
        .collect();
    if let Some(ix) = only {
        if ix < outcomes.len() {
            return Ok(outcomes.swap_remove(ix));
        }
        return Err(DbError("sorgu bu kez o sonucu döndürmedi".into()));
    }
    match outcomes.len() {
        0 => Ok(QueryOutcome::Affected(parameterless_count(client).await?)),
        1 => Ok(outcomes.remove(0)),
        _ => Ok(QueryOutcome::Many(outcomes)),
    }
}

/// Tek bir SELECT mi (yani tek sonuç kümesi)? Emin olunamayan her şeye `false`.
fn is_single_select(sql: &str) -> bool {
    let words = sql_words(sql, true);
    let count = |wanted: &[&str]| {
        words
            .iter()
            .filter(|word| wanted.contains(&word.as_str()))
            .count()
    };
    matches!(words.first().map(String::as_str), Some("SELECT" | "WITH"))
        && count(&["SELECT"]) == 1 + count(&["UNION", "EXCEPT", "INTERSECT"])
        && count(&[
            "EXEC", "EXECUTE", "DECLARE", "IF", "WHILE", "BEGIN", "SET", "PRINT",
        ]) == 0
}

/// Az önceki batch'in son ifadesinin etkilediği satır sayısı.
async fn parameterless_count(client: &mut SqlClient) -> Result<usize, DbError> {
    let row = client
        .simple_query("SELECT @@ROWCOUNT")
        .await?
        .into_row()
        .await?;
    Ok(row.and_then(|row| row.get::<i32, _>(0)).unwrap_or(0).max(0) as usize)
}

/// Sayfalamayı SQL'e çevirir; sorgunun biçimi uygun değilse `None`. SQL Server'da `LIMIT`
/// yoktur ve `OFFSET` yalnızca `ORDER BY` ile yazılabilir.
fn offset_sql(sql: &str, offset: usize, limit: usize) -> Option<String> {
    let base = sql.trim().trim_end_matches(';').trim_end();
    // Yalnızca en dıştaki sözcükler: alt sorgunun ORDER BY'ı ya da TOP'u bizi ilgilendirmez.
    let words = sql_words(base, true);
    if words.first().map(String::as_str) != Some("SELECT") {
        return None;
    }
    const UNSUITABLE: &[&str] = &[
        "SELECT",
        "TOP",
        "DISTINCT",
        "UNION",
        "EXCEPT",
        "INTERSECT",
        "OFFSET",
        "FOR",
        "OPTION",
        "INTO",
        "WITH",
    ];
    if words[1..]
        .iter()
        .any(|word| UNSUITABLE.contains(&word.as_str()))
    {
        return None;
    }
    let ordered = words.windows(2).any(|pair| pair == ["ORDER", "BY"]);
    let order = if ordered {
        ""
    } else {
        "\nORDER BY (SELECT NULL)"
    };
    // Yeni satır: sorgu `-- yorum` ile bitiyorsa eklediğimiz kısım yoruma karışmasın.
    Some(format!(
        "{base}{order}\nOFFSET {offset} ROWS FETCH NEXT {} ROWS ONLY",
        limit + 1
    ))
}

// ---- Değerler ----

/// Metin parametresini sütunun tipine çeviren yer tutucu.
fn typed_placeholder(n: usize, data_type: &str) -> String {
    let base = data_type
        .split('(')
        .next()
        .unwrap_or_default()
        .to_lowercase();
    match base.as_str() {
        // `varchar(5)`'e CAST uzun metni sessizce keserdi; `max` ile sunucu hata verir.
        "varchar" | "char" | "text" => format!("CAST(@P{n} AS varchar(max))"),
        // `0x1F2E` yazımı.
        "binary" | "varbinary" | "image" => format!("CONVERT(varbinary(max), @P{n}, 1)"),
        // 121: `yyyy-aa-gg ss:dd:ss.mmm`, sunucunun dilinden bağımsız.
        "datetime" | "smalldatetime" => format!("CONVERT({data_type}, @P{n}, 121)"),
        "bit" | "tinyint" | "smallint" | "int" | "bigint" | "decimal" | "numeric" | "money"
        | "smallmoney" | "float" | "real" | "date" | "time" | "datetime2" | "datetimeoffset"
        | "uniqueidentifier" | "xml" => format!("CAST(@P{n} AS {data_type})"),
        _ => format!("@P{n}"),
    }
}

fn row_values(row: &tiberius::Row) -> Vec<Value> {
    row.cells()
        .map(|(column, data)| to_value(data, column.column_type()))
        .collect()
}

fn to_value(data: &ColumnData<'static>, column_type: ColumnType) -> Value {
    let is_money = matches!(column_type, ColumnType::Money | ColumnType::Money4);
    match data {
        ColumnData::U8(Some(n)) => Value::Integer((*n).into()),
        ColumnData::I16(Some(n)) => Value::Integer((*n).into()),
        ColumnData::I32(Some(n)) => Value::Integer((*n).into()),
        ColumnData::I64(Some(n)) => Value::Integer(*n),
        ColumnData::Bit(Some(on)) => Value::Integer((*on).into()),
        // money dört ondalıklıdır; kayan nokta gibi gösterme.
        ColumnData::F64(Some(x)) if is_money => Value::Numeric(format!("{x:.4}")),
        ColumnData::F64(Some(x)) => Value::Real(*x),
        // 0.1 (f32) doğrudan f64'e çevrilirse 0.10000000149 görünür.
        ColumnData::F32(Some(x)) => Value::Real(x.to_string().parse().unwrap_or((*x).into())),
        ColumnData::Numeric(Some(n)) => Value::Numeric(decimal_text(n.value(), n.scale())),
        ColumnData::String(Some(s)) => Value::Text(s.to_string()),
        ColumnData::Guid(Some(id)) => Value::Text(id.to_string().to_uppercase()),
        ColumnData::Binary(Some(bytes)) => Value::Blob(bytes.to_vec()),
        ColumnData::Xml(Some(xml)) => Value::Text(xml.to_string()),
        ColumnData::DateTime(Some(_)) => decoded::<NaiveDateTime>(data, |at| {
            // datetime'ın adımı 1/300 saniye; SQL Server milisaniyeye yuvarlayıp gösterir.
            date_time(at + chrono::Duration::nanoseconds(500_000), 3)
        }),
        ColumnData::SmallDateTime(Some(_)) | ColumnData::DateTime2(Some(_)) => {
            decoded::<NaiveDateTime>(data, |at| date_time(at, 7))
        }
        ColumnData::Date(Some(_)) => decoded::<NaiveDate>(data, |date| date.to_string()),
        ColumnData::Time(Some(_)) => decoded::<NaiveTime>(data, |time| clock(time, 7)),
        ColumnData::DateTimeOffset(Some(_)) => decoded::<DateTime<FixedOffset>>(data, |at| {
            format!("{} {}", date_time(at.naive_local(), 7), at.offset())
        }),
        _ => Value::Null,
    }
}

fn decoded<'a, T: FromSql<'a>>(
    data: &'a ColumnData<'static>,
    show: impl FnOnce(T) -> String,
) -> Value {
    match T::from_sql(data) {
        Ok(Some(value)) => Value::Text(show(value)),
        Ok(None) => Value::Null,
        Err(error) => Value::Text(format!("<okunamadı: {error}>")),
    }
}

fn date_time(at: NaiveDateTime, digits: usize) -> String {
    format!("{} {}", at.date(), clock(at.time(), digits))
}

/// `14:05:00` ya da kesirliyse `14:05:00.1234567` (en fazla `digits` hane, sondaki sıfırlar
/// olmadan: SQL Server yediden çok hane kabul etmez).
fn clock(time: NaiveTime, digits: usize) -> String {
    let fraction = format!("{:09}", time.nanosecond() % 1_000_000_000);
    let fraction = fraction[..digits].trim_end_matches('0');
    let mut text = format!(
        "{:02}:{:02}:{:02}",
        time.hour(),
        time.minute(),
        time.second()
    );
    if !fraction.is_empty() {
        text.push('.');
        text.push_str(fraction);
    }
    text
}

/// Ölçekli tam sayıyı ondalık metne çevirir: (-1250, 2) → `-12.50`.
fn decimal_text(value: i128, scale: u8) -> String {
    let sign = if value < 0 { "-" } else { "" };
    let scale = scale as usize;
    let digits = format!("{:0width$}", value.unsigned_abs(), width = scale + 1);
    let (whole, fraction) = digits.split_at(digits.len() - scale);
    if fraction.is_empty() {
        format!("{sign}{whole}")
    } else {
        format!("{sign}{whole}.{fraction}")
    }
}

fn text(row: &[Value], ix: usize) -> String {
    optional(row, ix).unwrap_or_default()
}

fn optional(row: &[Value], ix: usize) -> Option<String> {
    match row.get(ix) {
        None | Some(Value::Null) => None,
        Some(value) => Some(value.to_string()),
    }
}

fn flag(row: &[Value], ix: usize) -> bool {
    matches!(row.get(ix), Some(Value::Integer(n)) if *n != 0)
}

/// Adı köşeli ayraçla tırnaklar; içindeki `]` ikilenir.
fn bracket(name: &str) -> String {
    format!("[{}]", name.replace(']', "]]"))
}

fn bracket_list(names: &[String]) -> String {
    names
        .iter()
        .map(|name| bracket(name))
        .collect::<Vec<_>>()
        .join(", ")
}

/// SQL Server varsayılanları `((0))` diye saklar: bütünü saran ayraçları soyar.
fn strip_parentheses(expression: &str) -> &str {
    let mut current = expression.trim();
    while let Some(inner) = current
        .strip_prefix('(')
        .and_then(|rest| rest.strip_suffix(')'))
    {
        let mut depth = 0i32;
        let balanced = inner.chars().all(|ch| {
            match ch {
                '(' => depth += 1,
                ')' => depth -= 1,
                _ => {}
            }
            depth >= 0
        });
        if !balanced || depth != 0 {
            break;
        }
        current = inner.trim();
    }
    current
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_values() {
        assert_eq!(decimal_text(-1250, 2), "-12.50");
        assert_eq!(decimal_text(5, 3), "0.005");
        assert_eq!(decimal_text(-5, 3), "-0.005");
        assert_eq!(decimal_text(42, 0), "42");
        assert_eq!(strip_parentheses("((0))"), "0");
        assert_eq!(strip_parentheses("(getdate())"), "getdate()");
        assert_eq!(strip_parentheses("((1)+(2))"), "(1)+(2)");
        let time = NaiveTime::from_hms_nano_opt(14, 5, 0, 123_456_700).unwrap();
        assert_eq!(clock(time, 7), "14:05:00.1234567");
        assert_eq!(
            clock(NaiveTime::from_hms_opt(1, 2, 3).unwrap(), 7),
            "01:02:03"
        );
        assert_eq!(bracket("a]b"), "[a]]b]");
    }

    #[test]
    fn pages_only_simple_selects() {
        assert_eq!(
            offset_sql("SELECT * FROM t ORDER BY id;", 10, 5).unwrap(),
            "SELECT * FROM t ORDER BY id\nOFFSET 10 ROWS FETCH NEXT 6 ROWS ONLY"
        );
        assert!(
            offset_sql(
                "select * from t where a in (select top 1 b from u order by b)",
                10,
                5
            )
            .unwrap()
            .contains("ORDER BY (SELECT NULL)")
        );
        for sql in [
            "select top 20000 * from t",
            "select distinct a from t",
            "select a from t union all select a from u",
            "with x as (select 1 a) select * from x",
            "declare @x int = 1; select * from t where a = @x",
        ] {
            assert!(offset_sql(sql, 10, 5).is_none(), "{sql}");
        }
        // Köşeli ayraçlı ad anahtar sözcük sayılmaz.
        assert!(offset_sql("select [top] from t", 10, 5).is_some());
    }

    #[test]
    fn parses_server_names() {
        let parse = |host: &str, port: u16| {
            let server = Server::parse(&ConnectionConfig {
                host: Some(host.into()),
                port: Some(port),
                ..Default::default()
            });
            (server.host, server.instance, server.port)
        };
        let some = |name: &str| Some(name.to_string());
        assert_eq!(parse("db", 1433), ("db".into(), None, 1433));
        assert_eq!(
            parse(r"db\SQLEXPRESS", 1433),
            ("db".into(), some("SQLEXPRESS"), 1433)
        );
        // Port elle yazıldıysa örnek adına gerek yok.
        assert_eq!(parse(r"db\SQLEXPRESS", 50100), ("db".into(), None, 50100));
        assert_eq!(parse(r"tcp:db\X, 1500", 1433), ("db".into(), None, 1500));
        assert_eq!(
            parse(r".\SQLEXPRESS", 1433),
            ("localhost".into(), some("SQLEXPRESS"), 1433)
        );
        assert_eq!(parse(r"db\MSSQLSERVER", 1433), ("db".into(), None, 1433));

        let reply =
            b"\x05\x00\x00ServerName;DB;InstanceName;X;IsClustered;No;Version;16.0.1;tcp;51433;;";
        assert_eq!(browser_reply_port(reply), Some(51433));
        assert_eq!(
            browser_reply_port(b"\x05\x00\x00ServerName;DB;np;x;;"),
            None
        );
        assert_eq!(browser_reply_port(b""), None);
    }

    #[test]
    fn recognizes_single_selects() {
        for sql in [
            "select * from t",
            "with x as (select 1 a) select * from x",
            "select 1 union all select 2",
        ] {
            assert!(is_single_select(sql), "{sql}");
        }
        for sql in [
            "select 1 select 2",
            "exec p",
            "declare @x int = 1; select @x",
            "select 1 exec p",
        ] {
            assert!(!is_single_select(sql), "{sql}");
        }
    }

    #[test]
    fn casts_parameters() {
        assert_eq!(
            typed_placeholder(1, "varchar(5)"),
            "CAST(@P1 AS varchar(max))"
        );
        assert_eq!(
            typed_placeholder(2, "decimal(10,2)"),
            "CAST(@P2 AS decimal(10,2))"
        );
        assert_eq!(
            typed_placeholder(3, "datetime"),
            "CONVERT(datetime, @P3, 121)"
        );
        assert_eq!(typed_placeholder(4, "nvarchar(10)"), "@P4");
        assert_eq!(typed_placeholder(5, "[dbo].[Phone]"), "@P5");
    }
}
