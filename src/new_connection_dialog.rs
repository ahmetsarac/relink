use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, AppContext, Context, Div, Entity, EventEmitter, Focusable, FontWeight,
    InteractiveElement, IntoElement, ParentElement, PathPromptOptions, Render, Rgba, Stateful,
    StatefulInteractiveElement, Styled, Task, Window, div, px, svg,
};

use crate::assets::icon;
use crate::connection::{ConnectionConfig, DbKind, Environment, SqlLogin, SshTunnel, SslMode};
use crate::db::{self, QueryOutcome};
use crate::secrets;
use crate::text_input::{TextInput, TextInputEvent};
use crate::theme;

pub enum DialogEvent {
    Cancelled,
    Created(ConnectionConfig),
    Updated { id: usize, config: ConnectionConfig },
}

enum Step {
    ChooseKind,
    Form(DbKind),
}

/// "Bağlantıyı test et" düğmesinin sonucu.
enum TestState {
    Idle,
    Running,
    Succeeded(String),
    Failed(String),
}

gpui::actions!(connection_dialog, [CloseDialog]);

/// Uygulama açılırken bir kez: Esc pencereyi kapatır (metin kutusu odakta değilken de).
pub fn bind_keys(cx: &mut gpui::App) {
    cx.bind_keys([gpui::KeyBinding::new(
        "escape",
        CloseDialog,
        Some("ConnectionDialog"),
    )]);
}

pub struct NewConnectionDialog {
    step: Step,
    focus_handle: gpui::FocusHandle,
    /// İlk çizimde odak pencereye (Esc hemen çalışsın).
    focus_pending: bool,
    _subscriptions: Vec<gpui::Subscription>,
    name_input: Entity<TextInput>,
    // SQLite
    path_input: Entity<TextInput>,
    // Sunucu veritabanları (PostgreSQL)
    host_input: Entity<TextInput>,
    port_input: Entity<TextInput>,
    database_input: Entity<TextInput>,
    user_input: Entity<TextInput>,
    password_input: Entity<TextInput>,
    /// Kaydet'e basıldığında bulunan hata (boş ad, olmayan dosya...). Formun altında gösterilir.
    error: Option<String>,
    /// Düzenleme modunda: düzenlenen bağlantının id'si. Yeni bağlantıda `None`.
    editing: Option<usize>,
    /// Düzenlenen bağlantının Keychain anahtarı: şifre alanı boş bırakılırsa eski şifre kalır.
    existing_secret: Option<String>,
    test: TestState,
    test_task: Option<Task<()>>,
    ssl_mode: SslMode,
    /// SQL Server'a giriş türü.
    login: SqlLogin,
    environment: Environment,
    read_only: bool,
    // SSH tüneli (isteğe bağlı)
    ssh_enabled: bool,
    ssh_host_input: Entity<TextInput>,
    ssh_port_input: Entity<TextInput>,
    ssh_user_input: Entity<TextInput>,
    ssh_key_input: Entity<TextInput>,
    // Sertifikalar (isteğe bağlı): kendi CA'sı ve istemci sertifikası.
    certs_enabled: bool,
    ca_input: Entity<TextInput>,
    identity_input: Entity<TextInput>,
    identity_password_input: Entity<TextInput>,
}

impl EventEmitter<DialogEvent> for NewConnectionDialog {}

/// Formdan okunan, henüz kaydedilmemiş bağlantı ve (varsa) yazılan şifre.
struct FormValues {
    config: ConnectionConfig,
    password: String,
    /// İstemci sertifikasının (.p12) yazılan şifresi (boşsa kayıtlı olan kalır).
    identity_password: String,
}

