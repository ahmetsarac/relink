use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DbKind {
    Postgres,
    MySql,
    #[default]
    Sqlite,
}

impl std::fmt::Display for DbKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let text = match self {
            Self::Postgres => "PostgreSQL",
            Self::MySql => "MySQL",
            Self::Sqlite => "SQLite",
        };
        write!(f, "{}", text)
    }
}

/// Diske (connections.json) yazılan bağlantı ayarları. Hangi alanların dolu olduğu türe
/// bağlıdır: SQLite için `path`, sunucu veritabanları için `host`/`port`/`database`/`user`.
///
/// `#[serde(default)]`: eski dosyalarda olmayan alanlar boş gelir; `skip_serializing_if`:
/// boş alanlar dosyaya hiç yazılmaz, dosya sade kalır.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ConnectionConfig {
    pub name: String,
    pub kind: DbKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub database: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<String>,
    /// Şifre dosyaya YAZILMAZ; macOS Keychain'de bu anahtarla saklanır.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret_id: Option<String>,
}
