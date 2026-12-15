use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DbKind {
    Postgres,
    MySql,
    MsSql,
    #[default]
    Sqlite,
}

impl DbKind {
    /// Dışa aktarılan INSERT'lerde ad tırnağı: MySQL ters tırnak, SQL Server `[ad]`,
    /// diğerleri çift tırnak.
    pub fn quote_char(&self) -> char {
        match self {
            DbKind::MySql => '`',
            DbKind::MsSql => '[',
            DbKind::Sqlite | DbKind::Postgres => '"',
        }
    }
}

impl std::fmt::Display for DbKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let text = match self {
            Self::Postgres => "PostgreSQL",
            Self::MySql => "MySQL",
            Self::MsSql => "SQL Server",
            Self::Sqlite => "SQLite",
        };
        write!(f, "{}", text)
    }
}

/// Sunucuyla bağlantının şifrelenmesi (TLS/SSL). Postgres'in `sslmode` seçeneklerine karşılık gelir.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SslMode {
    /// Şifreleme yok.
    Disable,
    /// Sunucu destekliyorsa şifrele, desteklemiyorsa şifresiz devam et.
    #[default]
    Prefer,
    /// Şifreleme zorunlu; sertifika doğrulanmaz (kendinden imzalı sertifikalar da kabul).
    Require,
    /// Şifreleme zorunlu ve sertifika ile sunucu adı doğrulanır. En güvenlisi.
    VerifyFull,
}

impl SslMode {
    pub const ALL: [SslMode; 4] = [
        SslMode::Disable,
        SslMode::Prefer,
        SslMode::Require,
        SslMode::VerifyFull,
    ];

    pub fn label(self) -> &'static str {
        match self {
            SslMode::Disable => "Kapalı",
            SslMode::Prefer => "Tercih et",
            SslMode::Require => "Zorunlu",
            SslMode::VerifyFull => "Doğrula",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            SslMode::Disable => {
                "Bağlantı şifrelenmez. Yalnızca kendi bilgisayarındaki sunucular için."
            }
            SslMode::Prefer => {
                "Sunucu destekliyorsa şifrelenir, desteklemiyorsa şifresiz bağlanılır."
            }
            SslMode::Require => {
                "Şifreleme zorunlu, sertifika doğrulanmaz (kendinden imzalı olabilir)."
            }
            SslMode::VerifyFull => "Şifreleme zorunlu; sertifika ve sunucu adı doğrulanır.",
        }
    }
}

/// SQL Server'a giriş türü.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SqlLogin {
    /// SQL Server'ın kendi kullanıcısı (`sa` gibi).
    #[default]
    Password,
    /// Windows (Active Directory) hesabı, adı ve şifresi yazılarak.
    Windows,
    /// Bilgisayarda oturum açmış kullanıcı; şifre sorulmaz.
    Integrated,
}

impl SqlLogin {
    pub const ALL: [SqlLogin; 3] = [SqlLogin::Password, SqlLogin::Windows, SqlLogin::Integrated];

    pub fn label(self) -> &'static str {
        match self {
            SqlLogin::Password => "SQL Server",
            SqlLogin::Windows => "Windows hesabı",
            SqlLogin::Integrated => "Bu oturum",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            SqlLogin::Password => "SQL Server'da tanımlı kullanıcı adı ve şifre.",
            SqlLogin::Windows => "Windows kullanıcı adını ALAN\\kullanıcı biçiminde yazın.",
            SqlLogin::Integrated if cfg!(windows) => {
                "Windows'ta oturum açmış kullanıcıyla girilir, şifre sorulmaz."
            }
            SqlLogin::Integrated => {
                "Kerberos biletiyle girilir, şifre sorulmaz. Bilet yoksa Terminal'de \
                 `kinit kullanıcı@ALAN` çalıştırın. Sunucunun tam adını yazın (db.sirket.local)."
            }
        }
    }
}

fn is_default_login(login: &SqlLogin) -> bool {
    *login == SqlLogin::default()
}

/// Bağlantının ortamı: renkli bir etiketle her yerde gösterilir. Prod'da veriyi
/// değiştiren ifadeler çalışmadan önce onay istenir.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Environment {
    #[default]
    None,
    Development,
    Test,
    Staging,
    Production,
}

