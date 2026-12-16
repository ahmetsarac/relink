pub mod mssql;
pub mod mysql;
pub mod pool;
pub mod postgres;
pub mod sqlite;
pub mod tunnel;

use std::fmt::Display;
use std::sync::Arc;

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

/// Çalışan bir sorguyu başka bir iş parçacığından durdurur (bkz. `DbDriver::canceler`).
/// Durdurulan sorgu, kendi iş parçacığında sunucunun "iptal edildi" hatasıyla biter.
pub trait Canceler: Send + Sync {
    fn cancel(&self) -> Result<(), DbError>;
}

/// Bir SQL ifadesini çalıştırmanın sonucu.
pub enum QueryOutcome {
    /// SELECT gibi satır döndüren ifadeler. `truncated`: satır sınırına ulaşıldı, devamı var.
    Rows {
        result: QueryResult,
        truncated: bool,
    },
    /// INSERT / UPDATE / DELETE / CREATE gibi ifadeler: etkilenen satır sayısı.
    Affected(usize),
    /// Satır ya da sayı değil, bilgi ("İşlem başladı").
    Message(String),
    /// Tek ifadenin (T-SQL batch'i, prosedür) döndürdüğü birden çok sonuç, sırayla.
    Many(Vec<QueryOutcome>),
}

/// Bir tablonun yapısı: ağaçta tablonun altında gösterilir.
#[derive(Debug, Clone, Default)]
pub struct TableDetails {
    pub columns: Vec<ColumnInfo>,
    pub indexes: Vec<IndexInfo>,
    pub foreign_keys: Vec<ForeignKeyInfo>,
    /// CHECK, UNIQUE (ve Postgres'te EXCLUDE) kısıtları.
    pub constraints: Vec<ConstraintInfo>,
}

#[derive(Debug, Clone)]
pub struct ConstraintInfo {
    pub name: String,
    /// "CHECK", "UNIQUE", "EXCLUDE".
    pub kind: String,
    /// Kısıtın tanımı: `(price >= 0)`, `(email)`.
    pub definition: String,
}

#[derive(Debug, Clone)]
pub struct ColumnInfo {
    pub name: String,
    /// Veritabanının kendi yazımıyla tip: `integer`, `varchar(120)`, `TEXT`...
    pub data_type: String,
    pub nullable: bool,
    pub primary_key: bool,
    /// Varsayılan değer ifadesi (`now()`, `0`, `'yeni'`...).
    pub default: Option<String>,
}

#[derive(Debug, Clone)]
pub struct IndexInfo {
    pub name: String,
    /// Index'in kapsadığı sütunlar, virgülle: `customer_id, placed_on`.
    pub columns: String,
    pub unique: bool,
}

#[derive(Debug, Clone)]
pub struct ForeignKeyInfo {
    pub name: String,
    pub columns: String,
    /// Bağlanılan tablo ve sütunları: `customers(id)`.
    pub references: String,
    /// Aynı bilginin ayrıştırılmış hali: ilgili satırı açmak için.
    pub link: ForeignLink,
}

/// Yabancı anahtarın iki ucu. `columns` ile `target_columns` aynı sıradadır.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ForeignLink {
    pub columns: Vec<String>,
    pub target_schema: String,
    pub target_table: String,
    pub target_columns: Vec<String>,
}

/// `WHERE` koşulunda bir değer. `number`: olduğu gibi yazılır; metin tırnaklanır.
pub fn sql_literal(kind: &DbKind, value: &str, number: bool) -> String {
    if number {
        return value.to_string();
    }
    let quoted = value.replace('\'', "''");
    match kind {
        // MySQL'de ters eğik çizgi de kaçış karakteridir.
        DbKind::MySql => format!("'{}'", quoted.replace('\\', "\\\\")),
        // `N`: Türkçe gibi ASCII dışı harfler korunsun.
        DbKind::MsSql => format!("N'{quoted}'"),
        DbKind::Sqlite | DbKind::Postgres => format!("'{quoted}'"),
    }
}

