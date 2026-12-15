//! SQL otomatik tamamlama: imlecin önündeki yarım sözcüğe ve bağlama bakıp öneri üretir.
//!
//! Gerçek bir SQL ayrıştırıcısı değil; günlük kullanımda yeten basit kurallar:
//! - `x.` yazıldıysa: `x` bir tablo ya da takma adsa (`FROM users u` → `u.`) o tablonun
//!   sütunları, bir şemaysa o şemanın tabloları.
//! - `FROM` / `JOIN` / `UPDATE` / `INTO` sonrasında önce tablolar.
//! - Diğer yerlerde önce ifadede geçen tabloların sütunları, sonra tablolar, anahtar
//!   sözcükler ve şemalar.
//!
//! Editöre bağlı değil: metin ve imleç konumu alır, değiştirilecek aralığı ve önerileri
//! döndürür. Böylece kolayca test edilebiliyor.

use std::collections::HashMap;
use std::ops::Range;

use crate::code_editor::{KEYWORDS, statement_at};

/// Bir bağlantının tabloları ve sütunları (sürücünün `catalog()` sonucundan).
#[derive(Default)]
pub struct Catalog {
    tables: Vec<CatalogTable>,
    /// Tırnak karakteri: Postgres/SQLite `"`, MySQL `` ` ``.
    quote: char,
    /// Postgres: tırnaksız adlar küçük harfe çevrilir; büyük harf içeren ad tırnak ister.
    folds_to_lower: bool,
}

struct CatalogTable {
    schema: String,
    name: String,
    columns: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Column,
    Table,
    Keyword,
    Schema,
    Function,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Column => "sütun",
            Kind::Table => "tablo",
            Kind::Keyword => "sözcük",
            Kind::Schema => "şema",
            Kind::Function => "fonks.",
        }
    }
}

/// Sık kullanılan SQL fonksiyonları (üç veritabanında da ya da çoğunda olanlar).
const FUNCTIONS: &[&str] = &[
    "abs",
    "avg",
    "cast",
    "ceil",
    "coalesce",
    "concat",
    "count",
    "current_date",
    "current_timestamp",
    "date",
    "date_trunc",
    "extract",
    "floor",
    "greatest",
    "ifnull",
    "json_extract",
    "least",
    "length",
    "lower",
    "max",
    "min",
    "now",
    "nullif",
    "replace",
    "round",
    "string_agg",
    "group_concat",
    "substr",
    "substring",
    "sum",
    "to_char",
    "trim",
    "upper",
];

#[derive(Clone, Debug)]
pub struct Suggestion {
    /// Listede görünen ad.
    pub label: String,
    /// Kabul edilince yazılacak metin (gerekirse tırnaklı).
    pub insert: String,
    pub kind: Kind,
    /// Sağda soluk bilgi: sütunun tablosu, tablonun şeması.
    pub detail: String,
}

/// Bir öneri listesi ve kabul edilince değiştirilecek metin aralığı (yarım sözcük).
pub struct Completions {
    pub range: Range<usize>,
    pub items: Vec<Suggestion>,
}

const MAX_ITEMS: usize = 60;

impl Catalog {
    /// `rows`: (şema, tablo, sütun), tablo tablo sıralı.
    pub fn new(rows: Vec<(String, String, String)>, quote: char, folds_to_lower: bool) -> Self {
        let mut tables: Vec<CatalogTable> = Vec::new();
        for (schema, table, column) in rows {
            match tables.last_mut() {
                Some(last) if last.schema == schema && last.name == table => {
                    last.columns.push(column)
                }
                _ => tables.push(CatalogTable {
                    schema,
                    name: table,
                    columns: vec![column],
                }),
            }
        }
        Self {
            tables,
            quote,
            folds_to_lower,
        }
    }

    /// Adı SQL'e yazılabilir hale getirir: düz bir adsa olduğu gibi, değilse tırnaklı.
    fn quote_if_needed(&self, name: &str) -> String {
        let plain = name
            .chars()
            .next()
            .is_some_and(|ch| ch.is_ascii_alphabetic() || ch == '_')
            && name
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
            && !(self.folds_to_lower && name.chars().any(|ch| ch.is_ascii_uppercase()));
        if plain {
            name.to_string()
        } else {
            let q = self.quote;
            format!("{q}{}{q}", name.replace(q, &format!("{q}{q}")))
        }
    }