impl Environment {
    pub const ALL: [Environment; 5] = [
        Environment::None,
        Environment::Development,
        Environment::Test,
        Environment::Staging,
        Environment::Production,
    ];

    /// Formdaki ad.
    pub fn label(self) -> &'static str {
        match self {
            Environment::None => "Yok",
            Environment::Development => "Geliştirme",
            Environment::Test => "Test",
            Environment::Staging => "Staging",
            Environment::Production => "Prod",
        }
    }

    /// Etiketin kısa yazısı; ortam yoksa `None`.
    pub fn tag(self) -> Option<&'static str> {
        match self {
            Environment::None => None,
            Environment::Development => Some("DEV"),
            Environment::Test => Some("TEST"),
            Environment::Staging => Some("STAGING"),
            Environment::Production => Some("PROD"),
        }
    }

    pub fn is_production(self) -> bool {
        self == Environment::Production
    }
}

fn is_default_environment(environment: &Environment) -> bool {
    *environment == Environment::None
}

fn is_false(value: &bool) -> bool {
    !*value
}

fn is_default_ssl(mode: &SslMode) -> bool {
    *mode == SslMode::default()
}

/// Diske (connections.json) yazılan bağlantı ayarları. Hangi alanların dolu olduğu türe
/// bağlıdır: SQLite için `path`, sunucu veritabanları için `host`/`port`/`database`/`user`.
///
/// `#[serde(default)]`: eski dosyalarda olmayan alanlar boş gelir; `skip_serializing_if`:
/// boş alanlar dosyaya hiç yazılmaz, dosya sade kalır.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ConnectionConfig {
    /// Kalıcı kimlik: sorgu geçmişi ve açık sekmeler bağlantıyı bununla bulur (ad
    /// değişebilir, iki bağlantı aynı adı taşıyabilir). Eski dosyalarda yoksa yüklenirken
    /// verilir.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub uid: String,
    pub name: String,
    pub kind: DbKind,
    /// Ortam etiketi (DEV, TEST, STAGING, PROD).
    #[serde(default, skip_serializing_if = "is_default_environment")]
    pub environment: Environment,
    /// Salt okunur: veriyi değiştiren ifadeler çalıştırılmaz, tablo düzenlenemez.
    #[serde(default, skip_serializing_if = "is_false")]
    pub read_only: bool,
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
    /// Yalnızca SQL Server.
    #[serde(default, skip_serializing_if = "is_default_login")]
    pub login: SqlLogin,
    /// SSH tünelinin yerel ucu: `host`/`port` yerine buraya bağlanılır. `host` sunucunun
    /// gerçek adı olarak kalır (sertifika ve Kerberos o adla doğrulanır). Dosyaya yazılmaz.
    #[serde(skip)]
    pub dial: Option<(String, u16)>,
    #[serde(default, skip_serializing_if = "is_default_ssl")]
    pub ssl_mode: SslMode,
    /// Şifre dosyaya YAZILMAZ; macOS Keychain'de bu anahtarla saklanır.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret_id: Option<String>,
    /// Kendi sertifika otoritesi (CA), PEM dosyası: sunucu sertifikası buna göre doğrulanır.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssl_ca: Option<String>,
    /// İstemci sertifikası (mTLS): PKCS#12 (.p12 / .pfx) dosyası. Şifresi Keychain'de.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssl_identity: Option<String>,
    /// Bağlanırken doldurulur (Keychain'den ya da formdan); dosyaya yazılmaz.
    #[serde(skip)]
    pub identity_password: Option<String>,
    /// Doluysa veritabanına bu SSH sunucusu üzerinden (tünelle) bağlanılır.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssh: Option<SshTunnel>,
}

/// SSH tüneli ayarları. `host` bir `~/.ssh/config` takma adı da olabilir; o zaman diğer
/// alanlar boş bırakılabilir.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SshTunnel {
    pub host: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<String>,
    /// Özel anahtar dosyası; boşsa ssh-agent / `~/.ssh/config` kullanılır.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_path: Option<String>,
}