impl NewConnectionDialog {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self::with_config(None, &ConnectionConfig::default(), cx)
    }

    /// Var olan bir bağlantıyı düzenlemek için: tür seçimi atlanır, alanlar dolu gelir.
    pub fn edit(id: usize, config: &ConnectionConfig, cx: &mut Context<Self>) -> Self {
        Self::with_config(Some(id), config, cx)
    }

    fn with_config(
        editing: Option<usize>,
        config: &ConnectionConfig,
        cx: &mut Context<Self>,
    ) -> Self {
        let text = |value: &Option<String>, fallback: &str| {
            value.clone().unwrap_or_else(|| fallback.to_string())
        };
        let name = config.name.clone();
        let path = text(&config.path, "");
        let host = text(&config.host, "localhost");
        let port = config.port.unwrap_or(5432).to_string();
        // MySQL bağlantısı veritabanısız kaydedilmiş olabilir: o zaman boş kalsın.
        let database = match config.kind {
            DbKind::MySql | DbKind::MsSql => config.database.clone().unwrap_or_default(),
            _ => text(&config.database, "postgres"),
        };
        let user = text(&config.user, "postgres");
        let ssh = config.ssh.clone().unwrap_or_default();
        let password_hint = if config.secret_id.is_some() {
            "Kayıtlı şifre korunur"
        } else {
            "Şifre"
        };
        let mut dialog = Self {
            focus_handle: cx.focus_handle(),
            focus_pending: true,
            _subscriptions: Vec::new(),
            step: if editing.is_some() {
                Step::Form(config.kind.clone())
            } else {
                Step::ChooseKind
            },
            name_input: cx.new(|cx| TextInput::new("Bağlantı adı", cx).with_text(name)),
            path_input: cx.new(|cx| TextInput::new("/yol/veritabani.db", cx).with_text(path)),
            host_input: cx.new(|cx| TextInput::new("localhost", cx).with_text(host)),
            port_input: cx.new(|cx| TextInput::new("5432", cx).with_text(port)),
            database_input: cx.new(|cx| {
                // MySQL'de veritabanı zorunlu değil; ipucu bunu söylesin.
                let hint = if matches!(config.kind, DbKind::MySql | DbKind::MsSql) {
                    "Boş bırakılabilir"
                } else {
                    "postgres"
                };
                TextInput::new(hint, cx).with_text(database)
            }),
            user_input: cx.new(|cx| TextInput::new("postgres", cx).with_text(user)),
            password_input: cx.new(|cx| TextInput::new(password_hint, cx).masked()),
            error: None,
            editing,
            existing_secret: config.secret_id.clone(),
            test: TestState::Idle,
            test_task: None,
            ssl_mode: config.ssl_mode,
            login: config.login,
            environment: config.environment,
            read_only: config.read_only,
            ssh_enabled: config.ssh.is_some(),
            ssh_host_input: cx.new(|cx| {
                TextInput::new("bastion.ornek.com ya da ~/.ssh/config adı", cx)
                    .with_text(ssh.host.clone())
            }),
            ssh_port_input: cx.new(|cx| {
                TextInput::new("22", cx)
                    .with_text(ssh.port.map(|p| p.to_string()).unwrap_or_default())
            }),
            ssh_user_input: cx.new(|cx| {
                TextInput::new("Boşsa ~/.ssh/config", cx)
                    .with_text(ssh.user.clone().unwrap_or_default())
            }),
            certs_enabled: config.ssl_ca.is_some() || config.ssl_identity.is_some(),
            ca_input: cx.new(|cx| {
                TextInput::new("/yol/ca.pem (boşsa sistemin güvendikleri)", cx)
                    .with_text(config.ssl_ca.clone().unwrap_or_default())
            }),
            identity_input: cx.new(|cx| {
                TextInput::new("/yol/istemci.p12", cx)
                    .with_text(config.ssl_identity.clone().unwrap_or_default())
            }),
            identity_password_input: cx.new(|cx| {
                let hint = if config.ssl_identity.is_some() && config.secret_id.is_some() {
                    "Kayıtlı şifre korunur"
                } else {
                    "Sertifika şifresi"
                };
                TextInput::new(hint, cx).masked()
            }),
            ssh_key_input: cx.new(|cx| {
                TextInput::new("Boşsa ssh-agent", cx)
                    .with_text(ssh.key_path.clone().unwrap_or_default())
            }),
        };
        // Her metin kutusunda Enter kaydeder, Esc pencereyi kapatır.
        let inputs = [
            dialog.name_input.clone(),
            dialog.path_input.clone(),
            dialog.host_input.clone(),
            dialog.port_input.clone(),
            dialog.database_input.clone(),
            dialog.user_input.clone(),
            dialog.password_input.clone(),
            dialog.ssh_host_input.clone(),
            dialog.ssh_port_input.clone(),
            dialog.ssh_user_input.clone(),
            dialog.ssh_key_input.clone(),
            dialog.ca_input.clone(),
            dialog.identity_input.clone(),
            dialog.identity_password_input.clone(),
        ];
        dialog._subscriptions = inputs
            .iter()
            .map(|input| {
                cx.subscribe(input, |this, _input, event, cx| match event {
                    TextInputEvent::Submit => {
                        if matches!(this.step, Step::Form(_)) {
                            this.submit(cx);
                        }
                    }
                    TextInputEvent::Cancel => cx.emit(DialogEvent::Cancelled),
                })
            })
            .collect();
        dialog
    }

    /// Formdaki SSH ayarları; kapalıysa `None`.
    fn read_ssh(&self, cx: &Context<Self>) -> Result<Option<SshTunnel>, String> {
        if !self.ssh_enabled {
            return Ok(None);
        }
        let read = |input: &Entity<TextInput>| input.read(cx).text().trim().to_string();
        let host = read(&self.ssh_host_input);
        if host.is_empty() {
            return Err("SSH sunucusu boş olamaz (ya da SSH tünelini kapatın).".into());
        }
        let port = match read(&self.ssh_port_input) {
            text if text.is_empty() => None,
            text => Some(
                text.parse::<u16>()
                    .map_err(|_| "SSH portu 1 ile 65535 arasında bir sayı olmalı.".to_string())?,
            ),
        };
        let optional = |text: String| (!text.is_empty()).then_some(text);
        Ok(Some(SshTunnel {
            host,
            port,
            user: optional(read(&self.ssh_user_input)),
            key_path: optional(read(&self.ssh_key_input)),
        }))
    }

    /// Tür seçilince sunucu alanlarına o türün alışılmış değerlerini koyar
    /// (Postgres: 5432 / postgres, MySQL: 3306 / root).
    fn apply_defaults(&mut self, kind: &DbKind, cx: &mut Context<Self>) {
        let (port, user, database, database_hint) = match kind {
            DbKind::Postgres => ("5432", "postgres", "postgres", "postgres"),
            // MySQL'de boş bırakılırsa tüm veritabanları ağaçta görünür.
            DbKind::MySql => ("3306", "root", "", "Boş bırakılabilir"),
            // Boşsa kullanıcının varsayılan veritabanı (genelde master) açılır.
            DbKind::MsSql => ("1433", "sa", "", "Boşsa kullanıcının varsayılanı"),
            DbKind::Sqlite => return,
        };
        self.port_input
            .update(cx, |input, cx| input.set_text(port, cx));
        self.user_input
            .update(cx, |input, cx| input.set_text(user, cx));
        self.database_input.update(cx, |input, cx| {
            input.set_text(database, cx);
            input.set_placeholder(database_hint, cx);
        });
    }

    fn form_kind(&self) -> Option<DbKind> {
        match &self.step {
            Step::Form(kind) => Some(kind.clone()),
            Step::ChooseKind => None,
        }
    }

    /// Formu okur ve kontrol eder. Hata varsa kullanıcıya gösterilecek mesajı döndürür.
    fn read_form(&self, cx: &Context<Self>) -> Result<FormValues, String> {
        let mut values = self.read_fields(cx)?;
        values.config.environment = self.environment;
        values.config.read_only = self.read_only;
        Ok(values)
    }

    fn read_fields(&self, cx: &Context<Self>) -> Result<FormValues, String> {
        let read = |input: &Entity<TextInput>| input.read(cx).text().trim().to_string();
        let name = read(&self.name_input);
        if name.is_empty() {
            return Err("Bağlantı adı boş olamaz.".into());
        }
        match self.form_kind() {
            Some(DbKind::Sqlite) => {
                let path = read(&self.path_input);
                if path.is_empty() {
                    return Err("Bir veritabanı dosyası seçin.".into());
                }
                if !std::path::Path::new(&path).is_file() {
                    return Err(format!("Dosya bulunamadı: {path}"));
                }
                Ok(FormValues {
                    config: ConnectionConfig {
                        name,
                        kind: DbKind::Sqlite,
                        path: Some(path),
                        ..Default::default()
                    },
                    password: String::new(),
                    identity_password: String::new(),
                })
            }
            Some(kind @ (DbKind::Postgres | DbKind::MySql | DbKind::MsSql)) => {
                let host = read(&self.host_input);
                let database = read(&self.database_input);
                let user = read(&self.user_input);
                let login = if kind == DbKind::MsSql {
                    self.login
                } else {
                    SqlLogin::default()
                };
                if host.is_empty() {
                    return Err("Sunucu boş olamaz.".into());
                }
                if user.is_empty() && login != SqlLogin::Integrated {
                    return Err("Kullanıcı boş olamaz.".into());
                }
                // Postgres her zaman bir veritabanına bağlanır; MySQL'de boş bırakılabilir
                // (o zaman tüm veritabanları ağaçta şema olarak görünür).
                if database.is_empty() && kind == DbKind::Postgres {
                    return Err("Veritabanı boş olamaz.".into());
                }
                let port: u16 = read(&self.port_input)
                    .parse()
                    .map_err(|_| "Port 1 ile 65535 arasında bir sayı olmalı.".to_string())?;
                Ok(FormValues {
                    config: ConnectionConfig {
                        name,
                        kind,
                        host: Some(host),
                        port: Some(port),
                        database: (!database.is_empty()).then_some(database),
                        user: (!user.is_empty()).then_some(user),
                        login,
                        ssl_mode: self.ssl_mode,
                        ssh: self.read_ssh(cx)?,
                        ssl_ca: self
                            .certs_enabled
                            .then(|| read(&self.ca_input))
                            .filter(|p| !p.is_empty()),
                        ssl_identity: self
                            .certs_enabled
                            .then(|| read(&self.identity_input))
                            .filter(|p| !p.is_empty()),
                        ..Default::default()
                    },
                    identity_password: self.identity_password_input.read(cx).text().to_string(),
                    // Şifrenin başındaki/sonundaki boşluklar şifrenin parçası olabilir: kırpma.
                    password: self.password_input.read(cx).text().to_string(),
                })
            }
            _ => Err("Bu veritabanı türü henüz desteklenmiyor.".into()),
        }
    }

    /// Alanları kontrol eder; her şey doğruysa bağlantıyı kaydetme olayını gönderir.
    fn submit(&mut self, cx: &mut Context<Self>) {
        let FormValues {
            mut config,
            password,
            identity_password,
        } = match self.read_form(cx) {
            Ok(values) => values,
            Err(error) => {
                self.error = Some(error);
                cx.notify();
                return;
            }
        };

        // Sunucu veritabanları şifre kullanır (SQLite dosyası kullanmaz).
        if config.kind != DbKind::Sqlite {
            config.secret_id = self.existing_secret.clone();
            // Yeni bir şifre yazıldıysa Keychain'e kaydet; boşsa eskisi (varsa) kalır.
            if !password.is_empty() {
                let secret_id = config
                    .secret_id
                    .clone()
                    .unwrap_or_else(secrets::new_secret_id);
                if let Err(error) = secrets::save_password(&secret_id, &password) {
                    self.error = Some(error);
                    cx.notify();
                    return;
                }
                config.secret_id = Some(secret_id);
            }
            // İstemci sertifikasının şifresi de Keychain'e (bağlantının anahtarının yanına).
            if config.ssl_identity.is_some() && !identity_password.is_empty() {
                let secret_id = config
                    .secret_id
                    .clone()
                    .unwrap_or_else(secrets::new_secret_id);
                if let Err(error) = secrets::save_password(
                    &secrets::identity_secret_id(&secret_id),
                    &identity_password,
                ) {
                    self.error = Some(error);
                    cx.notify();
                    return;
                }
                config.secret_id = Some(secret_id);
            }
        }

        match self.editing {
            Some(id) => cx.emit(DialogEvent::Updated { id, config }),
            None => cx.emit(DialogEvent::Created(config)),
        }
    }

    /// Formdaki ayarlarla bağlanmayı dener (kaydetmeden).
    fn test_connection(&mut self, cx: &mut Context<Self>) {
        let FormValues {
            mut config,
            password,
            identity_password,
        } = match self.read_form(cx) {
            Ok(values) => values,
            Err(error) => {
                self.test = TestState::Failed(error);
                cx.notify();
                return;
            }
        };
        // Sertifika şifresi: yazılan, yoksa kayıtlı olan.
        config.identity_password = if identity_password.is_empty() {
            self.existing_secret
                .as_deref()
                .map(secrets::identity_secret_id)
                .and_then(|id| secrets::load_password(&id))
        } else {
            Some(identity_password)
        };
        // Şifre yazılmadıysa düzenlenen bağlantının kayıtlı şifresini dene.
        let password = if password.is_empty() {
            self.existing_secret
                .as_deref()
                .and_then(secrets::load_password)
        } else {
            Some(password)
        };

        self.test = TestState::Running;
        self.error = None;
        self.test_task = Some(cx.spawn(async move |this, cx| {
            // `?` hangi hata tipine dönüşeceğini bilsin diye sonucun tipini yazıyoruz.
            let result: Result<String, db::DbError> = cx
                .background_spawn(async move {
                    let mut driver = db::connect_with_password(&config, password.as_deref())?;
                    // Postgres'te sürümün yanında bağlantının gerçekten şifreli olup olmadığını
                    // da soruyoruz: "Tercih et" modunda sunucu SSL'siz de kabul edebilir.
                    let sql = match config.kind {
                        DbKind::Postgres => {
                            "SELECT version(), (SELECT ssl::text FROM pg_stat_ssl \
                             WHERE pid = pg_backend_pid())"
                        }
                        DbKind::MySql => {
                            "SELECT CONCAT('MySQL ', VERSION()), \
                                    (SELECT IF(VARIABLE_VALUE <> '', 'true', 'false') \
                                     FROM performance_schema.session_status \
                                     WHERE VARIABLE_NAME = 'Ssl_cipher')"
                        }
                        // Şifreleme bilgisini görmek için yetki gerekir; yoksa yalnızca sürüm.
                        DbKind::MsSql => {
                            "IF HAS_PERMS_BY_NAME(NULL, NULL, 'VIEW SERVER STATE') = 1 \
                               SELECT 'SQL_Server ' + CAST(SERVERPROPERTY('ProductVersion') AS varchar(40)), \
                                      LOWER((SELECT encrypt_option FROM sys.dm_exec_connections \
                                             WHERE session_id = @@SPID)) \
                             ELSE \
                               SELECT 'SQL_Server ' + CAST(SERVERPROPERTY('ProductVersion') AS varchar(40))"
                        }
                        DbKind::Sqlite => "SELECT 'SQLite ' || sqlite_version()",
                    };
                    let row = match driver.execute(sql, 1)? {
                        QueryOutcome::Rows { result, .. } => {
                            result.rows.into_iter().next().unwrap_or_default()
                        }
                        _ => Vec::new(),
                    };
                    // Postgres'in sürüm metni uzun: ilk iki sözcük ("PostgreSQL 16.4") yeter.
                    let version = row
                        .first()
                        .map(|value| value.to_string())
                        .unwrap_or_default()
                        .split_whitespace()
                        .take(2)
                        .collect::<Vec<_>>()
                        .join(" ")
                        .replace('_', " ");
                    Ok(match row.get(1).map(|value| value.to_string()).as_deref() {
                        Some("true") => format!("{version}, şifreli (SSL)"),
                        Some(_) => format!("{version}, şifresiz"),
                        None => version,
                    })
                })
                .await;
            this.update(cx, |this, cx| {
                this.test = match result {
                    Ok(summary) => TestState::Succeeded(summary),
                    Err(error) => TestState::Failed(error.to_string()),
                };
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// Native dosya seçiciyi açar; seçilen yolu yol kutusuna yazar. Ad boşsa dosya adını
    /// ad olarak da önerir.
    fn pick_file(&mut self, cx: &mut Context<Self>) {
        let answer = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Seç".into()),
        });
        let name_input = self.name_input.clone();
        let path_input = self.path_input.clone();

        cx.spawn(async move |_this, cx| {
            let Ok(Ok(Some(paths))) = answer.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let file_name = path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            let path_text = path.to_string_lossy().into_owned();

            cx.update(|cx| {
                path_input.update(cx, |input, cx| input.set_text(path_text, cx));
                name_input.update(cx, |input, cx| {
                    if input.text().is_empty() {
                        input.set_text(file_name, cx);
                    }
                });
            });
        })
        .detach();
    }

    /// Ortam etiketi seçimi ve "Salt okunur" (iki formda da).
    fn render_environment(&self, cx: &Context<Self>) -> impl IntoElement {
        let current = self.environment;
        let read_only = self.read_only;
        div()
            .flex()
            .flex_col()
            .gap_1p5()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .p(px(2.))
                    .gap(px(2.))
                    .rounded_md()
                    .bg(theme::bg_sunken())
                    .border_1()
                    .border_color(theme::line())
                    .children(
                        Environment::ALL
                            .into_iter()
                            .enumerate()
                            .map(|(ix, environment)| {
                                let selected = environment == current;
                                let color = theme::environment(environment);
                                div()
                                    .id(("environment", ix))
                                    .flex_1()
                                    .h(px(24.))
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .justify_center()
                                    .gap_1p5()
                                    .rounded_sm()
                                    .text_xs()
                                    .cursor_pointer()
                                    .when(selected, |option| {
                                        option
                                            .bg(theme::bg_raised())
                                            .text_color(theme::text())
                                            .font_weight(FontWeight::SEMIBOLD)
                                    })
                                    .when(!selected, |option| {
                                        option
                                            .text_color(theme::text_muted())
                                            .hover(|style| style.bg(theme::hover()))
                                    })
                                    .when(environment != Environment::None, |option| {
                                        option.child(div().size(px(7.)).rounded_full().bg(color))
                                    })
                                    .child(environment.label())
                                    .on_click(cx.listener(move |this, _event, _window, cx| {
                                        this.environment = environment;
                                        cx.notify();
                                    }))
                            }),
                    ),
            )
            .child(
                div()
                    .id("read-only")
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.read_only = !this.read_only;
                        cx.notify();
                    }))
                    .child(
                        div()
                            .size(px(14.))
                            .rounded_sm()
                            .border_1()
                            .border_color(if read_only {
                                theme::accent()
                            } else {
                                theme::line_strong()
                            })
                            .when(read_only, |check| check.bg(theme::accent()))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_xs()
                            .text_color(theme::text_on_accent())
                            .when(read_only, |check| check.child("✓")),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme::text_muted())
                            .child("Salt okunur (veriyi değiştiren ifadeler çalışmaz)"),
                    ),
            )
            .when(current.is_production() && !read_only, |section| {
                section.child(
                    div()
                        .text_xs()
                        .text_color(theme::text_faint())
                        .child("Prod: veriyi değiştiren ifadelerden önce onay istenir."),
                )
            })
    }

    fn render_sqlite_form(&self, cx: &Context<Self>) -> AnyElement {
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(field("Ad", self.name_input.clone()))
            .child(field("Ortam", self.render_environment(cx)))
            .child(field(
                "Veritabanı dosyası",
                div()
                    .flex()
                    .flex_row()
                    .gap_2()
                    .child(div().flex_1().child(self.path_input.clone()))
                    .child(
                        icon_button("pick-file", icon::FOLDER)
                            .on_click(cx.listener(|this, _event, _window, cx| this.pick_file(cx))),
                    ),
            ))
            .into_any_element()
    }

    /// SSL modları için yan yana duran seçim düğmeleri (segmented control).
    fn render_ssl_choice(&self, cx: &Context<Self>) -> impl IntoElement {
        let current = self.ssl_mode;
        div()
            .flex()
            .flex_col()
            .gap_1p5()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .p(px(2.))
                    .gap(px(2.))
                    .rounded_md()
                    .bg(theme::bg_sunken())
                    .border_1()
                    .border_color(theme::line())
                    .children(SslMode::ALL.into_iter().enumerate().map(|(ix, mode)| {
                        let selected = mode == current;
                        div()
                            .id(("ssl", ix))
                            .flex_1()
                            .h(px(24.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_sm()
                            .text_xs()
                            .cursor_pointer()
                            .when(selected, |option| {
                                option
                                    .bg(theme::bg_raised())
                                    .text_color(theme::text())
                                    .font_weight(FontWeight::SEMIBOLD)
                            })
                            .when(!selected, |option| {
                                option
                                    .text_color(theme::text_muted())
                                    .hover(|style| style.bg(theme::hover()))
                            })
                            .child(mode.label())
                            .on_click(cx.listener(move |this, _event, _window, cx| {
                                this.ssl_mode = mode;
                                // Ayar değişti: önceki test sonucu artık geçerli değil.
                                this.test = TestState::Idle;
                                cx.notify();
                            }))
                    })),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(theme::text_faint())
                    .child(current.description()),
            )
    }

    /// SQL Server'a giriş türü: kendi kullanıcısı, Windows hesabı ya da açık oturum.
    fn render_login_choice(&self, cx: &Context<Self>) -> impl IntoElement {
        let current = self.login;
        div()
            .flex()
            .flex_col()
            .gap_1p5()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .p(px(2.))
                    .gap(px(2.))
                    .rounded_md()
                    .bg(theme::bg_sunken())
                    .border_1()
                    .border_color(theme::line())
                    .children(SqlLogin::ALL.into_iter().enumerate().map(|(ix, login)| {
                        let selected = login == current;
                        div()
                            .id(("login", ix))
                            .flex_1()
                            .h(px(24.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_sm()
                            .text_xs()
                            .cursor_pointer()
                            .when(selected, |option| {
                                option
                                    .bg(theme::bg_raised())
                                    .text_color(theme::text())
                                    .font_weight(FontWeight::SEMIBOLD)
                            })
                            .when(!selected, |option| {
                                option
                                    .text_color(theme::text_muted())
                                    .hover(|style| style.bg(theme::hover()))
                            })
                            .child(login.label())
                            .on_click(cx.listener(move |this, _event, _window, cx| {
                                this.choose_login(login, cx);
                            }))
                    })),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(theme::text_faint())
                    .child(current.description()),
            )
    }

    fn choose_login(&mut self, login: SqlLogin, cx: &mut Context<Self>) {
        self.login = login;
        self.test = TestState::Idle;
        // Hazır gelen `sa` bir Windows hesabı değildir.
        self.user_input.update(cx, |input, cx| {
            let untouched = matches!(input.text().trim(), "" | "sa");
            match login {
                SqlLogin::Windows => {
                    input.set_placeholder("ALAN\\kullanıcı", cx);
                    if untouched {
                        input.set_text("", cx);
                    }
                }
                _ => {
                    input.set_placeholder("sa", cx);
                    if untouched {
                        input.set_text("sa", cx);
                    }
                }
            }
        });
        cx.notify();
    }

    fn render_server_form(&self, cx: &Context<Self>) -> AnyElement {
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(field("Ad", self.name_input.clone()))
            .child(field("Ortam", self.render_environment(cx)))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap_2()
                    .child(field("Sunucu", self.host_input.clone()).flex_1())
                    .child(field("Port", self.port_input.clone()).w(px(90.))),
            )
            .child(field("Veritabanı", self.database_input.clone()))
            .child(field("SSL", self.render_ssl_choice(cx)))
            .when(self.form_kind() == Some(DbKind::MsSql), |form| {
                form.child(field("Giriş", self.render_login_choice(cx)))
            })
            // "Bu oturum" ile girişte kullanıcı ve şifre yok.
            .when(
                self.form_kind() != Some(DbKind::MsSql) || self.login != SqlLogin::Integrated,
                |form| {
                    form.child(
                        div()
                            .flex()
                            .flex_row()
                            .gap_2()
                            .child(field("Kullanıcı", self.user_input.clone()).flex_1())
                            .child(field("Şifre", self.password_input.clone()).flex_1()),
                    )
                },
            )
            .child(self.render_certificates(cx))
            .child(self.render_ssh(cx))
            .into_any_element()
    }

    /// "Sertifikalar" anahtarı: kendi CA'sı ve istemci sertifikası (mTLS).
    fn render_certificates(&self, cx: &Context<Self>) -> impl IntoElement {
        let enabled = self.certs_enabled;
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .id("certs-toggle")
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.certs_enabled = !this.certs_enabled;
                        cx.notify();
                    }))
                    .child(
                        div()
                            .size(px(14.))
                            .rounded_sm()
                            .border_1()
                            .border_color(if enabled {
                                theme::accent()
                            } else {
                                theme::line_strong()
                            })
                            .when(enabled, |check| check.bg(theme::accent()))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_xs()
                            .text_color(theme::text_on_accent())
                            .when(enabled, |check| check.child("✓")),
                    )
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme::text_muted())
                            .child("Sertifikalar (kendi CA, istemci sertifikası)"),
                    ),
            )
            .when(enabled, |section| {
                section
                    .child(field("CA sertifikası (PEM)", self.ca_input.clone()))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap_2()
                            .child(
                                field("İstemci sertifikası (.p12)", self.identity_input.clone())
                                    .flex_1(),
                            )
                            .child(
                                field("Sertifika şifresi", self.identity_password_input.clone())
                                    .w(px(150.)),
                            ),
                    )
            })
    }

    /// "SSH tüneli" anahtarı ve açıkken alanları.
    fn render_ssh(&self, cx: &Context<Self>) -> impl IntoElement {
        let enabled = self.ssh_enabled;
        div()
            .flex()
            .flex_col()
            .gap_3()
            .pt_3()
            .border_t_1()
            .border_color(theme::line())
            .child(
                div()
                    .id("ssh-toggle")
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.ssh_enabled = !this.ssh_enabled;
                        cx.notify();
                    }))
                    .child(
                        div()
                            .size(px(14.))
                            .rounded_sm()
                            .border_1()
                            .border_color(if enabled {
                                theme::accent()
                            } else {
                                theme::line_strong()
                            })
                            .when(enabled, |check| check.bg(theme::accent()))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_xs()
                            .text_color(theme::text_on_accent())
                            .when(enabled, |check| check.child("✓")),
                    )
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme::text_muted())
                            .child("SSH tüneli üzerinden bağlan"),
                    ),
            )
            .when(enabled, |section| {
                section
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap_2()
                            .child(field("SSH sunucusu", self.ssh_host_input.clone()).flex_1())
                            .child(field("Port", self.ssh_port_input.clone()).w(px(90.))),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap_2()
                            .child(field("SSH kullanıcısı", self.ssh_user_input.clone()).flex_1())
                            .child(field("Anahtar dosyası", self.ssh_key_input.clone()).flex_1()),
                    )
                    .child(div().text_xs().text_color(theme::text_faint()).child(
                        "Sistemdeki ssh kullanılır: ~/.ssh/config, ssh-agent ve anahtarlar \
                                 geçerlidir. Şifreyle SSH girişi desteklenmez. Yukarıdaki sunucu \
                                 adresi, SSH sunucusunun gördüğü addır (örn. db.internal).",
                    ))
            })
    }

    fn render_kind_choice(&self, cx: &Context<Self>) -> AnyElement {
        let kinds = [
            (DbKind::Sqlite, "Bilgisayarındaki bir .db dosyası"),
            (DbKind::Postgres, "Sunucudaki bir PostgreSQL veritabanı"),
            (DbKind::MySql, "Sunucudaki bir MySQL veritabanı"),
            (DbKind::MsSql, "Microsoft SQL Server ya da Azure SQL"),
        ];
        div()
            .flex()
            .flex_col()
            .gap_2()
            .children(
                kinds
                    .into_iter()
                    .enumerate()
                    .map(|(ix, (kind, description))| {
                        div()
                            .id(("kind", ix))
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_3()
                            .px_3()
                            .py_2p5()
                            .rounded_lg()
                            .border_1()
                            .border_color(theme::line())
                            .bg(theme::bg_panel())
                            .child(
                                svg()
                                    .path(icon::for_kind(&kind))
                                    .size(px(20.))
                                    .flex_shrink_0()
                                    .text_color(theme::icon_database()),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(kind.to_string()),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(theme::text_muted())
                                            .child(description),
                                    ),
                            )
                            .cursor_pointer()
                            .hover(|style| {
                                style.bg(theme::hover()).border_color(theme::line_strong())
                            })
                            .on_click(cx.listener(move |this, _event, window, cx| {
                                this.step = Step::Form(kind.clone());
                                this.apply_defaults(&kind, cx);
                                // Form açılınca ilk kutuya odaklan, kullanıcı hemen yazabilsin.
                                this.name_input.focus_handle(cx).focus(window, cx);
                                cx.notify();
                            }))
                    }),
            )
            .into_any_element()
    }
}