    fn find_table(&self, schema: Option<&str>, name: &str) -> Option<&CatalogTable> {
        self.tables.iter().find(|table| {
            table.name.eq_ignore_ascii_case(name)
                && schema.is_none_or(|schema| table.schema.eq_ignore_ascii_case(schema))
        })
    }

    fn schemas(&self) -> Vec<&str> {
        let mut schemas: Vec<&str> = Vec::new();
        for table in &self.tables {
            if !schemas.contains(&table.schema.as_str()) {
                schemas.push(&table.schema);
            }
        }
        schemas
    }

    /// `text` içinde `cursor` konumunda önerileri hesaplar. `forced`: kullanıcı ⌃Space ile
    /// istedi; boş önekle de liste açılır.
    pub fn complete(&self, text: &str, cursor: usize, forced: bool) -> Option<Completions> {
        let cursor = cursor.min(text.len());
        if in_string_or_comment(text, cursor) {
            return None;
        }
        let start = word_start(text, cursor);
        let prefix = &text[start..cursor];
        let qualifier = qualifier_before(text, start);
        if prefix.is_empty() && qualifier.is_none() && !forced {
            return None;
        }

        let statement = statement_at(text, cursor, false);
        // Tablo adından hemen sonra yazılan takma ad (`FROM orders o`): öneri gösterme, yoksa
        // Enter'a basınca takma adın yerine bir öneri yazılırdı.
        if !forced && qualifier.is_none() && in_alias_position(&text[statement.start..start]) {
            return None;
        }
        let refs = table_refs(&text[statement.clone()]);
        // Aynı tablo ifadede birden çok kez geçebilir (farklı takma adlarla); sütun listesi
        // için her tabloyu bir kez say. Takma ad aramasında ise hepsi gerekir.
        let mut seen_tables = Vec::new();
        let mut unique_refs: Vec<&TableRef> = refs.iter().collect();
        unique_refs.retain(|r| {
            let key = (r.schema.clone(), r.name.to_lowercase());
            let fresh = !seen_tables.contains(&key);
            if fresh {
                seen_tables.push(key);
            }
            fresh
        });

        // Alt sorgular ve CTE'ler: `(SELECT a, b AS c ...) s` → s(a, c).
        let derived = derived_tables(&text[statement.clone()]);

        // `SELECT *` sonrası ⌃Space: yıldızı ifadedeki tabloların sütunlarına aç.
        if forced && prefix.is_empty() && text[..start].trim_end().ends_with('*') {
            let star = text[..start].trim_end().len() - 1;
            let mut names: Vec<String> = Vec::new();
            let several = unique_refs.len() > 1;
            for r in &unique_refs {
                if let Some(table) = self.find_table(r.schema.as_deref(), &r.name) {
                    let prefix = r.alias.clone().unwrap_or_else(|| table.name.clone());
                    for column in &table.columns {
                        let column = self.quote_if_needed(column);
                        names.push(if several {
                            format!("{prefix}.{column}")
                        } else {
                            column
                        });
                    }
                }
            }
            if !names.is_empty() {
                return Some(Completions {
                    range: star..cursor,
                    items: vec![Suggestion {
                        label: format!("* → {} sütun", names.len()),
                        insert: names.join(", "),
                        kind: Kind::Column,
                        detail: "yıldızı aç".into(),
                    }],
                });
            }
        }

        let mut items = Vec::new();
        if let Some(qualifier) = qualifier {
            if let Some((alias, columns)) = derived
                .iter()
                .find(|(alias, _)| alias.eq_ignore_ascii_case(&qualifier))
            {
                let items: Vec<Suggestion> =
                    columns.iter().map(|c| self.column(c, alias)).collect();
                let items = rank(items, prefix);
                return (!items.is_empty()).then_some(Completions {
                    range: start..cursor,
                    items,
                });
            }
            // `x.` : önce takma ad / tablo, yoksa şema.
            let table = refs
                .iter()
                .find(|r| {
                    r.alias
                        .as_deref()
                        .is_some_and(|alias| alias.eq_ignore_ascii_case(&qualifier))
                })
                .and_then(|r| self.find_table(r.schema.as_deref(), &r.name))
                .or_else(|| self.find_table(None, &qualifier));
            if let Some(table) = table {
                for column in &table.columns {
                    items.push(self.column(column, &table.name));
                }
            } else {
                for table in self
                    .tables
                    .iter()
                    .filter(|t| t.schema.eq_ignore_ascii_case(&qualifier))
                {
                    items.push(self.table(table));
                }
            }
        } else {
            let after = previous_keyword(&text[statement.start..start]);
            let wants_table = matches!(
                after.as_deref(),
                Some("FROM" | "JOIN" | "UPDATE" | "INTO" | "TABLE")
            );

            // İfadede geçen tabloların sütunları (aynı ad birden çok tabloda varsa tek satır).
            let mut columns: Vec<Suggestion> = Vec::new();
            let mut seen: HashMap<String, usize> = HashMap::new();
            for r in &unique_refs {
                if let Some(table) = self.find_table(r.schema.as_deref(), &r.name) {
                    for column in &table.columns {
                        match seen.get(&column.to_lowercase()) {
                            Some(&ix) => {
                                let detail = &mut columns[ix].detail;
                                detail.push_str(", ");
                                detail.push_str(&table.name);
                            }
                            None => {
                                seen.insert(column.to_lowercase(), columns.len());
                                columns.push(self.column(column, &table.name));
                            }
                        }
                    }
                }
            }
            for (alias, derived_columns) in &derived {
                for column in derived_columns {
                    if !seen.contains_key(&column.to_lowercase()) {
                        seen.insert(column.to_lowercase(), columns.len());
                        columns.push(self.column(column, alias));
                    }
                }
            }
            let lower = !prefix.is_empty() && prefix.chars().all(|c| !c.is_uppercase());
            let functions = FUNCTIONS.iter().map(|name| Suggestion {
                label: format!("{name}()"),
                insert: format!(
                    "{}(",
                    if lower {
                        name.to_string()
                    } else {
                        name.to_uppercase()
                    }
                ),
                kind: Kind::Function,
                detail: String::new(),
            });
            let tables = self.tables.iter().map(|t| self.table(t));
            let keywords = KEYWORDS.iter().map(|keyword| Suggestion {
                label: keyword.to_string(),
                // Kullanıcı küçük harfle yazıyorsa küçük harf ekle.
                insert: if !prefix.is_empty() && prefix.chars().all(|c| !c.is_uppercase()) {
                    keyword.to_lowercase()
                } else {
                    keyword.to_string()
                },
                kind: Kind::Keyword,
                detail: String::new(),
            });
            let schemas = self.schemas().into_iter().map(|schema| Suggestion {
                label: schema.to_string(),
                insert: self.quote_if_needed(schema),
                kind: Kind::Schema,
                detail: String::new(),
            });

            if wants_table {
                for (alias, _) in &derived {
                    items.push(Suggestion {
                        label: alias.clone(),
                        insert: alias.clone(),
                        kind: Kind::Table,
                        detail: "CTE".into(),
                    });
                }
                items.extend(tables);
                items.extend(schemas);
                items.extend(keywords);
            } else {
                items.extend(columns);
                items.extend(functions);
                items.extend(keywords);
                items.extend(tables);
                items.extend(schemas);
            }
        }

        let items = rank(items, prefix);
        (!items.is_empty()).then_some(Completions {
            range: start..cursor,
            items,
        })
    }

