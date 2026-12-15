//! Uygulamanın kendi dosyaları (şimdilik ikonlar).
//!
//! gpui bir dosyaya `svg().path("icons/table.svg")` gibi bir yolla eriştiğinde, bu yolu
//! uygulamaya verilen `AssetSource`'a sorar. Biz dosyaları `include_bytes!` ile derleme
//! anında programın İÇİNE gömüyoruz: çalışırken `assets/` klasörü yanında olmasa da çalışır.

use std::borrow::Cow;

use gpui::{AssetSource, Result, SharedString};

/// İkon yolları tek yerde dursun; yazım hatası derleme hatası olsun.
pub mod icon {
    pub const DATABASE: &str = "icons/database.svg";
    pub const FOLDER: &str = "icons/folder.svg";
    pub const TABLE: &str = "icons/table.svg";
    pub const VIEW: &str = "icons/view.svg";
    pub const INDEX: &str = "icons/index.svg";
    pub const TRIGGER: &str = "icons/trigger.svg";
    pub const CHEVRON_RIGHT: &str = "icons/chevron-right.svg";
    pub const CHEVRON_DOWN: &str = "icons/chevron-down.svg";
    pub const QUERY: &str = "icons/query.svg";
    pub const PLAY: &str = "icons/play.svg";
    pub const SCHEMA: &str = "icons/schema.svg";
    pub const COLUMN: &str = "icons/column.svg";
    pub const LINK: &str = "icons/link.svg";
    pub const REFRESH: &str = "icons/refresh.svg";
    pub const COPY: &str = "icons/copy.svg";
    pub const CHECK: &str = "icons/check.svg";
    pub const SETTINGS: &str = "icons/settings.svg";
    pub const DB_SQLITE: &str = "icons/db-sqlite.svg";
    pub const DB_POSTGRES: &str = "icons/db-postgres.svg";
    pub const DB_MYSQL: &str = "icons/db-mysql.svg";
    pub const DB_MSSQL: &str = "icons/db-mssql.svg";

    /// Veritabanı türünün ikonu: SQLite tüy, PostgreSQL fil, MySQL yunus,
    /// SQL Server sunucu kasası.
    pub fn for_kind(kind: &crate::connection::DbKind) -> &'static str {
        use crate::connection::DbKind;
        match kind {
            DbKind::Sqlite => DB_SQLITE,
            DbKind::Postgres => DB_POSTGRES,
            DbKind::MySql => DB_MYSQL,
            DbKind::MsSql => DB_MSSQL,
        }
    }
    pub const CHEVRON_LEFT: &str = "icons/chevron-left.svg";
}

/// (yol, içerik) çiftleri. `include_bytes!` yolu bu kaynak dosyaya göre çözer.
const FILES: &[(&str, &[u8])] = &[
    (
        icon::DATABASE,
        include_bytes!("../assets/icons/database.svg"),
    ),
    (icon::FOLDER, include_bytes!("../assets/icons/folder.svg")),
    (icon::TABLE, include_bytes!("../assets/icons/table.svg")),
    (icon::VIEW, include_bytes!("../assets/icons/view.svg")),
    (icon::INDEX, include_bytes!("../assets/icons/index.svg")),
    (icon::TRIGGER, include_bytes!("../assets/icons/trigger.svg")),
    (
        icon::CHEVRON_RIGHT,
        include_bytes!("../assets/icons/chevron-right.svg"),
    ),
    (
        icon::CHEVRON_DOWN,
        include_bytes!("../assets/icons/chevron-down.svg"),
    ),
    (icon::QUERY, include_bytes!("../assets/icons/query.svg")),
    (icon::PLAY, include_bytes!("../assets/icons/play.svg")),
    (icon::SCHEMA, include_bytes!("../assets/icons/schema.svg")),
    (icon::COLUMN, include_bytes!("../assets/icons/column.svg")),
    (icon::LINK, include_bytes!("../assets/icons/link.svg")),
    (icon::REFRESH, include_bytes!("../assets/icons/refresh.svg")),
    (icon::COPY, include_bytes!("../assets/icons/copy.svg")),
    (icon::CHECK, include_bytes!("../assets/icons/check.svg")),
    (
        icon::SETTINGS,
        include_bytes!("../assets/icons/settings.svg"),
    ),
    (
        icon::DB_SQLITE,
        include_bytes!("../assets/icons/db-sqlite.svg"),
    ),
    (
        icon::DB_POSTGRES,
        include_bytes!("../assets/icons/db-postgres.svg"),
    ),
    (
        icon::DB_MYSQL,
        include_bytes!("../assets/icons/db-mysql.svg"),
    ),
    (
        icon::DB_MSSQL,
        include_bytes!("../assets/icons/db-mssql.svg"),
    ),
    (
        icon::CHEVRON_LEFT,
        include_bytes!("../assets/icons/chevron-left.svg"),
    ),
];

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        let file = FILES.iter().find(|(file_path, _)| *file_path == path);
        Ok(file.map(|(_, bytes)| Cow::Borrowed(*bytes)))
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        Ok(FILES
            .iter()
            .filter(|(file_path, _)| file_path.starts_with(path))
            .map(|(file_path, _)| SharedString::from(*file_path))
            .collect())
    }
}
