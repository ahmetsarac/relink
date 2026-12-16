//! Diske yazılan her şey: bağlantılar, sorgu geçmişi, açık sekmeler (oturum).
//! Hepsi ~/Library/Application Support/<APP_ID>/ altında.

use std::io::{BufRead, Write};
use std::{fs, io, path::PathBuf};

use serde::{Deserialize, Serialize};

use crate::{app_info::APP_ID, connection::ConnectionConfig};

fn app_file(name: &str) -> io::Result<PathBuf> {
    let dir = dirs::config_dir().ok_or_else(|| io::Error::other("ayar klasörü bulunamadı"))?;
    Ok(dir.join(APP_ID).join(name))
}

fn write_file(path: &PathBuf, text: &str) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    // Önce geçici dosyaya yaz, sonra adını değiştir: yazarken uygulama kapanırsa eski
    // dosya bozulmadan kalır.
    let temp = path.with_extension("tmp");
    fs::write(&temp, text)?;
    fs::rename(temp, path)
}

/// ~/Library/Application Support/<APP_ID>/connections.json
fn connections_path() -> io::Result<PathBuf> {
    app_file("connections.json")
}

pub fn load_connections() -> io::Result<Vec<ConnectionConfig>> {
    let path = connections_path()?;
    if !path.exists() {
        return Ok(Vec::new());
    }
    let text = fs::read_to_string(path)?;
    let connections = serde_json::from_str(&text)?;
    Ok(connections)
}

pub fn save_connections(connections: &[ConnectionConfig]) -> io::Result<()> {
    let path = connections_path()?;
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let json = serde_json::to_string_pretty(connections)?;
    fs::write(&path, json)?;
    Ok(())
}

// ---- Sorgu geçmişi ----

/// Çalıştırılan bir sorgu. `history.jsonl` dosyasına her satıra bir tane eklenir.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HistoryEntry {
    /// Bağlantının kalıcı kimliği (`ConnectionConfig::uid`).
    pub connection: String,
    pub sql: String,
    /// Unix zamanı (saniye).
    pub at: i64,
    pub ms: u64,
    pub ok: bool,
    /// "12 satır", "3 satır etkilendi", ya da hata mesajı.
    pub summary: String,
}

/// Dosya bundan uzarsa eski kayıtlar atılır.
const HISTORY_KEEP: usize = 5000;

pub fn append_history(entry: &HistoryEntry) -> io::Result<()> {
    let path = app_file("history.jsonl")?;
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)?;
    writeln!(file, "{}", serde_json::to_string(entry)?)?;
    Ok(())
}

/// Bir bağlantının geçmişi, en yeni önce. (Dosya çok uzadıysa kısaltılır.)
pub fn load_history(connection: &str) -> io::Result<Vec<HistoryEntry>> {
    let path = app_file("history.jsonl")?;
    if !path.exists() {
        return Ok(Vec::new());
    }
    let lines: Vec<String> = io::BufReader::new(fs::File::open(&path)?)
        .lines()
        .collect::<Result<_, _>>()?;
    if lines.len() > HISTORY_KEEP * 2 {
        let kept = lines[lines.len() - HISTORY_KEEP..].join("\n") + "\n";
        write_file(&path, &kept)?;
    }
    let mut entries: Vec<HistoryEntry> = lines
        .iter()
        .filter_map(|line| serde_json::from_str::<HistoryEntry>(line).ok())
        .filter(|entry| entry.connection == connection)
        .collect();
    entries.reverse();
    Ok(entries)
}

// ---- Oturum: açık sekmeler ve pencere ----

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum SavedTab {
    Table {
        connection: String,
        schema: String,
        table: String,
    },
    Query {
        connection: String,
        title: String,
        text: String,
        /// Sekme bir `.sql` dosyasına bağlıysa yolu.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        file: Option<std::path::PathBuf>,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Session {
    #[serde(default)]
    pub tabs: Vec<SavedTab>,
    #[serde(default)]
    pub active: Option<usize>,
    /// Pencerenin konumu ve boyutu: (x, y, genişlik, yükseklik).
    #[serde(default)]
    pub window: Option<(f32, f32, f32, f32)>,
    #[serde(default = "yes")]
    pub sidebar_visible: bool,
    #[serde(default)]
    pub sidebar_width: Option<f32>,
}

fn yes() -> bool {
    true
}

pub fn load_session() -> Session {
    app_file("session.json")
        .and_then(|path| fs::read_to_string(path))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or(Session {
            sidebar_visible: true,
            ..Default::default()
        })
}

pub fn save_session(session: &Session) -> io::Result<()> {
    write_file(
        &app_file("session.json")?,
        &serde_json::to_string_pretty(session)?,
    )
}

// ---- Ayarlar ----

pub fn load_settings() -> crate::settings::Settings {
    app_file("settings.json")
        .and_then(|path| fs::read_to_string(path))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

pub fn save_settings(settings: &crate::settings::Settings) -> io::Result<()> {
    write_file(
        &app_file("settings.json")?,
        &serde_json::to_string_pretty(settings)?,
    )
}