    fn column(&self, name: &str, table: &str) -> Suggestion {
        Suggestion {
            label: name.to_string(),
            insert: self.quote_if_needed(name),
            kind: Kind::Column,
            detail: table.to_string(),
        }
    }

    fn table(&self, table: &CatalogTable) -> Suggestion {
        Suggestion {
            label: table.name.clone(),
            insert: self.quote_if_needed(&table.name),
            kind: Kind::Table,
            detail: table.schema.clone(),
        }
    }
}

/// `(` ile eşleşen `)`'nin yeri (metin sabitlerini atlayarak).
fn matching_paren(text: &str, open: usize) -> Option<usize> {
    let mut depth = 0;
    let mut quote: Option<char> = None;
    for (ix, ch) in text[open..].char_indices() {
        match quote {
            Some(q) if ch == q => quote = None,
            Some(_) => {}
            None => match ch {
                '\'' | '"' | '`' => quote = Some(ch),
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(open + ix);
                    }
                }
                _ => {}
            },
        }
    }
    None
}

/// Bir SELECT'in sütun listesindeki adlar: `a, t.b, x + 1 AS c` → a, b, c.
fn select_list_names(body: &str) -> Vec<String> {
    let upper = body.to_uppercase();
    let Some(select) = upper.find("SELECT") else {
        return Vec::new();
    };
    // Üst seviyedeki FROM'a kadar (iç parantezleri atla).
    let list_start = select + 6;
    let mut depth = 0;
    let mut end = body.len();
    let bytes = upper.as_bytes();
    let mut ix = list_start;
    while ix < bytes.len() {
        match bytes[ix] {
            b'(' => depth += 1,
            b')' => depth -= 1,
            b'F' if depth == 0
                && upper[ix..].starts_with("FROM")
                && (ix == 0 || !bytes[ix - 1].is_ascii_alphanumeric()) =>
            {
                end = ix;
                break;
            }
            _ => {}
        }
        ix += 1;
    }
    // Üst seviyedeki virgüllerle böl.
    let list = &body[list_start..end];
    let mut items = Vec::new();
    let (mut depth, mut from) = (0, 0);
    for (ix, ch) in list.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => depth -= 1,
            ',' if depth == 0 => {
                items.push(&list[from..ix]);
                from = ix + 1;
            }
            _ => {}
        }
    }
    items.push(&list[from..]);
    items
        .into_iter()
        .filter_map(|item| {
            let item = item.trim();
            if item.is_empty() || item.ends_with('*') {
                return None;
            }
            // Son sözcük takma addır (AS olsun olmasın) ya da `t.sütun`'un sütunu.
            let last = item
                .rsplit(|ch: char| ch.is_whitespace() || ch == '.')
                .next()
                .unwrap_or(item)
                .trim_matches(|ch| ch == '"' || ch == '`');
            (!last.is_empty() && last.chars().all(is_ident_char)).then(|| last.to_string())
        })
        .collect()
}