/// Etiket + altında alan.
fn field(label: &'static str, input: impl IntoElement) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_1p5()
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::text_muted())
                .child(label),
        )
        .child(input)
}

/// İkincil buton: sade, zeminle uyumlu.
fn button(id: &'static str, label: &'static str) -> Stateful<Div> {
    styled_button(id, theme::bg_panel(), theme::hover())
        .border_1()
        .border_color(theme::line_strong())
        .child(label)
}

/// Ana eylem butonu (Kaydet gibi): amber, koyu yazı.
fn primary_button(id: &'static str, label: &'static str) -> Stateful<Div> {
    styled_button(id, theme::accent(), theme::accent_hover())
        .text_color(theme::text_on_accent())
        .font_weight(FontWeight::SEMIBOLD)
        .child(label)
}

/// Kare, yalnızca ikonlu buton (dosya seçici gibi).
fn icon_button(id: &'static str, icon_path: &'static str) -> Stateful<Div> {
    styled_button(id, theme::bg_panel(), theme::hover())
        .w(px(30.))
        .px_0()
        .justify_center()
        .border_1()
        .border_color(theme::line_strong())
        .child(
            svg()
                .path(icon_path)
                .size(px(15.))
                .text_color(theme::text_muted()),
        )
}

/// gpui bir elemana yalnızca BİR hover stili verilmesine izin verir; bu yüzden renkleri
/// parametre olarak alıp hover'ı tek yerde kuruyoruz.
fn styled_button(id: &'static str, bg: Rgba, hover_bg: Rgba) -> Stateful<Div> {
    div()
        .id(id)
        .h(px(30.))
        .px_4()
        .flex()
        .items_center()
        .rounded_md()
        .bg(bg)
        .cursor_pointer()
        .hover(move |style| style.bg(hover_bg))
}

