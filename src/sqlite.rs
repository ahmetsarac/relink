use rusqlite::{Connection, OpenFlags};

pub fn list_tables(path: &str) -> rusqlite::Result<Vec<String>> {
    std::thread::sleep(std::time::Duration::from_secs(3));
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?; // 1) veritabanını aç
    let mut stmt =
        conn.prepare("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")?; // 2) sorguyu hazırla (SQL burada ayrıştırılır)
    let rows = stmt.query_map([], |row| row.get(0))?; // 3) çalıştır; her satırdan 0. sütunu al
    rows.collect()
}