/// İfadedeki alt sorgular (`(SELECT ...) [AS] ad`) ve CTE'ler (`WITH ad AS (SELECT ...)`):
/// (ad, sütunları).
fn derived_tables(statement: &str) -> Vec<(String, Vec<String>)> {
    let upper = statement.to_uppercase();
    let mut found = Vec::new();
    let mut ix = 0;
    while let Some(at) = statement[ix..].find('(') {
        let open = ix + at;
        ix = open + 1;
        let inner_start = open + 1;
        if !upper[inner_start..].trim_start().starts_with("SELECT") {
            continue;
        }
        let Some(close) = matching_paren(statement, open) else {
            break;
        };
        let body = &statement[inner_start..close];
        let columns = select_list_names(body);
        // CTE: önünde "ad AS".
        let head: Vec<&str> = statement[..open].split_whitespace().rev().take(2).collect();
        let cte_name = match head.as_slice() {
            [as_kw, name] if as_kw.eq_ignore_ascii_case("AS") => Some(
                name.trim_start_matches(',')
                    .trim_matches(|c| c == '"' || c == '`')
                    .to_string(),
            ),
            _ => None,
        };
        let name = cte_name.or_else(|| {
            // Alt sorgu: arkasında "[AS] ad".
            let mut words = statement[close + 1..].split_whitespace();
            let first = words.next()?;
            let alias = if first.eq_ignore_ascii_case("AS") {
                words.next()?
            } else {
                first
            };
            let alias = alias.trim_end_matches([',', ';', ')']);
            (alias.chars().all(is_ident_char) && !is_keyword(alias)).then(|| alias.to_string())
        });
        if let Some(name) = name.filter(|name| !name.is_empty()) {
            found.push((name, columns));
        }
    }
    found
}

/// Öneki büyük/küçük harf ayırmadan süzer: önce önekle başlayanlar, sonra içerenler; her
/// grup kendi içinde gelen sırayı (bağlama göre) korur. Önekin kendisiyle birebir aynı
/// tek öneri anlamsızdır, gösterilmez.
fn rank(items: Vec<Suggestion>, prefix: &str) -> Vec<Suggestion> {
    let needle = prefix.to_lowercase();
    let mut starts = Vec::new();
    let mut contains = Vec::new();
    for item in items {
        let label = item.label.to_lowercase();
        if label.starts_with(&needle) {
            starts.push(item);
        } else if label.contains(&needle) {
            contains.push(item);
        }
    }
    starts.extend(contains);
    starts.truncate(MAX_ITEMS);
    if starts.len() == 1 && starts[0].label.eq_ignore_ascii_case(prefix) {
        starts.clear();
    }
    starts
}

