use std::{fs, io, path::PathBuf};

use crate::{app_info::APP_ID, connection::ConnectionConfig};

/// ~/Library/Application Support/<APP_ID>/connections.json
fn connections_path() -> io::Result<PathBuf> {
    let dir = dirs::config_dir().ok_or_else(|| io::Error::other("ayar klasörü bulunamadı"))?;
    let connections_path = dir.join(APP_ID).join("connections.json");
    Ok(connections_path)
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