impl Render for NewConnectionDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.focus_pending) {
            // Düzenlemede ilk alana, tür seçiminde pencerenin kendisine.
            if matches!(self.step, Step::Form(_)) {
                let focus = self.name_input.focus_handle(cx);
                window.focus(&focus, cx);
            } else {
                window.focus(&self.focus_handle, cx);
            }
        }
        let editing = self.editing.is_some();
        let title = match &self.step {
            Step::ChooseKind => "Yeni bağlantı".to_string(),
            Step::Form(kind) if editing => format!("{kind} bağlantısını düzenle"),
            Step::Form(kind) => format!("Yeni {kind} bağlantısı"),
        };

        let body = match &self.step {
            Step::ChooseKind => self.render_kind_choice(cx),
            Step::Form(DbKind::Sqlite) => self.render_sqlite_form(cx),
            Step::Form(DbKind::Postgres | DbKind::MySql | DbKind::MsSql) => {
                self.render_server_form(cx)
            }
        };

        let subtitle = match &self.step {
            Step::ChooseKind => "Hangi veritabanına bağlanmak istiyorsun?",
            Step::Form(_) if editing => "Değişiklikler kaydedilince bağlantı yeniden açılır.",
            Step::Form(DbKind::Postgres | DbKind::MySql | DbKind::MsSql) => {
                "Sunucu bilgilerini gir. Şifre macOS Keychain'de saklanır."
            }
            Step::Form(_) => "Bağlantıya bir ad ver ve veritabanı dosyasını seç.",
        };

        let in_form = matches!(self.step, Step::Form(_));
        let can_save = matches!(self.step, Step::Form(_));
        // Başlık, düğmeler ve kenar boşlukları; altta mesaj varsa ona da yer bırak.
        let has_message = self.error.is_some() || !matches!(self.test, TestState::Idle);
        let chrome = if has_message { 250. } else { 175. };
        let test_line = match &self.test {
            TestState::Idle => None,
            TestState::Running => Some(("Bağlanılıyor...".to_string(), theme::text_muted())),
            TestState::Succeeded(version) => {
                Some((format!("Bağlantı başarılı: {version}"), theme::success()))
            }
            TestState::Failed(error) => Some((error.clone(), theme::danger())),
        };

        div()
            .key_context("ConnectionDialog")
            .track_focus(&self.focus_handle)
            .on_action(
                cx.listener(|_this, _: &CloseDialog, _window, cx| cx.emit(DialogEvent::Cancelled)),
            )
            .w(px(460.))
            .flex()
            .flex_col()
            .gap_5()
            .p_5()
            .bg(theme::bg_raised())
            .border_1()
            .border_color(theme::line_strong())
            .rounded_lg()
            .shadow_lg()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_1()
                            // Formdayken başlığın solunda: veritabanı seçimine geri dön.
                            .when(in_form && !editing, |header| {
                                header.child(
                                    div()
                                        .id("back")
                                        .size(px(24.))
                                        .ml(px(-6.))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .rounded_md()
                                        .cursor_pointer()
                                        .hover(|style| style.bg(theme::hover()))
                                        .tooltip(crate::tooltip::text_tooltip(
                                            "Veritabanı seçimine dön",
                                        ))
                                        .on_click(cx.listener(|this, _event, _window, cx| {
                                            this.step = Step::ChooseKind;
                                            this.error = None;
                                            this.test = TestState::Idle;
                                            cx.notify();
                                        }))
                                        .child(
                                            svg()
                                                .path(icon::CHEVRON_LEFT)
                                                .size(px(15.))
                                                .text_color(theme::text_muted()),
                                        ),
                                )
                            })
                            .child(
                                div()
                                    .text_size(px(16.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(title),
                            ),
                    )
                    .child(div().text_color(theme::text_muted()).child(subtitle)),
            )
            // Form pencereden uzunsa yalnızca bu kısım kayar; başlık ve düğmeler görünür kalır.
            .child(
                div()
                    .id("dialog-body")
                    .max_h((window.viewport_size().height - px(chrome)).max(px(160.)))
                    .overflow_y_scroll()
                    .child(body),
            )
            .when_some(self.error.clone(), |dialog, error| {
                dialog.child(div().text_xs().text_color(theme::danger()).child(error))
            })
            .when_some(test_line, |dialog, (text, color)| {
                dialog.child(div().text_xs().text_color(color).child(text))
            })
            .child(
                div()
                    .flex()
                    .flex_row()
                    .justify_end()
                    .gap_2()
                    .when(can_save, |footer| {
                        footer
                            .child(button("test", "Bağlantıyı test et").on_click(
                                cx.listener(|this, _event, _window, cx| this.test_connection(cx)),
                            ))
                            .child(div().flex_1())
                    })
                    .child(button("cancel", "İptal").on_click(cx.listener(
                        |_this, _event, _window, cx| {
                            cx.emit(DialogEvent::Cancelled);
                        },
                    )))
                    .when(can_save, |footer| {
                        footer.child(primary_button("save", "Kaydet").on_click(cx.listener(
                            |this, _event, _window, cx| {
                                this.submit(cx);
                            },
                        )))
                    }),
            )
    }
}