fn is_ident_char(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_' || ch == '$'
}

/// İmlecin önündeki yarım sözcüğün başı.
fn word_start(text: &str, cursor: usize) -> usize {
    text[..cursor]
        .char_indices()
        .rev()
        .take_while(|(_, ch)| is_ident_char(*ch))
        .last()
        .map(|(ix, _)| ix)
        .unwrap_or(cursor)
}

/// `start`'tan hemen önce `ad.` varsa `ad` (tırnaklı da olabilir).
fn qualifier_before(text: &str, start: usize) -> Option<String> {
    let before = text[..start].strip_suffix('.')?;
    if let Some(quote) = before.chars().last().filter(|ch| *ch == '"' || *ch == '`') {
        let inner = &before[..before.len() - 1];
        let open = inner.rfind(quote)?;
        return Some(inner[open + 1..].to_string());
    }
    let word = &before[word_start(before, before.len())..];
    (!word.is_empty()).then(|| word.to_string())
}

/// İmleç bir metin sabitinin ('...') ya da `--` yorumunun içinde mi? (Satır bazında, kaba.)
fn in_string_or_comment(text: &str, cursor: usize) -> bool {
    let line_start = text[..cursor].rfind('\n').map(|ix| ix + 1).unwrap_or(0);
    let line = &text[line_start..cursor];
    let mut in_string = false;
    let mut chars = line.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\'' => in_string = !in_string,
            '-' if !in_string && chars.peek() == Some(&'-') => return true,
            _ => {}
        }
    }
    in_string
}

/// `text`'teki son anahtar sözcük (büyük harfle), aradaki tek bir ad ya da virgüllü liste
/// atlanarak değil; yalnızca hemen önceki sözcüğe bakılır.
fn previous_keyword(text: &str) -> Option<String> {
    let word: String = text
        .trim_end()
        .chars()
        .rev()
        .take_while(|ch| is_ident_char(*ch))
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    let upper = word.to_uppercase();
    KEYWORDS.binary_search(&upper.as_str()).ok().map(|_| upper)
}

/// `before` (ifadenin imleçteki sözcüğe kadarki kısmı) bir tablo adıyla mı bitiyor?
/// `FROM a`, `JOIN s.a`, `FROM a x, b` gibi: sıradaki sözcük takma addır.
fn in_alias_position(before: &str) -> bool {
    let tokens = tokens(before);
    let n = tokens.len();
    let last_is_name = |ix: usize| {
        tokens
            .get(ix)
            .is_some_and(|t| t.chars().any(is_ident_char) && !is_keyword(t))
    };
    if n == 0 || !last_is_name(n - 1) {
        return false;
    }
    // `şema.tablo` ise şemanın önüne bak.
    let before_name = if n >= 3 && tokens[n - 2] == "." && last_is_name(n - 3) {
        n.checked_sub(4)
    } else {
        n.checked_sub(2)
    };
    let Some(ix) = before_name else {
        return false;
    };
    let word = tokens[ix].to_uppercase();
    matches!(word.as_str(), "FROM" | "JOIN" | "UPDATE" | "INTO")
        || (tokens[ix] == "," && table_list_comma(&tokens[..ix]))
}

/// Virgül bir `FROM a x, b` listesinin içinde mi (SELECT listesinde değil)?
fn table_list_comma(tokens: &[String]) -> bool {
    for token in tokens.iter().rev() {
        match token.to_uppercase().as_str() {
            "FROM" => return true,
            "SELECT" | "WHERE" | "ON" | "SET" | "BY" | "(" => return false,
            _ => {}
        }
    }
    false
}

/// İfadede adı geçen bir tablo: `FROM sales.orders o` → şema, ad, takma ad.
#[derive(Debug, PartialEq)]
struct TableRef {
    schema: Option<String>,
    name: String,
    alias: Option<String>,
}