/// Adı o veritabanının tırnağıyla yazar.
pub fn quote_name(kind: &DbKind, name: &str) -> String {
    match kind {
        DbKind::MySql => format!("`{}`", name.replace('`', "``")),
        DbKind::MsSql => format!("[{}]", name.replace(']', "]]")),
        DbKind::Sqlite | DbKind::Postgres => quote_identifier(name),
    }
}

/// Kaydedilecek tek bir satır değişikliği. Değerler metin olarak gönderilir (`None` = NULL);
/// veritabanı onları sütunun tipine çevirir. `key`: satırı bulan birincil anahtar değerleri.
#[derive(Debug, Clone)]
pub enum RowChange {
    /// Yalnızca verilen sütunlar yazılır; diğerleri veritabanının varsayılanını alır.
    Insert {
        values: Vec<(String, Option<String>)>,
    },
    Update {
        key: Vec<(String, Option<String>)>,
        set: Vec<(String, Option<String>)>,
    },
    Delete {
        key: Vec<(String, Option<String>)>,
    },
}

/// Bir değişikliği SQL'e çevirir. Sürücüye özgü kısımlar dışarıdan gelir:
/// `quote` adları tırnaklar, `placeholder(n, sütun)` n'inci parametrenin yazımını verir
/// (`?1`, `?`, `$1::text::integer`), `empty_insert` hiçbir sütun verilmeyen INSERT'in kuyruğu.
/// Dönen liste parametre değerleri (sırasıyla).
pub fn change_sql(
    change: &RowChange,
    table_ref: &str,
    quote: &dyn Fn(&str) -> String,
    placeholder: &dyn Fn(usize, &str) -> String,
    empty_insert: &str,
) -> (String, Vec<Option<String>>) {
    let mut params: Vec<Option<String>> = Vec::new();
    let bind = |column: &str, value: &Option<String>, params: &mut Vec<Option<String>>| {
        params.push(value.clone());
        placeholder(params.len(), column)
    };
    // Anahtar koşulu: NULL bir değer `=` ile eşleşmez, `IS NULL` gerekir.
    let where_clause = |key: &[(String, Option<String>)], params: &mut Vec<Option<String>>| {
        key.iter()
            .map(|(column, value)| match value {
                None => format!("{} IS NULL", quote(column)),
                Some(_) => format!("{} = {}", quote(column), bind(column, value, params)),
            })
            .collect::<Vec<_>>()
            .join(" AND ")
    };
    let sql = match change {
        RowChange::Insert { values } if values.is_empty() => {
            format!("INSERT INTO {table_ref} {empty_insert}")
        }
        RowChange::Insert { values } => {
            let columns: Vec<String> = values.iter().map(|(column, _)| quote(column)).collect();
            let holders: Vec<String> = values
                .iter()
                .map(|(column, value)| bind(column, value, &mut params))
                .collect();
            format!(
                "INSERT INTO {table_ref} ({}) VALUES ({})",
                columns.join(", "),
                holders.join(", ")
            )
        }
        RowChange::Update { key, set } => {
            let assignments: Vec<String> = set
                .iter()
                .map(|(column, value)| {
                    format!("{} = {}", quote(column), bind(column, value, &mut params))
                })
                .collect();
            let condition = where_clause(key, &mut params);
            format!(
                "UPDATE {table_ref} SET {} WHERE {condition}",
                assignments.join(", ")
            )
        }
        RowChange::Delete { key } => {
            let condition = where_clause(key, &mut params);
            format!("DELETE FROM {table_ref} WHERE {condition}")
        }
    };
    (sql, params)
}

/// UPDATE ve DELETE tam olarak bir satırı etkilemeli; aksi halde (satır başkası tarafından
/// silinmiş ya da anahtar benzersiz değil) tüm işlem geri alınır.
pub fn check_single_row(change: &RowChange, affected: usize) -> Result<(), DbError> {
    let expects_one = matches!(change, RowChange::Update { .. } | RowChange::Delete { .. });
    if expects_one && affected != 1 {
        return Err(DbError(format!(
            "Bir değişiklik {affected} satırı etkiledi (1 bekleniyordu): satır bu arada \
             değişmiş ya da silinmiş olabilir. Hiçbir değişiklik kaydedilmedi."
        )));
    }
    Ok(())
}

