//! Grid'deki satırları metne dökmek: panoya kopyalamak ya da dosyaya yazmak için.
//!
//! Biçimler: TSV (Excel/Numbers'a yapıştırmak için), CSV, JSON, Markdown tablosu ve SQL
//! `INSERT` ifadeleri. Grid'e bağlı değil; sütun adları ve hücreleri alır.

use std::fmt::Write;

/// Dışa aktarılacak bir hücre. Sayılar ayrı tutulur: JSON'da ve SQL'de tırnaksız yazılır.
#[derive(Clone, Debug, PartialEq)]
pub enum Cell {
    Null,
    Number(String),
    Text(String),
    Bytes(Vec<u8>),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Format {
    /// Sekmeyle ayrılmış, başlıksız: tablolama programlarına yapıştırmak için.
    Tsv,
    Csv,
    Json,
    Markdown,
    /// `INSERT INTO tablo (...) VALUES (...);` satırları.
    Insert,
}

impl Format {
    pub fn label(self) -> &'static str {
        match self {
            Format::Tsv => "TSV",
            Format::Csv => "CSV",
            Format::Json => "JSON",
            Format::Markdown => "Markdown",
            Format::Insert => "SQL INSERT",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Format::Tsv => "tsv",
            Format::Csv => "csv",
            Format::Json => "json",
            Format::Markdown => "md",
            Format::Insert => "sql",
        }
    }
}

