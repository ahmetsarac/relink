#[derive(Debug, Clone)]
pub enum DbKind {
    Postgres,
    MySql,
    Sqlite,
}

#[derive(Debug, Clone)]
pub struct ConnectionConfig {
    pub name: String,
    pub kind: DbKind,
}