/// Ağaçta klasör olarak gösterilen nesne türleri.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ObjectKind {
    Table,
    View,
    Index,
    Trigger,
    Sequence,
    Function,
    DataType,
}

impl ObjectKind {
    /// Her veritabanında olan klasörler, ağaçtaki sırayla.
    pub const COMMON: [ObjectKind; 4] = [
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
            ObjectKind::Sequence => "Sequences",
            ObjectKind::Function => "Functions",
            ObjectKind::DataType => "Data Types",
        }
    }

    /// Veri sekmesinde açılabilir mi (SELECT * yapılabilir)?
    pub fn has_data(self) -> bool {
        matches!(self, ObjectKind::Table | ObjectKind::View)
    }
}

pub trait DbDriver: Send {
    /// Verilen türdeki nesnelerin adlarını (alfabetik) döndürür.
    /// Veritabanındaki şemalar (Postgres: `public`, `sales`...; SQLite: `main` ve
    /// varsa ATTACH edilmiş veritabanları). Ağaçta bağlantının altında görünürler.
    fn list_schemas(&mut self) -> Result<Vec<String>, DbError>;

    /// Bir şemadaki, verilen türdeki nesnelerin adlarını (alfabetik) döndürür.
    fn list_objects(&mut self, schema: &str, kind: ObjectKind) -> Result<Vec<String>, DbError>;

    /// Bu veritabanında ağaçta hangi klasörler var (sırayla).
    fn object_kinds(&self) -> Vec<ObjectKind> {
        ObjectKind::COMMON.to_vec()
    }

    /// Bir nesnenin tanımı (CREATE ...): fonksiyon gövdesi, sequence, tip, index, trigger.
    /// Tablo ve görünüm için `table_ddl`.
    fn object_definition(
        &mut self,
        schema: &str,
        name: &str,
        kind: ObjectKind,
    ) -> Result<String, DbError> {
        match kind {
            ObjectKind::Table | ObjectKind::View => self.table_ddl(schema, name),
            _ => Err(DbError(format!(
                "{} tanımı bu veritabanında gösterilemiyor",
                kind.label()
            ))),
        }
    }

    /// Bir tablonun sütunları, index'leri ve yabancı anahtarları.
    fn describe_table(&mut self, schema: &str, table: &str) -> Result<TableDetails, DbError>;

    /// Değişiklikleri TEK bir işlem (transaction) içinde uygular: biri başarısız olursa
    /// hiçbiri kalıcı olmaz. Etkilenen toplam satır sayısını döndürür.
    fn apply_changes(
        &mut self,
        schema: &str,
        table: &str,
        columns: &[ColumnInfo],
        changes: &[RowChange],
    ) -> Result<usize, DbError>;
    /// TEK bir SQL ifadesini çalıştırır. Satır döndürüyorsa en fazla `max_rows` satır okur.
    fn execute(&mut self, sql: &str, max_rows: usize) -> Result<QueryOutcome, DbError>;

    /// Elle işlem (otomatik commit kapalı): aç, onayla, geri al.
    fn begin(&mut self) -> Result<(), DbError> {
        self.execute("BEGIN", 0).map(|_| ())
    }
    fn commit(&mut self) -> Result<(), DbError> {
        self.execute("COMMIT", 0).map(|_| ())
    }
    fn rollback(&mut self) -> Result<(), DbError> {
        self.execute("ROLLBACK", 0).map(|_| ())
    }

    /// Bir sorgunun `offset`'ten sonraki en fazla `limit` satırı ("devamını yükle").
    /// Sorgu `LIMIT/OFFSET` ile yeniden çalıştırılır. `set`: ifade birden çok sonuç
    /// döndürdüyse (`QueryOutcome::Many`) kaçıncısı.
    fn fetch_page(
        &mut self,
        sql: &str,
        _set: usize,
        offset: usize,
        limit: usize,
    ) -> Result<QueryOutcome, DbError> {
        self.execute(&paged_sql(sql, offset, limit), limit)
    }