/// `table`: INSERT için tablo adı (gerekirse zaten tırnaklı); `quote`: sütun adlarının
/// tırnak karakteri. `headers`: TSV'de başlık satırı yazılsın mı (diğerlerinde hep var).
pub fn render(
    format: Format,
    columns: &[String],
    rows: &[Vec<Cell>],
    table: &str,
    quote: char,
    headers: bool,
) -> String {
    match format {
        Format::Tsv => tsv(columns, rows, headers),
        Format::Csv => csv(columns, rows),
        Format::Json => json(columns, rows),
        Format::Markdown => markdown(columns, rows),
        Format::Insert => insert(columns, rows, table, quote),
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Hücrenin düz metni; NULL boş metindir.
fn plain(cell: &Cell) -> String {
    match cell {
        Cell::Null => String::new(),
        Cell::Number(text) | Cell::Text(text) => text.clone(),
        Cell::Bytes(bytes) => format!("0x{}", hex(bytes)),
    }
}

fn tsv(columns: &[String], rows: &[Vec<Cell>], headers: bool) -> String {
    // Tek hücre: olduğu gibi (tırnaksız, satır sonu eklemeden).
    if !headers && rows.len() == 1 && rows[0].len() == 1 {
        return plain(&rows[0][0]);
    }
    let field = |text: String| {
        if text.contains(['\t', '\n', '\r', '"']) {
            format!("\"{}\"", text.replace('"', "\"\""))
        } else {
            text
        }
    };
    let mut out = String::new();
    if headers {
        out.push_str(
            &columns
                .iter()
                .cloned()
                .map(field)
                .collect::<Vec<_>>()
                .join("\t"),
        );
        out.push('\n');
    }
    for row in rows {
        out.push_str(
            &row.iter()
                .map(|cell| field(plain(cell)))
                .collect::<Vec<_>>()
                .join("\t"),
        );
        out.push('\n');
    }
    out
}

fn csv(columns: &[String], rows: &[Vec<Cell>]) -> String {
    let field = |text: String| {
        if text.contains([',', '\n', '\r', '"']) || text.starts_with(' ') || text.ends_with(' ') {
            format!("\"{}\"", text.replace('"', "\"\""))
        } else {
            text
        }
    };
    let mut out = columns
        .iter()
        .cloned()
        .map(field)
        .collect::<Vec<_>>()
        .join(",");
    out.push('\n');
    for row in rows {
        out.push_str(
            &row.iter()
                .map(|cell| field(plain(cell)))
                .collect::<Vec<_>>()
                .join(","),
        );
        out.push('\n');
    }
    out
}

fn json_string(text: &str) -> String {
    serde_json::Value::String(text.to_string()).to_string()
}

fn json(columns: &[String], rows: &[Vec<Cell>]) -> String {
    let mut out = String::from("[\n");
    for (ix, row) in rows.iter().enumerate() {
        out.push_str("  {");
        for (column, (name, cell)) in columns.iter().zip(row).enumerate() {
            if column > 0 {
                out.push_str(", ");
            }
            let value = match cell {
                Cell::Null => "null".to_string(),
                // Geçerli bir JSON sayısı değilse (örn. "NaN", "1e") metin olarak yaz.
                Cell::Number(text) if serde_json::from_str::<serde_json::Number>(text).is_ok() => {
                    text.clone()
                }
                Cell::Number(text) | Cell::Text(text) => json_string(text),
                Cell::Bytes(bytes) => json_string(&format!("0x{}", hex(bytes))),
            };
            let _ = write!(out, "{}: {value}", json_string(name));
        }
        out.push('}');
        if ix + 1 < rows.len() {
            out.push(',');
        }
        out.push('\n');
    }
    out.push(']');
    out.push('\n');
    out
}

fn markdown(columns: &[String], rows: &[Vec<Cell>]) -> String {
    let field = |text: String| text.replace('|', "\\|").replace(['\r', '\n'], " ");
    let mut out = format!(
        "| {} |\n|{}|\n",
        columns
            .iter()
            .cloned()
            .map(field)
            .collect::<Vec<_>>()
            .join(" | "),
        columns.iter().map(|_| "---").collect::<Vec<_>>().join("|")
    );
    for row in rows {
        let cells: Vec<String> = row
            .iter()
            .map(|cell| match cell {
                Cell::Null => "NULL".to_string(),
                other => field(plain(other)),
            })
            .collect();
        let _ = writeln!(out, "| {} |", cells.join(" | "));
    }
    out
}

fn insert(columns: &[String], rows: &[Vec<Cell>], table: &str, quote: char) -> String {
    // `[`: SQL Server lehçesi. Adlar `[ad]`, metinler `N'...'` (yoksa kod sayfasında
    // olmayan harfler `?` olur), ikili veri `0x...`.
    let tsql = quote == '[';
    let quote_name = |name: &str| {
        if tsql {
            return format!("[{}]", name.replace(']', "]]"));
        }
        format!(
            "{quote}{}{quote}",
            name.replace(quote, &format!("{quote}{quote}"))
        )
    };
    let names = columns
        .iter()
        .map(|name| quote_name(name))
        .collect::<Vec<_>>()
        .join(", ");
    let mut out = String::new();
    for row in rows {
        let values = row
            .iter()
            .map(|cell| match cell {
                Cell::Null => "NULL".to_string(),
                Cell::Number(text) => text.clone(),
                Cell::Text(text) => {
                    let prefix = if tsql { "N" } else { "" };
                    format!("{prefix}'{}'", text.replace('\'', "''"))
                }
                // X'..' SQLite ve MySQL'de çalışır; Postgres'te bytea için '\x..' gerekir.
                Cell::Bytes(bytes) if tsql => format!("0x{}", hex(bytes)),
                Cell::Bytes(bytes) => format!("X'{}'", hex(bytes)),
            })
            .collect::<Vec<_>>()
            .join(", ");
        let _ = writeln!(out, "INSERT INTO {table} ({names}) VALUES ({values});");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> (Vec<String>, Vec<Vec<Cell>>) {
        (
            vec!["id".into(), "name".into(), "note".into()],
            vec![
                vec![
                    Cell::Number("1".into()),
                    Cell::Text("Ali, \"Veli\"".into()),
                    Cell::Null,
                ],
                vec![
                    Cell::Number("2.5".into()),
                    Cell::Text("çok\nsatır".into()),
                    Cell::Text("a|b".into()),
                ],
            ],
        )
    }

    #[test]
    fn formats() {
        let (columns, rows) = sample();
        assert_eq!(
            render(Format::Csv, &columns, &rows, "t", '"', true),
            "id,name,note\n1,\"Ali, \"\"Veli\"\"\",\n2.5,\"çok\nsatır\",a|b\n"
        );
        assert_eq!(
            render(Format::Tsv, &columns, &rows, "t", '"', false),
            "1\t\"Ali, \"\"Veli\"\"\"\t\n2.5\t\"çok\nsatır\"\ta|b\n"
        );
        let json = render(Format::Json, &columns, &rows, "t", '"', true);
        let parsed: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed[0]["id"], 1);
        assert_eq!(parsed[1]["id"], 2.5);
        assert_eq!(parsed[0]["note"], serde_json::Value::Null);
        assert_eq!(parsed[1]["name"], "çok\nsatır");
        assert_eq!(
            render(
                Format::Insert,
                &columns,
                &rows[..1],
                "\"public\".\"users\"",
                '"',
                true
            ),
            "INSERT INTO \"public\".\"users\" (\"id\", \"name\", \"note\") VALUES (1, 'Ali, \"Veli\"', NULL);\n"
        );
        assert_eq!(
            render(Format::Markdown, &columns, &rows[1..], "t", '"', true),
            "| id | name | note |\n|---|---|---|\n| 2.5 | çok satır | a\\|b |\n"
        );
        // Tek hücre olduğu gibi.
        assert_eq!(
            render(
                Format::Tsv,
                &columns[..1],
                &[vec![Cell::Text("a\tb".into())]],
                "t",
                '"',
                false
            ),
            "a\tb"
        );
    }
}