/// Basit bir sözcük ayırıcı: adlar (tırnaklılar dahil, tırnaksız hali), noktalar,
/// virgüller ve diğer tek karakterler. Metin sabitleri atlanır.
fn tokens(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if is_ident_char(ch) {
            let mut word = ch.to_string();
            while let Some(&next) = chars.peek().filter(|c| is_ident_char(**c)) {
                word.push(next);
                chars.next();
            }
            out.push(word);
        } else if ch == '"' || ch == '`' {
            let mut word = String::new();
            for next in chars.by_ref() {
                if next == ch {
                    break;
                }
                word.push(next);
            }
            // Tırnaklı adı tırnaksız ama "anahtar sözcük değil" diye işaretlemeye gerek
            // yok: tablo adı olarak kullanılır.
            out.push(word);
        } else if ch == '\'' {
            for next in chars.by_ref() {
                if next == '\'' {
                    break;
                }
            }
        } else if !ch.is_whitespace() {
            out.push(ch.to_string());
        }
    }
    out
}

fn is_keyword(word: &str) -> bool {
    KEYWORDS
        .binary_search(&word.to_uppercase().as_str())
        .is_ok()
}

/// İfadedeki tablo başvuruları: `FROM a`, `JOIN b AS x`, `FROM a x, b y`, `UPDATE t`,
/// `INSERT INTO t`.
fn table_refs(statement: &str) -> Vec<TableRef> {
    let tokens = tokens(statement);
    let mut refs = Vec::new();
    let mut ix = 0;
    while ix < tokens.len() {
        let upper = tokens[ix].to_uppercase();
        if !matches!(upper.as_str(), "FROM" | "JOIN" | "UPDATE" | "INTO") {
            ix += 1;
            continue;
        }
        ix += 1;
        // Virgülle ayrılmış liste: FROM a x, b y
        loop {
            let Some(first) = tokens
                .get(ix)
                .filter(|t| !is_keyword(t) && t.as_str() != "(")
            else {
                break;
            };
            let (schema, name) = if tokens.get(ix + 1).map(String::as_str) == Some(".") {
                match tokens.get(ix + 2) {
                    Some(name) => {
                        ix += 3;
                        (Some(first.clone()), name.clone())
                    }
                    None => break,
                }
            } else {
                ix += 1;
                (None, first.clone())
            };
            let mut alias = None;
            if tokens.get(ix).is_some_and(|t| t.eq_ignore_ascii_case("AS")) {
                ix += 1;
            }
            if let Some(word) = tokens
                .get(ix)
                .filter(|t| !is_keyword(t) && t.chars().all(is_ident_char))
            {
                alias = Some(word.clone());
                ix += 1;
            }
            refs.push(TableRef {
                schema,
                name,
                alias,
            });
            if tokens.get(ix).map(String::as_str) == Some(",") {
                ix += 1;
            } else {
                break;
            }
        }
    }
    refs
}

#[cfg(test)]
mod tests {
    use super::*;

    fn catalog() -> Catalog {
        let mut rows = Vec::new();
        for (schema, table, columns) in [
            ("public", "customers", vec!["id", "name", "email"]),
            (
                "public",
                "orders",
                vec!["id", "customer_id", "total", "created_at"],
            ),
            ("sales", "invoices", vec!["id", "Amount"]),
        ] {
            for column in columns {
                rows.push((schema.into(), table.into(), column.into()));
            }
        }
        Catalog::new(rows, '"', true)
    }

    fn labels(text: &str) -> Vec<String> {
        let cursor = text.find('|').unwrap();
        let text = text.replace('|', "");
        catalog()
            .complete(&text, cursor, false)
            .map(|c| {
                c.items
                    .iter()
                    .map(|i| format!("{}:{}", i.kind.label(), i.label))
                    .collect()
            })
            .unwrap_or_default()
    }

    #[test]
    fn tables_after_from() {
        let items = labels("SELECT * FROM cu|");
        assert_eq!(items.first().map(String::as_str), Some("tablo:customers"));
    }

    #[test]
    fn columns_of_alias() {
        let items = labels("SELECT o.| FROM orders o");
        assert_eq!(
            items,
            vec![
                "sütun:id",
                "sütun:customer_id",
                "sütun:total",
                "sütun:created_at"
            ]
        );
        let items =
            labels("SELECT c.na| FROM customers AS c JOIN orders o ON o.customer_id = c.id");
        assert_eq!(items, vec!["sütun:name"]);
    }