    /// Ağaçta görünen bir tablo adı için "tablonun içeriğini getir" SQL'i. Adın nasıl
    /// tırnaklanacağını (ve şema içerip içermediğini) her sürücü kendisi bilir.
    /// Bağlantı hâlâ kullanılabilir mi? Havuz, bir işlem hata verdiğinde bunu sorar:
    /// bağlantı kopmuşsa yeniden bağlanıp işlemi bir kez daha dener.
    fn is_alive(&mut self) -> bool {
        true
    }

    /// Tablonun (ya da görünümün) oluşturma SQL'i: `CREATE TABLE ...` ve index'leri.
    fn table_ddl(&mut self, schema: &str, table: &str) -> Result<String, DbError>;

    /// Otomatik tamamlama için tüm tabloların (ve görünümlerin) sütunları:
    /// (şema, tablo, sütun) satırları, tablo tablo ve sütun sırasıyla. Sistem şemaları hariç.
    fn catalog(&mut self) -> Result<Vec<(String, String, String)>, DbError>;

    /// Bu bağlantıda çalışan sorguyu durdurabilen bir tutamaç. Bağlantı açılınca bir kez
    /// alınır ve havuzda sürücünün yanında saklanır: sorgu çalışırken sürücü kilitli
    /// olduğundan iptal sürücüye dokunmadan çalışmalı.
    fn canceler(&self) -> Option<Arc<dyn Canceler>> {
        None
    }

    /// Bir adı (şema, tablo, sütun) SQL'e güvenle koymak için tırnaklar. Postgres ve SQLite
    /// çift tırnak kullanır; MySQL bunu ters tırnakla değiştirir.
    fn quote(&self, identifier: &str) -> String {
        quote_identifier(identifier)
    }

    /// Bir tablonun içeriğini getiren SQL. Şema, tablo ve sütun adları ayrı ayrı tırnaklanır,
    /// böylece adlarında nokta, boşluk ya da tırnak olsa bile doğru çalışır.
    ///
    /// `filter`: kullanıcının yazdığı `WHERE` koşulu (olduğu gibi eklenir; kendi
    /// veritabanında istediği koşulu yazabilir). `order_by`: (sütun, artan mı).
    fn select_sql(
        &self,
        schema: &str,
        table: &str,
        filter: Option<&str>,
        order_by: Option<(&str, bool)>,
    ) -> String {
        let mut sql = format!("SELECT * FROM {}.{}", self.quote(schema), self.quote(table));
        if let Some(filter) = filter.map(str::trim).filter(|filter| !filter.is_empty()) {
            sql.push_str(" WHERE ");
            sql.push_str(filter);
        }
        if let Some((column, ascending)) = order_by {
            sql.push_str(" ORDER BY ");
            sql.push_str(&self.quote(column));
            sql.push_str(if ascending { " ASC" } else { " DESC" });
        }
        sql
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
/// İfade veriyi ya da şemayı değiştirir mi (INSERT, UPDATE, DELETE, DROP, ALTER, CREATE...)?
/// Salt okunur ve prod bağlantılarındaki koruma için. Baştaki yorumlar atlanır; `WITH`
/// ile başlayanlarda gövdede bu sözcükler aranır.
pub fn is_modifying(kind: &DbKind, sql: &str) -> bool {
    if *kind == DbKind::MsSql {
        return is_modifying_tsql(sql);
    }
    const WRITES: &[&str] = &[
        "INSERT", "UPDATE", "DELETE", "MERGE", "UPSERT", "REPLACE", "DROP", "ALTER", "CREATE",
        "TRUNCATE", "GRANT", "REVOKE", "RENAME", "COMMENT", "VACUUM", "REINDEX", "CLUSTER", "COPY",
        "LOAD", "CALL", "DO", "REFRESH", "IMPORT", "LOCK",
    ];
    let mut rest = sql.trim_start();
    loop {
        if let Some(after) = rest.strip_prefix("--") {
            rest = after
                .split_once('\n')
                .map(|(_, tail)| tail)
                .unwrap_or("")
                .trim_start();
        } else if let Some(after) = rest.strip_prefix("/*") {
            rest = after
                .split_once("*/")
                .map(|(_, tail)| tail)
                .unwrap_or("")
                .trim_start();
        } else {
            break;
        }
    }
    let words: Vec<String> = rest
        .split(|ch: char| !ch.is_alphanumeric() && ch != '_')
        .filter(|word| !word.is_empty())
        .map(|word| word.to_uppercase())
        .collect();
    match words.first().map(String::as_str) {
        Some("WITH") => words
            .iter()
            .any(|word| matches!(word.as_str(), "INSERT" | "UPDATE" | "DELETE" | "MERGE")),
        Some(first) => WRITES.contains(&first),
        None => false,
    }
}

/// SQL'deki çıplak sözcükler, büyük harfle: metin sabitleri, tırnaklı adlar ("a", `a`, [a])
/// ve yorumlar atlanır. `outer_only`: parantez içindekiler de atlanır.
pub fn sql_words(sql: &str, outer_only: bool) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut depth = 0usize;
    let mut chars = sql.chars().peekable();
    while let Some(ch) = chars.next() {
        // `@değişken` ve `#geçici_tablo` tek sözcüktür; `@update` bir UPDATE değildir.
        if ch.is_alphanumeric() || matches!(ch, '_' | '@' | '#') {
            word.push(ch);
            continue;
        }
        if !word.is_empty() {
            if depth == 0 || !outer_only {
                words.push(word.to_uppercase());
            }
            word.clear();
        }
        let mut skip_until = |end: char| while chars.next().is_some_and(|next| next != end) {};
        match ch {
            '\'' | '"' | '`' => skip_until(ch),
            '[' => skip_until(']'),
            '-' if chars.peek() == Some(&'-') => {
                while chars.next().is_some_and(|next| next != '\n') {}
            }
            '/' if chars.peek() == Some(&'*') => {
                chars.next();
                let mut previous = ' ';
                for next in chars.by_ref() {
                    if previous == '*' && next == '/' {
                        break;
                    }
                    previous = next;
                }
            }
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    if !word.is_empty() && (depth == 0 || !outer_only) {
        words.push(word.to_uppercase());
    }
    words
}

/// T-SQL'de ifadeler `;` olmadan art arda yazılabilir (`SELECT 1 DELETE FROM t`); bu yüzden
/// yalnızca ilk sözcüğe değil bütün metne bakılır. Aranan sözcüklerin hepsi ayrılmıştır:
/// tırnaksız ad olarak kullanılamazlar.
fn is_modifying_tsql(sql: &str) -> bool {
    const WRITES: &[&str] = &[
        "INSERT",
        "UPDATE",
        "DELETE",
        "MERGE",
        "DROP",
        "ALTER",
        "CREATE",
        "TRUNCATE",
        "GRANT",
        "REVOKE",
        "DENY",
        "BACKUP",
        "RESTORE",
        "DBCC",
        "KILL",
        "RECONFIGURE",
        "SHUTDOWN",
        "WRITETEXT",
        "UPDATETEXT",
    ];
    // Bunlardan biriyle başlamayan bir batch, EXEC yazılmadan çağrılan bir prosedürdür.
    const STARTS: &[&str] = &[
        "SELECT",
        "WITH",
        "DECLARE",
        "SET",
        "IF",
        "WHILE",
        "BEGIN",
        "PRINT",
        "USE",
        "COMMIT",
        "ROLLBACK",
        "SAVE",
        "WAITFOR",
        "RAISERROR",
        "THROW",
        "RETURN",
        "GOTO",
        "OPEN",
        "FETCH",
        "CLOSE",
        "DEALLOCATE",
        "END",
    ];
    // Yalnızca bilgi veren sistem prosedürleri.
    const READ_PROCEDURES: &[&str] = &[
        "SP_HELP",
        "SP_HELPTEXT",
        "SP_HELPINDEX",
        "SP_HELPCONSTRAINT",
        "SP_HELPDB",
        "SP_COLUMNS",
        "SP_TABLES",
        "SP_WHO",
        "SP_WHO2",
        "SP_LOCK",
        "SP_SPACEUSED",
        "SP_DEPENDS",
        "SP_DATABASES",
        "SP_PKEYS",
        "SP_FKEYS",
        "SP_STATISTICS",
    ];
    let words = sql_words(sql, false);
    let calls_only_reads = |from: usize| {
        words[from..]
            .iter()
            .find(|word| !matches!(word.as_str(), "SYS" | "DBO" | "MASTER"))
            .is_some_and(|word| READ_PROCEDURES.contains(&word.as_str()))
    };
    let Some(first) = words.first() else {
        return false;
    };
    for (ix, word) in words.iter().enumerate() {
        let writes = match word.as_str() {
            "EXEC" | "EXECUTE" => !calls_only_reads(ix + 1),
            // SELECT ... INTO tablo. Değişkene (@x) ya da geçici tabloya (#t) ise yazma sayılmaz.
            "INTO" => !words
                .get(ix + 1)
                .is_some_and(|target| target.starts_with(['@', '#'])),
            other => WRITES.contains(&other),
        };
        if writes {
            return true;
        }
    }
    !STARTS.contains(&first.as_str())
        && !matches!(first.as_str(), "EXEC" | "EXECUTE")
        && !calls_only_reads(0)
}

/// İfade tabloların, sütunların ya da başka nesnelerin listesini değiştirmiş olabilir mi?
/// Evetse ağaç ve tamamlama listesi yenilenir. Emin olunamayan durumda (prosedür çağrısı)
/// `true` döner: fazladan bir yenileme, eski listeyi göstermekten iyidir.
pub fn may_change_schema(kind: &DbKind, sql: &str) -> bool {
    let words = sql_words(sql, false);
    let has = |wanted: &[&str]| words.iter().any(|word| wanted.contains(&word.as_str()));
    let starts = |wanted: &[&str]| {
        words
            .first()
            .is_some_and(|word| wanted.contains(&word.as_str()))
    };
    has(&["CREATE", "ALTER", "DROP", "RENAME", "SP_RENAME"])
        // SELECT ... INTO yeni_tablo
        || (starts(&["SELECT", "WITH"]) && has(&["INTO"]))
        || starts(&["CALL", "DO"])
        || (*kind == DbKind::MsSql && has(&["EXEC", "EXECUTE"]) && is_modifying(kind, sql))
}

/// `sql`'in `offset`'ten sonraki satırlarını getiren SQL. Sorguda zaten bir `LIMIT` varsa
/// alt sorguya sarılır; yoksa sonuna eklenir (MySQL, alt sorgudaki `ORDER BY`'ı yok
/// sayabildiği için mümkünse sarmıyoruz). `limit + 1`: devamı var mı diye bakmak için
/// `execute` bir fazlasını okur.
pub fn paged_sql(sql: &str, offset: usize, limit: usize) -> String {
    let base = sql.trim().trim_end_matches(';').trim_end();
    let has_limit = base
        .to_lowercase()
        .split(|ch: char| !ch.is_alphanumeric() && ch != '_')
        .any(|word| word == "limit");
    let take = limit + 1;
    if has_limit {
        format!("SELECT * FROM ({base}) AS relink_page LIMIT {take} OFFSET {offset}")
    } else {
        format!("{base} LIMIT {take} OFFSET {offset}")
    }
}

pub fn connect(config: &ConnectionConfig) -> Result<Box<dyn DbDriver>, DbError> {
    let password = config
        .secret_id
        .as_deref()
        .and_then(crate::secrets::load_password);
    // İstemci sertifikasının şifresi de Keychain'de.
    let mut config = config.clone();
    if config.ssl_identity.is_some() && config.identity_password.is_none() {
        config.identity_password = config
            .secret_id
            .as_deref()
            .map(crate::secrets::identity_secret_id)
            .and_then(|id| crate::secrets::load_password(&id));
    }
    connect_with_password(&config, password.as_deref())
}

/// TLS bağlayıcısı (Postgres için): `verify` sertifika ve sunucu adını doğrular; kendi CA'sı
/// ve istemci sertifikası (PKCS#12) ayarlardan eklenir. macOS'un kendi TLS altyapısı.
pub fn native_tls_connector(
    config: &ConnectionConfig,
    verify: bool,
) -> Result<native_tls::TlsConnector, DbError> {
    let mut builder = native_tls::TlsConnector::builder();
    builder
        .danger_accept_invalid_certs(!verify)
        .danger_accept_invalid_hostnames(!verify);
    if let Some(path) = config.ssl_ca.as_deref().filter(|p| !p.is_empty()) {
        let pem = std::fs::read(path)
            .map_err(|error| DbError(format!("CA sertifikası okunamadı ({path}): {error}")))?;
        let certificate = native_tls::Certificate::from_pem(&pem)
            .map_err(|error| DbError(format!("CA sertifikası PEM değil: {error}")))?;
        builder.add_root_certificate(certificate);
    }
    if let Some(path) = config.ssl_identity.as_deref().filter(|p| !p.is_empty()) {
        let der = std::fs::read(path)
            .map_err(|error| DbError(format!("İstemci sertifikası okunamadı ({path}): {error}")))?;
        let identity = native_tls::Identity::from_pkcs12(
            &der,
            config.identity_password.as_deref().unwrap_or(""),
        )
        .map_err(|error| DbError(format!("İstemci sertifikası açılamadı (şifre?): {error}")))?;
        builder.identity(identity);
    }
    builder
        .build()
        .map_err(|error| DbError(format!("TLS hazırlanamadı: {error}")))
}

/// `connect` ile aynı, ama şifreyi dışarıdan alır ("Bağlantıyı test et" henüz kaydedilmemiş
/// şifreyle çalışır).
pub fn connect_with_password(
    config: &ConnectionConfig,
    password: Option<&str>,
) -> Result<Box<dyn DbDriver>, DbError> {
    // SSH tüneli: önce tüneli aç, sonra sürücüyü tünelin yerel ucuna bağla.
    if let (Some(ssh), DbKind::Postgres | DbKind::MySql | DbKind::MsSql) =
        (&config.ssh, &config.kind)
    {
        let mut local = config.clone();
        local.ssh = None;
        if config.kind == DbKind::MsSql {
            let server = mssql::Server::parse(config);
            if let Some(instance) = &server.instance {
                return Err(DbError(format!(
                    "\"{instance}\" örneğinin portu SSH tüneli üzerinden sorulamaz (SQL Server \
                     Browser UDP kullanır). Sunucu alanına yalnızca adı, Port alanına örneğin \
                     portunu yazın."
                )));
            }
            let tunnel = tunnel::Tunnel::open(ssh, &server.host, server.port)?;
            local.dial = Some(("127.0.0.1".into(), tunnel.local_port));
            let inner = connect_with_password(&local, password)?;
            return Ok(Box::new(tunnel::TunneledDriver { inner, tunnel }));
        }
        let default_port = match config.kind {
            DbKind::MySql => 3306,
            _ => 5432,
        };
        let target_host = config.host.clone().unwrap_or_else(|| "localhost".into());
        let tunnel = tunnel::Tunnel::open(ssh, &target_host, config.port.unwrap_or(default_port))?;
        local.host = Some("127.0.0.1".into());
        local.port = Some(tunnel.local_port);
        let inner = connect_with_password(&local, password)?;
        return Ok(Box::new(tunnel::TunneledDriver { inner, tunnel }));
    }
    match config.kind {
        DbKind::Sqlite => {
            let path = config
                .path
                .as_deref()
                .ok_or_else(|| DbError("SQLite bağlantısının dosya yolu yok".to_string()))?;
            let driver = sqlite::SqliteDriver::open(path, config.read_only)?;
            Ok(Box::new(driver))
        }
        DbKind::Postgres => {
            let mut driver = postgres::PostgresDriver::connect(config, password)?;
            // Salt okunur bağlantı: sunucu da yazmayı reddetsin (arayüzü atlayan ifadeye karşı).
            if config.read_only {
                driver.execute("SET default_transaction_read_only = on", 0)?;
            }
            Ok(Box::new(driver))
        }
        DbKind::MySql => {
            let mut driver = mysql::MySqlDriver::connect(config, password)?;
            if config.read_only {
                driver.execute("SET SESSION TRANSACTION READ ONLY", 0)?;
            }
            Ok(Box::new(driver))
        }
        // Salt okunurluğu sürücünün kendisi uygular (oturum ayarı yok).
        DbKind::MsSql => Ok(Box::new(mssql::MsSqlDriver::connect(config, password)?)),
    }
}

#[cfg(test)]
mod paging_tests {
    use super::paged_sql;

    #[test]
    fn pages() {
        assert_eq!(
            paged_sql("SELECT * FROM t ORDER BY id;", 10000, 10000),
            "SELECT * FROM t ORDER BY id LIMIT 10001 OFFSET 10000"
        );
        assert_eq!(
            paged_sql("select * from t limit 50000", 10000, 10000),
            "SELECT * FROM (select * from t limit 50000) AS relink_page LIMIT 10001 OFFSET 10000"
        );
        // "limited" gibi sözcükler LIMIT sayılmaz.
        assert!(paged_sql("select limited from t", 5, 5).ends_with("from t LIMIT 6 OFFSET 5"));
    }
}

#[cfg(test)]
mod modifying_tests {
    use super::{DbKind, is_modifying, may_change_schema, quote_name, sql_literal};

    #[test]
    fn quotes_values_and_names() {
        assert_eq!(sql_literal(&DbKind::Sqlite, "42", true), "42");
        assert_eq!(sql_literal(&DbKind::Postgres, "O'Neil", false), "'O''Neil'");
        assert_eq!(sql_literal(&DbKind::MySql, "a\\'b", false), "'a\\\\''b'");
        assert_eq!(sql_literal(&DbKind::MsSql, "şube", false), "N'şube'");
        assert_eq!(quote_name(&DbKind::MsSql, "a]b"), "[a]]b]");
        assert_eq!(quote_name(&DbKind::MySql, "a`b"), "`a``b`");
    }

    #[test]
    fn detects_schema_changes() {
        for sql in [
            "create table t (a int)",
            "-- yeni\nALTER TABLE t ADD b int",
            "DROP VIEW v",
            "select * into yedek from t",
        ] {
            assert!(may_change_schema(&DbKind::Postgres, sql), "{sql}");
        }
        for sql in [
            "select * from t",
            "insert into t values ('create table x')",
            "update t set created = 1 -- drop",
            "select \"drop\" from t",
            "",
        ] {
            assert!(!may_change_schema(&DbKind::Postgres, sql), "{sql}");
        }
        assert!(may_change_schema(&DbKind::MsSql, "EXEC dbo.kur"));
        assert!(may_change_schema(&DbKind::MsSql, "sp_rename 'a', 'b'"));
        assert!(!may_change_schema(&DbKind::MsSql, "EXEC sp_help 'dbo.t'"));
    }

    #[test]
    fn detects_writes() {
        for sql in [
            "insert into t values (1)",
            "  -- not\nUPDATE t SET a = 1",
            "/* x */ delete from t",
            "DROP TABLE t",
            "with x as (select 1) delete from t",
            "create index i on t(a)",
            "TRUNCATE t",
        ] {
            assert!(is_modifying(&DbKind::Postgres, sql), "{sql}");
        }
        for sql in [
            "select * from t",
            "SELECT * FROM t FOR UPDATE",
            "with x as (select 1) select * from x",
            "explain select 1",
            "show tables",
            "-- delete\nselect 1",
            "",
        ] {
            assert!(!is_modifying(&DbKind::Postgres, sql), "{sql}");
        }
    }

    #[test]
    fn detects_tsql_writes() {
        for sql in [
            "select 1 delete from t",
            "SELECT * INTO yedek FROM t",
            "DECLARE @x int = 1; UPDATE t SET a = @x",
            "EXEC dbo.kapat 1",
            "sp_rename 'a', 'b'",
            "if 1 = 1 begin truncate table t end",
            "with x as (select 1 a) insert into t select a from x",
        ] {
            assert!(is_modifying(&DbKind::MsSql, sql), "{sql}");
        }
        for sql in [
            "select [update], 'delete' from t -- drop",
            "select /* insert */ \"create\" from t",
            "DECLARE @update int; SELECT @update",
            "EXEC sp_help 'dbo.t'",
            "exec sys.sp_helptext 'v'",
            "sp_who2",
            "select * into #t from x",
            "SET NOCOUNT ON; SELECT 1",
            "",
        ] {
            assert!(!is_modifying(&DbKind::MsSql, sql), "{sql}");
        }
    }
}