    #[test]
    fn columns_of_referenced_tables_first() {
        let items = labels("SELECT tot| FROM orders");
        assert_eq!(items.first().map(String::as_str), Some("sütun:total"));
        // Anahtar sözcük de gelir: "cr" → created_at (sütun) ve CREATE.
        let items = labels("SELECT cr| FROM orders");
        assert_eq!(items[0], "sütun:created_at");
        assert!(items.contains(&"sözcük:CREATE".to_string()));
    }

    #[test]
    fn schema_qualifier_lists_tables() {
        assert_eq!(labels("SELECT * FROM sales.|"), vec!["tablo:invoices"]);
    }

    #[test]
    fn keyword_case_follows_user() {
        let cursor = "sel".len();
        let c = catalog().complete("sel", cursor, false).unwrap();
        assert_eq!(c.items[0].insert, "select");
        let c = catalog().complete("SEL", cursor, false).unwrap();
        assert_eq!(c.items[0].insert, "SELECT");
        assert_eq!(c.range, 0..3);
    }

    #[test]
    fn quotes_when_needed() {
        let c = catalog()
            .complete(
                "SELECT i.am FROM sales.invoices i",
                "SELECT i.am".len(),
                false,
            )
            .unwrap();
        assert_eq!(c.items[0].insert, "\"Amount\"");
    }

    #[test]
    fn nothing_in_strings_comments_or_empty() {
        assert!(labels("SELECT 'cu|").is_empty());
        assert!(labels("-- cu|").is_empty());
        assert!(labels("SELECT |").is_empty());
    }

    #[test]
    fn no_popup_for_aliases() {
        assert!(labels("SELECT * FROM orders o|").is_empty());
        assert!(labels("SELECT * FROM public.orders o|").is_empty());
        assert!(labels("SELECT * FROM orders o, customers c|").is_empty());
        assert!(labels("SELECT * FROM orders o JOIN customers c|").is_empty());
        // Ama tablo listesi dışında açılır.
        assert!(!labels("SELECT * FROM orders o wh|").is_empty());
        assert!(!labels("SELECT id, na| FROM customers").is_empty());
        // Aynı tablo iki kez geçse de detayda bir kez yazar.
        let c = catalog()
            .complete(
                "SELECT tot FROM orders; SELECT tot FROM orders o JOIN orders x",
                34,
                false,
            )
            .unwrap();
        assert_eq!(c.items[0].detail, "orders");
        // Aynı tablo iki takma adla: ikisi de çalışır.
        assert_eq!(
            labels("SELECT x.tot| FROM orders o JOIN orders x ON 1=1"),
            vec!["sütun:total"]
        );
    }

    #[test]
    fn functions_subqueries_and_star() {
        // Fonksiyonlar.
        assert!(labels("SELECT coal| FROM orders").contains(&"fonks.:coalesce()".to_string()));
        // Alt sorgu takma adı.
        assert_eq!(
            labels("SELECT s.| FROM (SELECT id, total * 2 AS double_total FROM orders) s"),
            vec!["sütun:id", "sütun:double_total"]
        );
        // CTE.
        assert_eq!(
            labels("WITH big AS (SELECT o.id, o.total FROM orders o) SELECT big.t| FROM big"),
            vec!["sütun:total"]
        );
        assert!(
            labels("WITH big AS (SELECT id FROM orders) SELECT * FROM b|")
                .contains(&"tablo:big".to_string())
        );
        // Yıldız açma.
        let text = "SELECT * FROM orders o JOIN customers c ON c.id = o.customer_id";
        let c = catalog().complete(text, "SELECT *".len(), true).unwrap();
        assert_eq!(c.range, 7..8);
        assert!(
            c.items[0]
                .insert
                .starts_with("o.id, o.customer_id, o.total, o.created_at, c.id")
        );
    }

    #[test]
    fn finds_refs() {
        assert_eq!(
            table_refs(
                "select * from public.orders o, customers c join \"sales\".\"invoices\" as i on 1=1"
            ),
            vec![
                TableRef {
                    schema: Some("public".into()),
                    name: "orders".into(),
                    alias: Some("o".into())
                },
                TableRef {
                    schema: None,
                    name: "customers".into(),
                    alias: Some("c".into())
                },
                TableRef {
                    schema: Some("sales".into()),
                    name: "invoices".into(),
                    alias: Some("i".into())
                },
            ]
        );
    }
}
