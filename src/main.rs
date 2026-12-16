mod app_info;
mod assets;
mod badge;
mod code_editor;
mod completion;
mod connection;
mod copy_button;
mod data_grid;
mod db;
mod export;
mod new_connection_dialog;
mod palette;
mod query_tab;
mod secrets;
mod selectable_text;
mod settings;
mod settings_view;
mod sidebar;
mod splitter;
mod sql_file;
mod storage;
mod table_tab;
mod text_edit;
mod text_input;
mod theme;
mod tooltip;
mod value_editor;

use std::collections::HashMap;

use new_connection_dialog::{DialogEvent, NewConnectionDialog};
use palette::{Palette, PaletteEvent};
use sidebar::Sidebar;
use sql_file::SqlFile;

use app_info::{APP_ID, APP_NAME, APP_VERSION};
use gpui::{
    AnyElement, App, Bounds, Context, Entity, Focusable, FontWeight, KeyBinding, Menu, MenuItem,
    PromptLevel, Subscription, TitlebarOptions, Window, WindowBounds, WindowOptions, actions, div,
    prelude::*, px, size, svg,
};
use gpui_platform::application;

use crate::{
    connection::ConnectionConfig,
    query_tab::{QueryTab, QueryTabEvent},
    sidebar::SidebarEvent,
    storage::{SavedTab, Session},
    table_tab::{TableTab, TableTabEvent},
};

actions!(
    relink,
    [
        Quit,
        Hide,
        HideOthers,
        Minimize,
        NewConnection,
        NewQuery,
        CloseTab,
        NextTab,
        PreviousTab,
        Refresh,
        ToggleSidebar,
        FocusFilter,
        GoToTab1,
        GoToTab2,
        GoToTab3,
        GoToTab4,
        GoToTab5,
        GoToTab6,
        GoToTab7,
        GoToTab8,
        GoToTab9,
        OpenSettings,
        OpenPalette,
        OpenFile,
        SaveFile,
        SaveFileAs,
    ]
);

/// Uygulama genelindeki kısayollar ve macOS menü çubuğu. Menüdeki bir öğe, aynı eylemin
/// kısayolunu yanında kendiliğinden gösterir.
fn install_menus_and_keys(cx: &mut App) {
    cx.on_action(|_: &Quit, cx| cx.quit());
    cx.on_action(|_: &Hide, cx| cx.hide());
    cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
    cx.bind_keys([
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new("cmd-,", OpenSettings, None),
        KeyBinding::new("cmd-h", Hide, None),
        KeyBinding::new("alt-cmd-h", HideOthers, None),
        KeyBinding::new("cmd-m", Minimize, None),
        KeyBinding::new("cmd-n", NewConnection, None),
        KeyBinding::new("cmd-t", NewQuery, None),
        KeyBinding::new("cmd-w", CloseTab, None),
        KeyBinding::new("ctrl-tab", NextTab, None),
        KeyBinding::new("ctrl-shift-tab", PreviousTab, None),
        KeyBinding::new("cmd-shift-]", NextTab, None),
        KeyBinding::new("cmd-shift-[", PreviousTab, None),
        KeyBinding::new("cmd-r", Refresh, None),
        KeyBinding::new("cmd-p", OpenPalette, None),
        KeyBinding::new("cmd-o", OpenFile, None),
        KeyBinding::new("cmd-s", SaveFile, None),
        KeyBinding::new("cmd-shift-s", SaveFileAs, None),
        KeyBinding::new("cmd-b", ToggleSidebar, None),
        KeyBinding::new("cmd-f", FocusFilter, None),
        KeyBinding::new("cmd-1", GoToTab1, None),
        KeyBinding::new("cmd-2", GoToTab2, None),
        KeyBinding::new("cmd-3", GoToTab3, None),
        KeyBinding::new("cmd-4", GoToTab4, None),
        KeyBinding::new("cmd-5", GoToTab5, None),
        KeyBinding::new("cmd-6", GoToTab6, None),
        KeyBinding::new("cmd-7", GoToTab7, None),
        KeyBinding::new("cmd-8", GoToTab8, None),
        KeyBinding::new("cmd-9", GoToTab9, None),
    ]);
    cx.set_menus([
        Menu::new(APP_NAME).items([
            MenuItem::action("Ayarlar…", OpenSettings),
            MenuItem::separator(),
            MenuItem::action(format!("{APP_NAME}'i gizle"), Hide),
            MenuItem::action("Diğerlerini gizle", HideOthers),
            MenuItem::separator(),
            MenuItem::action(format!("{APP_NAME}'ten çık"), Quit),
        ]),
        Menu::new("Dosya").items([
            MenuItem::action("Yeni bağlantı…", NewConnection),
            MenuItem::action("Yeni SQL editörü", NewQuery),
            MenuItem::separator(),
            MenuItem::action("SQL dosyası aç…", OpenFile),
            MenuItem::action("Kaydet", SaveFile),
            MenuItem::action("Farklı kaydet…", SaveFileAs),
            MenuItem::separator(),
            MenuItem::action("Sekmeyi kapat", CloseTab),
        ]),
        Menu::new("Görünüm").items([
            MenuItem::action("Ara ve git…", OpenPalette),
            MenuItem::action("Yenile / çalıştır", Refresh),
            MenuItem::action("Filtreye git", FocusFilter),
            MenuItem::separator(),
            MenuItem::action("Kenar çubuğunu göster/gizle", ToggleSidebar),
        ]),
        Menu::new("Pencere").items([
            MenuItem::action("Küçült", Minimize),
            MenuItem::separator(),
            MenuItem::action("Sonraki sekme", NextTab),
            MenuItem::action("Önceki sekme", PreviousTab),
        ]),
    ]);
}

/// ⌘P kutusundaki komutlar: ad, kısayol, eylem.
fn palette_commands() -> Vec<(&'static str, &'static str, Box<dyn gpui::Action>)> {
    vec![
        ("Yeni SQL editörü", "⌘T", Box::new(NewQuery)),
        ("Yeni bağlantı", "⌘N", Box::new(NewConnection)),
        ("SQL dosyası aç", "⌘O", Box::new(OpenFile)),
        ("SQL dosyasını kaydet", "⌘S", Box::new(SaveFile)),
        ("SQL dosyasını farklı kaydet", "⇧⌘S", Box::new(SaveFileAs)),
        ("Yenile / çalıştır", "⌘R", Box::new(Refresh)),
        ("Tümünü çalıştır", "⇧⌘↵", Box::new(query_tab::RunAll)),
        ("Sorgu geçmişi", "⌘Y", Box::new(query_tab::ToggleHistory)),
        ("Filtreye git / bul", "⌘F", Box::new(FocusFilter)),
        (
            "Yorum satırı yap / kaldır",
            "⌘/",
            Box::new(code_editor::ToggleComment),
        ),
        ("Sekmeyi kapat", "⌘W", Box::new(CloseTab)),
        ("Sonraki sekme", "⌃⇥", Box::new(NextTab)),
        ("Önceki sekme", "⌃⇧⇥", Box::new(PreviousTab)),
        ("Kenar çubuğunu göster/gizle", "⌘B", Box::new(ToggleSidebar)),
        ("Ayarlar", "⌘,", Box::new(OpenSettings)),
    ]
}

/// Bir bağlantının tabloları ve görünümleri: (şema, ad, görünüm mü).
type ObjectList = Vec<(String, String, bool)>;

/// Kenar çubuğu ayırıcısı sürükleniyor (gpui sürükleme etiketi).
#[derive(Clone)]
struct SidebarDrag;

/// Sekmenin içeriği: bir tablonun verisi ya da bir SQL editörü.
enum TabKind {
    Table(Entity<TableTab>),
    Query(Entity<QueryTab>),
    Settings(Entity<settings_view::SettingsView>),
}

/// İçerik tarafındaki bir sekme.
struct Tab {
    /// Sekmenin kendi kimliği; yükleme bitince sekmeyi bununla buluruz.
    id: usize,
    connection_id: usize,
    /// Tablo sekmesinde tablonun adı, sorgu sekmesinde "SQL 1" gibi.
    title: String,
    kind: TabKind,
    /// Bağlantının ortamı: sekmenin üstünde renkli şerit.
    environment: connection::Environment,
}

/// Adı gösterirken yazmaya gerek olmayan şema.
fn is_default_schema(schema: &str) -> bool {
    matches!(schema, "public" | "main" | "dbo")
}

/// Ana pencerenin kök görünümü: solda sidebar, sağda sekmeler.
struct RootView {
    sidebar: Entity<Sidebar>,
    _subscriptions: Vec<Subscription>,
    tabs: Vec<Tab>,
    /// Görünen sekmenin `tabs` içindeki sırası.
    active_tab: Option<usize>,
    next_tab_id: usize,
    /// Sorgu sekmelerine "SQL 1", "SQL 2"... diye ad vermek için.
    next_query_number: usize,
    dialog: Option<Entity<NewConnectionDialog>>,
    dialog_subscription: Option<Subscription>,
    /// ⌘P kutusu: görünüm, aboneliği ve açılmadan önce odakta olan yer.
    palette: Option<(Entity<Palette>, Subscription, Option<gpui::FocusHandle>)>,
    /// ⌘P'nin son okuduğu tablolar, bağlantıya göre. Kutu bunlarla hemen dolar; her açılışta
    /// arka planda tazelenir.
    palette_objects: HashMap<usize, ObjectList>,
    palette_tasks: HashMap<usize, gpui::Task<()>>,
    sidebar_visible: bool,
    /// Kenar çubuğunun genişliği (sürüklenerek değişir) ve sürükleniyor mu.
    sidebar_width: f32,
    resizing_sidebar: bool,
    /// Kökün odağı: hiçbir şey odakta değilken menü ve kısayol eylemleri buraya gelsin.
    /// (gpui, eylemi dinleyen biri odak yolunda değilse menü öğesini devre dışı gösterir.)
    focus_handle: gpui::FocusHandle,
    /// En son diske yazılan oturum: değişmediyse tekrar yazılmaz.
    saved_session: Session,
    /// Pencerenin son bilinen yeri (çıkışta kaydetmek için; o an pencere elde olmayabilir).
    window_bounds: Option<(f32, f32, f32, f32)>,
    _save_task: gpui::Task<()>,
}

impl RootView {
    fn new(session: Session, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let sidebar = cx.new(Sidebar::new);
        // `subscribe_in`: olay işleyicisine `window` da gelir (editöre odaklanmak için gerekli).
        let subscription = cx.subscribe_in(
            &sidebar,
            window,
            |this, _sidebar, event, window, cx| match event {
                SidebarEvent::QueryEditorRequested { id, config } => {
                    this.open_query(*id, config.clone(), window, cx)
                }
                SidebarEvent::AddConnectionRequested => this.open_dialog(None, cx),
                SidebarEvent::SettingsRequested => this.open_settings(cx),
                SidebarEvent::EditConnectionRequested { id, config } => {
                    this.open_dialog(Some((*id, config.clone())), cx)
                }
                SidebarEvent::ConnectionRemoved { id } => this.close_connection_tabs(*id, cx),
                SidebarEvent::DefinitionRequested {
                    connection_id,
                    config,
                    schema,
                    name,
                    kind,
                } => this.open_definition(
                    *connection_id,
                    config.clone(),
                    schema.clone(),
                    name.clone(),
                    *kind,
                    window,
                    cx,
                ),
                SidebarEvent::TableSelected {
                    connection_id,
                    config,
                    schema,
                    table,
                } => this.open_table(
                    *connection_id,
                    config.clone(),
                    schema.clone(),
                    table.clone(),
                    cx,
                ),
            },
        );
        Self {
            sidebar,
            _subscriptions: vec![subscription],
            tabs: Vec::new(),
            active_tab: None,
            next_tab_id: 0,
            next_query_number: 1,
            dialog: None,
            dialog_subscription: None,
            palette: None,
            palette_objects: HashMap::new(),
            palette_tasks: HashMap::new(),
            sidebar_visible: session.sidebar_visible,
            sidebar_width: session.sidebar_width.unwrap_or(290.),
            resizing_sidebar: false,
            focus_handle: cx.focus_handle(),
            saved_session: session.clone(),
            window_bounds: session.window,
            _save_task: Self::start_autosave(window, cx),
        }
        .restored(session, window, cx)
    }

    // ---- Oturum: açık sekmeleri hatırlamak ----

    /// Önceki oturumdaki sekmeleri yeniden açar. Bağlantısı silinmiş sekmeler atlanır.
    fn restored(mut self, session: Session, window: &mut Window, cx: &mut Context<Self>) -> Self {
        for tab in session.tabs {
            match tab {
                SavedTab::Table {
                    connection,
                    schema,
                    table,
                } => {
                    if let Some((id, config)) = self.sidebar.read(cx).connection_by_uid(&connection)
                    {
                        self.open_table(id, config, schema, table, cx);
                    }
                }
                SavedTab::Query {
                    connection,
                    title,
                    text,
                    file,
                } => {
                    if let Some((id, config)) = self.sidebar.read(cx).connection_by_uid(&connection)
                    {
                        self.open_query(id, config, window, cx);
                        if let Some(tab) = self.tabs.last_mut() {
                            if let Some(number) = title
                                .strip_prefix("SQL ")
                                .and_then(|n| n.parse::<usize>().ok())
                            {
                                self.next_query_number = self.next_query_number.max(number + 1);
                            }
                            tab.title = title;
                            if let TabKind::Query(view) = &tab.kind {
                                view.update(cx, |view, cx| {
                                    view.restore_text(&text, cx);
                                    view.set_file(
                                        file.map(|path| SqlFile::restore(path, &text)),
                                        cx,
                                    );
                                });
                            }
                        }
                    }
                }
            }
        }
        self.active_tab = session
            .active
            .filter(|ix| *ix < self.tabs.len())
            .or(self.tabs.len().checked_sub(1));
        self
    }

    /// Şu anki oturum: sekmeler, görünen sekme, kenar çubuğu, pencere.
    fn current_session(&self, cx: &App) -> Session {
        let tabs = self
            .tabs
            .iter()
            .filter_map(|tab| match &tab.kind {
                TabKind::Table(view) => {
                    let view = view.read(cx);
                    Some(SavedTab::Table {
                        connection: view.config().uid.clone(),
                        schema: view.schema().to_string(),
                        table: view.table().to_string(),
                    })
                }
                TabKind::Query(view) => Some(SavedTab::Query {
                    connection: view.read(cx).config().uid.clone(),
                    title: tab.title.clone(),
                    text: view.read(cx).editor_text(cx),
                    file: view.read(cx).file().map(|file| file.path.clone()),
                }),
                // Ayarlar sekmesi oturuma yazılmaz.
                TabKind::Settings(_) => None,
            })
            .collect();
        Session {
            tabs,
            active: self.active_tab,
            window: self.window_bounds,
            sidebar_visible: self.sidebar_visible,
            sidebar_width: Some(self.sidebar_width),
        }
    }

    /// Oturum değiştiyse diske yazar (arka planda).
    fn save_session(&mut self, cx: &mut Context<Self>) {
        let session = self.current_session(cx);
        if session == self.saved_session {
            return;
        }
        self.saved_session = session.clone();
        cx.background_spawn(async move {
            if let Err(error) = storage::save_session(&session) {
                log::warn!("oturum kaydedilemedi: {error}");
            }
        })
        .detach();
    }

    /// İki saniyede bir oturumu kaydeder (değiştiyse). Ayrıca çıkışta son hali yazılır.
    fn start_autosave(window: &mut Window, cx: &mut Context<Self>) -> gpui::Task<()> {
        cx.on_app_quit(|this, cx| {
            let session = this.current_session(cx);
            async move {
                if let Err(error) = storage::save_session(&session) {
                    log::warn!("oturum kaydedilemedi: {error}");
                }
            }
        })
        .detach();
        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(2))
                    .await;
                let alive = this
                    .update_in(cx, |this, window, cx| {
                        let bounds = window.bounds();
                        this.window_bounds = Some((
                            f32::from(bounds.origin.x),
                            f32::from(bounds.origin.y),
                            f32::from(bounds.size.width),
                            f32::from(bounds.size.height),
                        ));
                        this.save_session(cx);
                    })
                    .is_ok();
                if !alive {
                    break;
                }
            }
        })
    }

    // ---- Menü ve kısayol eylemleri ----

    /// Ayarlar sekmesini açar (zaten açıksa ona geçer).
    fn open_settings(&mut self, cx: &mut Context<Self>) {
        if let Some(ix) = self
            .tabs
            .iter()
            .position(|tab| matches!(tab.kind, TabKind::Settings(_)))
        {
            self.active_tab = Some(ix);
        } else {
            let id = self.next_tab_id;
            self.next_tab_id += 1;
            self.tabs.push(Tab {
                id,
                connection_id: usize::MAX,
                title: "Ayarlar".into(),
                kind: TabKind::Settings(cx.new(|_| settings_view::SettingsView)),
                environment: connection::Environment::None,
            });
            self.active_tab = Some(self.tabs.len() - 1);
        }
        cx.notify();
    }

    fn new_connection(&mut self, _: &NewConnection, _: &mut Window, cx: &mut Context<Self>) {
        self.open_dialog(None, cx);
    }

    /// Yeni bir SQL sekmesi hangi bağlantıda açılsın: görünen sekmeninki, yoksa ağaçta seçili
    /// (ya da ilk) bağlantı.
    fn connection_for_new_tab(&self, cx: &App) -> Option<(usize, ConnectionConfig)> {
        self.active_tab
            .and_then(|ix| self.tabs.get(ix))
            .and_then(|tab| {
                let config = match &tab.kind {
                    TabKind::Table(view) => view.read(cx).config().clone(),
                    TabKind::Query(view) => view.read(cx).config().clone(),
                    TabKind::Settings(_) => return None,
                };
                Some((tab.connection_id, config))
            })
            .or_else(|| self.sidebar.read(cx).current_connection())
    }

    /// ⌘T: görünen sekmenin bağlantısında, yoksa ağaçta seçili (ya da ilk) bağlantıda.
    fn new_query(&mut self, _: &NewQuery, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((id, config)) = self.connection_for_new_tab(cx) {
            self.open_query(id, config, window, cx);
        }
    }

    // ---- .sql dosyaları ----

    fn show_file_error(title: &str, detail: &str, window: &mut Window, cx: &mut Context<Self>) {
        let answer = window.prompt(PromptLevel::Critical, title, Some(detail), &["Tamam"], cx);
        cx.background_spawn(async move { answer.await.ok() })
            .detach();
    }

    /// ⌘O: seçilen dosyaları yeni SQL sekmelerinde açar.
    fn open_file(&mut self, _: &OpenFile, window: &mut Window, cx: &mut Context<Self>) {
        let Some((connection_id, config)) = self.connection_for_new_tab(cx) else {
            return Self::show_file_error(
                "Önce bir bağlantı ekleyin",
                "SQL dosyası bir bağlantının sekmesinde açılır.",
                window,
                cx,
            );
        };
        let paths = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Aç".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else {
                return;
            };
            for path in paths {
                let read_path = path.clone();
                let file = cx
                    .background_spawn(async move { SqlFile::open(&read_path) })
                    .await;
                this.update_in(cx, |this, window, cx| {
                    this.show_file(connection_id, config.clone(), &path, file, window, cx)
                })
                .ok();
            }
        })
        .detach();
    }

    fn show_file(
        &mut self,
        connection_id: usize,
        config: ConnectionConfig,
        path: &std::path::Path,
        file: Result<SqlFile, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Zaten açıksa ona geç: aynı dosyanın iki kopyası birbirini ezerdi.
        let open = self.tabs.iter().position(|tab| {
            matches!(&tab.kind, TabKind::Query(view)
                if view.read(cx).file().is_some_and(|file| file.path == path))
        });
        if let Some(ix) = open {
            return self.go_to_tab(ix, cx);
        }
        match file {
            Ok(file) => {
                self.open_query(connection_id, config, window, cx);
                // Adı dosyadan geliyor; "SQL N" sayısı boşuna artmasın.
                self.next_query_number -= 1;
                if let Some(tab) = self.tabs.last_mut() {
                    tab.title = file.name();
                    if let TabKind::Query(view) = &tab.kind {
                        view.update(cx, |view, cx| {
                            view.restore_text(file.saved_text(), cx);
                            view.set_file(Some(file), cx);
                        });
                    }
                }
            }
            Err(error) => {
                let title = format!("{} açılamadı", path.display());
                Self::show_file_error(&title, &error, window, cx);
            }
        }
    }

    fn save_active_file(&mut self, choose_path: bool, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(tab) = self.active_tab.and_then(|ix| self.tabs.get(ix)) {
            self.save_file(tab.id, choose_path, false, window, cx);
        }
    }

    /// Sekmedeki SQL'i dosyasına yazar; dosyası yoksa (ya da `choose_path`) yer sorar.
    /// `then_close`: yazılabildiyse sekmeyi kapat.
    fn save_file(
        &mut self,
        tab_id: usize,
        choose_path: bool,
        then_close: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.tabs.iter().find(|tab| tab.id == tab_id) else {
            return;
        };
        let TabKind::Query(view) = &tab.kind else {
            return;
        };
        let view = view.clone();
        let file = view.read(cx).file().cloned();
        let chosen = (choose_path || file.is_none()).then(|| {
            let directory = file
                .as_ref()
                .and_then(|file| file.path.parent().map(|dir| dir.to_path_buf()))
                .or_else(|| {
                    let home = std::env::var_os("HOME").map(std::path::PathBuf::from)?;
                    Some(home.join("Documents"))
                })
                .filter(|dir| dir.is_dir())
                .unwrap_or_else(|| "/".into());
            let name = match &file {
                Some(file) => file.name(),
                None => format!("{}.sql", tab.title),
            };
            cx.prompt_for_new_path(&directory, Some(&name))
        });
        cx.spawn_in(window, async move |this, cx| {
            let mut file = match (chosen, file) {
                // Üzerine yazmayı kaydetme penceresi zaten sordu.
                (Some(chosen), _) => {
                    let Ok(Ok(Some(mut path))) = chosen.await else {
                        return;
                    };
                    // Uzantısı silinmişse ekle; ama o adda bir dosya varsa ezme.
                    if path.extension().is_none() {
                        let named = path.with_extension("sql");
                        if !named.exists() {
                            path = named;
                        }
                    }
                    SqlFile::new(path)
                }
                (None, Some(file)) => {
                    if file.changed_on_disk() {
                        let answer = this.update_in(cx, |_, window, cx| {
                            window.prompt(
                                PromptLevel::Warning,
                                &format!("{} diskte farklı", file.name()),
                                Some(
                                    "Dosya başka bir yerde değişmiş olabilir. Kaydederseniz \
                                     diskteki hali kaybolur.",
                                ),
                                &["Üzerine yaz", "Vazgeç"],
                                cx,
                            )
                        });
                        let Ok(answer) = answer else { return };
                        if answer.await != Ok(0) {
                            return;
                        }
                    }
                    file
                }
                (None, None) => return,
            };
            this.update_in(cx, |this, window, cx| {
                let text = view.read(cx).editor_text(cx);
                if let Err(error) = file.write(&text) {
                    return Self::show_file_error("Dosya kaydedilemedi", &error, window, cx);
                }
                let title = file.name();
                view.update(cx, |view, cx| view.set_file(Some(file), cx));
                // Bu arada sekmelerin sırası değişmiş olabilir: kimlikle bul.
                if let Some(ix) = this.tabs.iter().position(|tab| tab.id == tab_id) {
                    this.tabs[ix].title = title;
                    if then_close {
                        this.request_close_tab(ix, window, cx);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn close_active_tab(&mut self, _: &CloseTab, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(ix) = self.active_tab {
            self.request_close_tab(ix, window, cx);
        }
    }

    fn cycle_tab(&mut self, delta: isize, cx: &mut Context<Self>) {
        if let Some(active) = self.active_tab {
            let len = self.tabs.len() as isize;
            self.active_tab = Some((active as isize + delta).rem_euclid(len) as usize);
            cx.notify();
        }
    }

    fn go_to_tab(&mut self, ix: usize, cx: &mut Context<Self>) {
        if ix < self.tabs.len() {
            self.active_tab = Some(ix);
            cx.notify();
        }
    }

    /// ⌘R: tablo sekmesinde veriyi yeniden yükle, SQL sekmesinde çalıştır.
    fn refresh(&mut self, _: &Refresh, _: &mut Window, cx: &mut Context<Self>) {
        match self
            .active_tab
            .and_then(|ix| self.tabs.get(ix))
            .map(|tab| &tab.kind)
        {
            Some(TabKind::Table(view)) => view.update(cx, |view, cx| view.load(cx)),
            Some(TabKind::Query(view)) => view.update(cx, |view, cx| view.run(cx)),
            Some(TabKind::Settings(_)) | None => {}
        }
    }

    fn focus_filter(&mut self, _: &FocusFilter, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(TabKind::Table(view)) = self
            .active_tab
            .and_then(|ix| self.tabs.get(ix))
            .map(|t| &t.kind)
        {
            view.update(cx, |view, cx| view.focus_filter(window, cx));
        }
        // SQL sekmesinde odak sonuçlardayken de editörün arama çubuğu açılsın.
        if let Some(TabKind::Query(view)) = self
            .active_tab
            .and_then(|ix| self.tabs.get(ix))
            .map(|t| &t.kind)
        {
            view.update(cx, |view, cx| view.open_find(window, cx));
        }
    }

    /// `editing` doluysa var olan bağlantıyı düzenleme modunda, boşsa yeni bağlantı için açar.
    fn open_dialog(&mut self, editing: Option<(usize, ConnectionConfig)>, cx: &mut Context<Self>) {
        let dialog = cx.new(|cx| match editing {
            Some((id, config)) => NewConnectionDialog::edit(id, &config, cx),
            None => NewConnectionDialog::new(cx),
        });
        let subscription = cx.subscribe(&dialog, |this, _dialog, event, cx| match event {
            DialogEvent::Cancelled => this.close_dialog(cx),
            DialogEvent::Created(config) => {
                let config = config.clone();
                this.sidebar
                    .update(cx, |sidebar, cx| sidebar.add_connection(config, cx));
                this.close_dialog(cx);
            }
            DialogEvent::Updated { id, config } => {
                let (id, config) = (*id, config.clone());
                this.sidebar
                    .update(cx, |sidebar, cx| sidebar.update_connection(id, config, cx));
                // Açık sekmeler eski ayara göre yüklendi; kapat.
                this.close_connection_tabs(id, cx);
                this.close_dialog(cx);
            }
        });
        self.dialog = Some(dialog);
        self.dialog_subscription = Some(subscription);
        cx.notify();
    }

    fn close_dialog(&mut self, cx: &mut Context<Self>) {
        self.dialog = None;
        self.dialog_subscription = None;
        cx.notify();
    }

    // ---- ⌘P ----

    fn toggle_palette(&mut self, _: &OpenPalette, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette.is_some() {
            return self.close_palette(window, cx);
        }
        if self.dialog.is_some() {
            return;
        }
        // Yalnızca zaten kullanılan bağlantılar: kapalı birine (belki PROD) kendiliğinden
        // bağlanmayız.
        let open: Vec<(usize, ConnectionConfig)> = {
            let sidebar = self.sidebar.read(cx);
            sidebar
                .connections()
                .into_iter()
                .filter(|(id, _)| {
                    sidebar.is_open(*id) || self.tabs.iter().any(|tab| tab.connection_id == *id)
                })
                .collect()
        };
        for (id, config) in open {
            self.load_palette_objects(id, config, cx);
        }
        let entries = self.palette_entries(cx);
        let loading = !self.palette_tasks.is_empty();
        let palette = cx.new(|cx| Palette::new(entries, loading, cx));
        let subscription = cx.subscribe_in(&palette, window, |this, _, event, window, cx| {
            this.close_palette(window, cx);
            if let PaletteEvent::Confirm(target) = event {
                this.open_palette_target(target.clone(), window, cx);
            }
        });
        let previous_focus = window.focused(cx);
        palette.focus_handle(cx).focus(window, cx);
        self.palette = Some((palette, subscription, previous_focus));
        cx.notify();
    }

    fn close_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((_, _, previous_focus)) = self.palette.take() {
            let focus = previous_focus.unwrap_or_else(|| self.focus_handle.clone());
            window.focus(&focus, cx);
            cx.notify();
        }
    }

    fn open_palette_target(
        &mut self,
        target: palette::Target,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match target {
            palette::Target::Object {
                connection_id,
                schema,
                name,
                ..
            } => {
                let config = self
                    .sidebar
                    .read(cx)
                    .connections()
                    .into_iter()
                    .find(|(id, _)| *id == connection_id);
                if let Some((_, config)) = config {
                    self.open_table(connection_id, config, schema, name, cx);
                }
            }
            palette::Target::Tab { id, .. } => {
                if let Some(ix) = self.tabs.iter().position(|tab| tab.id == id) {
                    self.go_to_tab(ix, cx);
                }
            }
            // Odak az önce eski yerine döndü: komut, kısayoluna basılmış gibi çalışır.
            palette::Target::Command(action) => window.dispatch_action(action, cx),
        }
    }

    /// Bağlantının tablolarını ve görünümlerini arka planda okur; kutu açıksa listeyi tazeler.
    fn load_palette_objects(
        &mut self,
        id: usize,
        config: ConnectionConfig,
        cx: &mut Context<Self>,
    ) {
        let pool = db::pool::Pool::global(cx);
        let task = cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    pool.run(id, &config, |driver| {
                        let mut objects = ObjectList::new();
                        for schema in driver.list_schemas()? {
                            for (kind, view) in
                                [(db::ObjectKind::Table, false), (db::ObjectKind::View, true)]
                            {
                                for name in driver.list_objects(&schema, kind)? {
                                    objects.push((schema.clone(), name, view));
                                }
                            }
                        }
                        Ok(objects)
                    })
                })
                .await;
            this.update(cx, |this, cx| {
                this.palette_tasks.remove(&id);
                match result {
                    Ok(objects) => {
                        this.palette_objects.insert(id, objects);
                    }
                    Err(error) => log::warn!("⌘P için tablolar okunamadı: {error}"),
                }
                if let Some((palette, ..)) = &this.palette {
                    let palette = palette.clone();
                    let entries = this.palette_entries(cx);
                    let loading = !this.palette_tasks.is_empty();
                    palette.update(cx, |palette, cx| palette.set_entries(entries, loading, cx));
                }
            })
            .ok();
        });
        self.palette_tasks.insert(id, task);
    }

    fn palette_entries(&self, cx: &App) -> Vec<palette::Entry> {
        let mut entries = Vec::new();
        // Sekmeler: görünen en sonda, çünkü ona gitmek istenmez.
        let active = self.active_tab.unwrap_or(0);
        let order = (active + 1..self.tabs.len()).chain(0..self.tabs.len().min(active + 1));
        for tab in order.filter_map(|ix| self.tabs.get(ix)) {
            let (icon, object, config) = match &tab.kind {
                TabKind::Table(view) => {
                    let view = view.read(cx);
                    let object = (
                        tab.connection_id,
                        view.schema().to_string(),
                        view.table().to_string(),
                    );
                    let config = view.config().clone();
                    (assets::icon::TABLE, Some(object), Some(config))
                }
                TabKind::Query(view) => (
                    assets::icon::QUERY,
                    None,
                    Some(view.read(cx).config().clone()),
                ),
                TabKind::Settings(_) => (assets::icon::SETTINGS, None, None),
            };
            entries.push(palette::Entry {
                title: tab.title.clone(),
                detail: config.as_ref().map(|c| c.name.clone()).unwrap_or_default(),
                config,
                target: palette::Target::Tab {
                    id: tab.id,
                    icon,
                    object,
                },
            });
        }
        for (id, config) in self.sidebar.read(cx).connections() {
            for (schema, name, view) in self.palette_objects.get(&id).into_iter().flatten() {
                let detail = if is_default_schema(schema) {
                    config.name.clone()
                } else {
                    format!("{} · {schema}", config.name)
                };
                entries.push(palette::Entry {
                    title: name.clone(),
                    detail,
                    config: Some(config.clone()),
                    target: palette::Target::Object {
                        connection_id: id,
                        schema: schema.clone(),
                        name: name.clone(),
                        view: *view,
                    },
                });
            }
        }
        entries.extend(
            palette_commands()
                .into_iter()
                .map(|(title, shortcut, action)| palette::Entry {
                    title: title.into(),
                    detail: shortcut.into(),
                    config: None,
                    target: palette::Target::Command(action),
                }),
        );
        entries
    }

    // ---- Sekmeler ----

    /// Tablo zaten bir sekmede açıksa ona geçer; değilse yeni sekme açıp veriyi yükler.
    fn open_table(
        &mut self,
        connection_id: usize,
        config: ConnectionConfig,
        schema: String,
        table: String,
        cx: &mut Context<Self>,
    ) {
        if let Some(ix) = self.tabs.iter().position(|tab| {
            matches!(&tab.kind, TabKind::Table(view)
                if view.read(cx).is_table(connection_id, &schema, &table))
        }) {
            self.active_tab = Some(ix);
            cx.notify();
            return;
        }
        self.add_table_tab(connection_id, config, schema, table, String::new(), cx);
    }

    /// Yabancı anahtarın gösterdiği satırı açar. Hedef tablo açıksa onun filtresi değişir;
    /// tablo kendine bağlıysa (`parent_id`) yeni sekme açılır ki bakılan yer kaybolmasın.
    #[allow(clippy::too_many_arguments)]
    fn open_related(
        &mut self,
        source: &Entity<TableTab>,
        connection_id: usize,
        config: ConnectionConfig,
        schema: String,
        table: String,
        filter: String,
        cx: &mut Context<Self>,
    ) {
        let open = self
            .tabs
            .iter()
            .enumerate()
            .find_map(|(ix, tab)| match &tab.kind {
                TabKind::Table(view)
                    if view != source && view.read(cx).is_table(connection_id, &schema, &table) =>
                {
                    Some((ix, view.clone()))
                }
                _ => None,
            });
        if let Some((ix, view)) = open {
            view.update(cx, |view, cx| view.show_filtered(filter, cx));
            self.go_to_tab(ix, cx);
        } else {
            self.add_table_tab(connection_id, config, schema, table, filter, cx);
        }
    }

    fn add_table_tab(
        &mut self,
        connection_id: usize,
        config: ConnectionConfig,
        schema: String,
        table: String,
        filter: String,
        cx: &mut Context<Self>,
    ) {
        // Varsayılan şemadaki tablolar yalın adla, diğerleri `şema.tablo` olarak görünür.
        let title = if is_default_schema(&schema) {
            table.clone()
        } else {
            format!("{schema}.{table}")
        };
        let environment = config.environment;
        let related_config = config.clone();
        let view = cx.new(|cx| TableTab::new(connection_id, config, schema, table, filter, cx));
        cx.subscribe(&view, move |this, view, event, cx| match event {
            TableTabEvent::OpenRelated {
                schema,
                table,
                filter,
            } => this.open_related(
                &view,
                connection_id,
                related_config.clone(),
                schema.clone(),
                table.clone(),
                filter.clone(),
                cx,
            ),
        })
        .detach();
        let id = self.next_tab_id;
        self.next_tab_id += 1;
        self.tabs.push(Tab {
            id,
            connection_id,
            title,
            kind: TabKind::Table(view),
            environment,
        });
        self.active_tab = Some(self.tabs.len() - 1);
        cx.notify();
    }

    /// Bir SQL sekmesi tabloları değiştirdi: ağacı ve o bağlantının bütün SQL sekmelerindeki
    /// tamamlama listesini yenile.
    fn schema_changed(&mut self, connection_id: usize, cx: &mut Context<Self>) {
        self.sidebar.update(cx, |sidebar, cx| {
            sidebar.refresh_structure(connection_id, cx)
        });
        for tab in &self.tabs {
            if let (true, TabKind::Query(view)) = (tab.connection_id == connection_id, &tab.kind) {
                view.update(cx, |view, cx| view.load_catalog(cx));
            }
        }
    }

    /// Bağlantı için yeni bir SQL editörü sekmesi açar ve editöre odaklanır.
    fn open_query(
        &mut self,
        connection_id: usize,
        config: ConnectionConfig,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let environment = config.environment;
        let query = cx.new(|cx| QueryTab::new(connection_id, config, cx));
        cx.subscribe(&query, move |this, _query, event, cx| match event {
            QueryTabEvent::SchemaChanged => this.schema_changed(connection_id, cx),
        })
        .detach();
        query.focus_handle(cx).focus(window, cx);
        let id = self.next_tab_id;
        self.next_tab_id += 1;
        let title = format!("SQL {}", self.next_query_number);
        self.next_query_number += 1;
        self.tabs.push(Tab {
            id,
            connection_id,
            title,
            kind: TabKind::Query(query),
            environment,
        });
        self.active_tab = Some(self.tabs.len() - 1);
        cx.notify();
    }

    /// Sekmeyi kapatır; kaydedilmemiş değişiklik varsa önce sorar.
    fn request_close_tab(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let unsaved_file = self.tabs.get(ix).and_then(|tab| match &tab.kind {
            TabKind::Query(view) if view.read(cx).has_unsaved_file(cx) => Some((
                tab.id,
                tab.title.clone(),
                view.read(cx).has_open_transaction(),
            )),
            _ => None,
        });
        if let Some((tab_id, name, open_transaction)) = unsaved_file {
            let detail = if open_transaction {
                "Ayrıca açık bir işlem var; sekme kapanınca geri alınacak (rollback)."
            } else {
                "Kaydetmezseniz son değişiklikler kaybolacak."
            };
            let answer = window.prompt(
                PromptLevel::Warning,
                &format!("{name} kaydedilsin mi?"),
                Some(detail),
                &["Kaydet", "Kaydetmeden kapat", "Vazgeç"],
                cx,
            );
            cx.spawn_in(window, async move |this, cx| {
                let answer = answer.await;
                this.update_in(cx, |this, window, cx| match answer {
                    Ok(0) => this.save_file(tab_id, false, true, window, cx),
                    Ok(1) => {
                        if let Some(ix) = this.tabs.iter().position(|tab| tab.id == tab_id) {
                            this.close_tab(ix, cx);
                        }
                    }
                    _ => {}
                })
                .ok();
            })
            .detach();
            return;
        }
        let (pending, detail) = match self.tabs.get(ix).map(|tab| &tab.kind) {
            Some(TabKind::Table(view)) => {
                let pending = view.read(cx).pending_count(cx);
                (
                    pending,
                    format!(
                        "Bu sekmede {pending} değişiklik kaydedilmedi. Kapatırsanız kaybolacak."
                    ),
                )
            }
            Some(TabKind::Query(view)) if view.read(cx).has_open_transaction() => (
                1,
                "Bu SQL sekmesinde açık bir işlem var. Kapatırsanız geri alınacak (rollback)."
                    .to_string(),
            ),
            _ => (0, String::new()),
        };
        if pending == 0 {
            return self.close_tab(ix, cx);
        }
        let Some(tab_id) = self.tabs.get(ix).map(|tab| tab.id) else {
            return;
        };
        let answer = window.prompt(
            PromptLevel::Warning,
            "Kaydedilmemiş değişiklikler var",
            Some(&detail),
            &["Kaydetmeden kapat", "Vazgeç"],
            cx,
        );
        cx.spawn(async move |this, cx| {
            if answer.await == Ok(0) {
                this.update(cx, |this, cx| {
                    // Bu arada sekmelerin sırası değişmiş olabilir: kimlikle bul.
                    if let Some(ix) = this.tabs.iter().position(|tab| tab.id == tab_id) {
                        this.close_tab(ix, cx);
                    }
                })
                .ok();
            }
        })
        .detach();
    }

    fn close_tab(&mut self, ix: usize, cx: &mut Context<Self>) {
        if ix >= self.tabs.len() {
            return;
        }
        self.tabs.remove(ix);
        self.active_tab = match self.active_tab {
            _ if self.tabs.is_empty() => None,
            // Kapanan sekme görünen sekmeden önceyse, görünen bir sola kaydı.
            Some(active) if active > ix => Some(active - 1),
            // Görünen sekme kapandıysa aynı yerdekine (ya da sonuncuya) geç.
            Some(active) if active == ix => Some(ix.min(self.tabs.len() - 1)),
            other => other,
        };
        cx.notify();
    }

    /// Bir nesnenin tanımını (CREATE ...) arka planda getirip yeni bir SQL sekmesinde açar.
    fn open_definition(
        &mut self,
        connection_id: usize,
        config: ConnectionConfig,
        schema: String,
        name: String,
        kind: db::ObjectKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pool = db::pool::Pool::global(cx);
        let query_config = config.clone();
        let (query_schema, query_name) = (schema.clone(), name.clone());
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    pool.run(connection_id, &query_config, |driver| {
                        driver.object_definition(&query_schema, &query_name, kind)
                    })
                })
                .await;
            let text = match result {
                Ok(text) => text,
                Err(error) => format!("-- {name} tanımı okunamadı: {error}"),
            };
            this.update_in(cx, |this, window, cx| {
                this.open_query(connection_id, config, window, cx);
                if let Some(tab) = this.tabs.last_mut() {
                    tab.title = name.clone();
                    if let TabKind::Query(view) = &tab.kind {
                        view.update(cx, |view, cx| view.restore_text(&text, cx));
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    fn close_connection_tabs(&mut self, connection_id: usize, cx: &mut Context<Self>) {
        self.palette_objects.remove(&connection_id);
        self.palette_tasks.remove(&connection_id);
        while let Some(ix) = self
            .tabs
            .iter()
            .position(|tab| tab.connection_id == connection_id)
        {
            self.close_tab(ix, cx);
        }
    }

    fn render_tab_bar(&self, cx: &Context<Self>) -> impl IntoElement {
        div()
            .id("tab-bar")
            .flex()
            .flex_row()
            .flex_shrink_0()
            .h(px(36.))
            .overflow_x_scroll()
            .bg(theme::bg_panel())
            .border_b_1()
            .border_color(theme::line())
            .children(self.tabs.iter().enumerate().map(|(ix, tab)| {
                let active = self.active_tab == Some(ix);
                div()
                    .id(("tab", tab.id))
                    .relative()
                    .flex()
                    .flex_row()
                    .items_center()
                    .flex_shrink_0()
                    .gap_2()
                    .pl_3()
                    .pr_1p5()
                    .border_r_1()
                    .border_color(theme::line())
                    .cursor_pointer()
                    // Ortamı olan bağlantının sekmesi: üstte renkli şerit (PROD kırmızı...).
                    .when(tab.environment != connection::Environment::None, |row| {
                        row.child(
                            div()
                                .absolute()
                                .left_0()
                                .right_0()
                                .top_0()
                                .h(px(2.))
                                .bg(theme::environment(tab.environment)),
                        )
                    })
                    .child({
                        let (path, color) = match &tab.kind {
                            TabKind::Table(_) => (assets::icon::TABLE, theme::icon_table()),
                            TabKind::Query(_) => (assets::icon::QUERY, theme::icon_query()),
                            TabKind::Settings(_) => (assets::icon::SETTINGS, theme::accent()),
                        };
                        svg().path(path).size(px(13.)).text_color(if active {
                            color
                        } else {
                            theme::text_faint()
                        })
                    })
                    // Aktif sekme: zeminle birleşir ve altında amber bir çizgi olur.
                    .when(active, |tab| {
                        tab.bg(theme::bg_app()).child(
                            div()
                                .absolute()
                                .left_0()
                                .right_0()
                                .bottom_0()
                                .h(px(2.))
                                .bg(theme::accent()),
                        )
                    })
                    .when(!active, |tab| {
                        tab.text_color(theme::text_muted())
                            .hover(|style| style.bg(theme::hover()))
                    })
                    .on_click(cx.listener(move |this, _event, _window, cx| {
                        this.active_tab = Some(ix);
                        cx.notify();
                    }))
                    .child(match &tab.kind {
                        // Dosyaya yazılmamış değişiklik: adın yanında nokta.
                        TabKind::Query(view) if view.read(cx).has_unsaved_file(cx) => {
                            format!("{} •", tab.title)
                        }
                        _ => tab.title.clone(),
                    })
                    .child(
                        div()
                            .id(("close-tab", tab.id))
                            .size(px(18.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_sm()
                            .text_color(theme::text_faint())
                            .hover(|style| style.bg(theme::line()).text_color(theme::text()))
                            .child("×")
                            .on_click(cx.listener(move |this, _event, window, cx| {
                                cx.stop_propagation();
                                this.request_close_tab(ix, window, cx);
                            })),
                    )
            }))
    }

    /// Hiç sekme yokken: ekranın ortasında logo ve hızlı eylemler.
    fn render_welcome(&self, cx: &Context<Self>) -> AnyElement {
        let has_connections = !self.sidebar.read(cx).connections().is_empty();
        let action = |id: &'static str, label: &'static str, shortcut: &'static str| {
            div()
                .id(id)
                .w_full()
                .h(px(36.))
                .px_3()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .rounded_md()
                .border_1()
                .border_color(theme::line())
                .bg(theme::bg_panel())
                .cursor_pointer()
                .hover(|style| style.bg(theme::hover()).border_color(theme::line_strong()))
                .child(label)
                .child(
                    div()
                        .text_xs()
                        .text_color(theme::text_faint())
                        .child(shortcut),
                )
        };
        div()
            .flex_1()
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .w(px(320.))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_6()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap_2()
                            .child(
                                svg()
                                    .path(assets::icon::DATABASE)
                                    .size(px(40.))
                                    .text_color(theme::accent()),
                            )
                            .child(
                                div()
                                    .text_size(px(22.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(APP_NAME),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme::text_faint())
                                    .child(format!("Sürüm {APP_VERSION}")),
                            ),
                    )
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(
                                action("welcome-new-connection", "Yeni bağlantı", "⌘N").on_click(
                                    cx.listener(|this, _, _, cx| this.open_dialog(None, cx)),
                                ),
                            )
                            .child(
                                action("welcome-settings", "Ayarlar", "⌘,")
                                    .on_click(cx.listener(|this, _, _, cx| this.open_settings(cx))),
                            ),
                    )
                    .when(has_connections, |page| {
                        page.child(
                            div()
                                .text_xs()
                                .text_color(theme::text_faint())
                                .child("ya da soldaki ağaçtan bir tablo açın"),
                        )
                    }),
            )
            .into_any_element()
    }

    /// İlk açılış (hiç bağlantı ve sekme yok): kenar çubuğu gizlenir.
    fn first_launch(&self, cx: &App) -> bool {
        self.tabs.is_empty() && self.sidebar.read(cx).connections().is_empty()
    }

    fn render_active_tab(&self, cx: &Context<Self>) -> AnyElement {
        let Some(tab) = self.active_tab.and_then(|ix| self.tabs.get(ix)) else {
            return self.render_welcome(cx);
        };
        match &tab.kind {
            TabKind::Query(query) => div()
                .flex_1()
                .overflow_hidden()
                .child(query.clone())
                .into_any_element(),
            TabKind::Table(view) => div()
                .flex_1()
                .overflow_hidden()
                .child(view.clone())
                .into_any_element(),
            TabKind::Settings(view) => div()
                .flex_1()
                .overflow_hidden()
                .child(view.clone())
                .into_any_element(),
        }
    }
}

impl Render for RootView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Sürükleme bittiyse vurgu da kalksın.
        if !cx.has_active_drag() {
            self.resizing_sidebar = false;
        }
        // Odak boşta kaldıysa (açılışta, odaktaki sekme kapanınca) köke al.
        if window.focused(cx).is_none() {
            window.focus(&self.focus_handle, cx);
        }
        div()
            .key_context("Root")
            // Bir ayırıcı bırakıldı: vurguyu kaldırmak için yeniden çiz. (gpui sürüklemeyi
            // bitirir ama görünümleri kendiliğinden yeniden çizmez; eski vurgu kalırdı.)
            .on_drop(cx.listener(|this, _: &SidebarDrag, _, cx| {
                this.resizing_sidebar = false;
                cx.notify();
            }))
            .on_drop(cx.listener(|this, _: &query_tab::EditorSplitDrag, _, cx| {
                for tab in &this.tabs {
                    if let TabKind::Query(view) = &tab.kind {
                        view.update(cx, |view, cx| view.end_resize(cx));
                    }
                }
            }))
            // Kenar çubuğu ayırıcısı sürüklenirken (fare nerede olursa olsun).
            .on_drag_move::<SidebarDrag>(cx.listener(
                |this, event: &gpui::DragMoveEvent<SidebarDrag>, _, cx| {
                    this.resizing_sidebar = true;
                    this.sidebar_width = f32::from(event.event.position.x).clamp(180., 640.);
                    cx.notify();
                },
            ))
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::new_connection))
            .on_action(cx.listener(|this, _: &OpenSettings, _, cx| this.open_settings(cx)))
            .on_action(cx.listener(Self::new_query))
            .on_action(cx.listener(Self::toggle_palette))
            .on_action(cx.listener(Self::open_file))
            .on_action(cx.listener(|this, _: &SaveFile, window, cx| {
                this.save_active_file(false, window, cx)
            }))
            .on_action(cx.listener(|this, _: &SaveFileAs, window, cx| {
                this.save_active_file(true, window, cx)
            }))
            .on_action(cx.listener(Self::close_active_tab))
            .on_action(cx.listener(Self::refresh))
            .on_action(cx.listener(Self::focus_filter))
            .on_action(cx.listener(|this, _: &NextTab, _, cx| this.cycle_tab(1, cx)))
            .on_action(cx.listener(|this, _: &PreviousTab, _, cx| this.cycle_tab(-1, cx)))
            .on_action(cx.listener(|this, _: &ToggleSidebar, _, cx| {
                this.sidebar_visible = !this.sidebar_visible;
                cx.notify();
            }))
            .on_action(|_: &Minimize, window, _| window.minimize_window())
            .on_action(cx.listener(|this, _: &GoToTab1, _, cx| this.go_to_tab(0, cx)))
            .on_action(cx.listener(|this, _: &GoToTab2, _, cx| this.go_to_tab(1, cx)))
            .on_action(cx.listener(|this, _: &GoToTab3, _, cx| this.go_to_tab(2, cx)))
            .on_action(cx.listener(|this, _: &GoToTab4, _, cx| this.go_to_tab(3, cx)))
            .on_action(cx.listener(|this, _: &GoToTab5, _, cx| this.go_to_tab(4, cx)))
            .on_action(cx.listener(|this, _: &GoToTab6, _, cx| this.go_to_tab(5, cx)))
            .on_action(cx.listener(|this, _: &GoToTab7, _, cx| this.go_to_tab(6, cx)))
            .on_action(cx.listener(|this, _: &GoToTab8, _, cx| this.go_to_tab(7, cx)))
            // ⌘9 her zaman son sekme (tarayıcılardaki gibi).
            .on_action(cx.listener(|this, _: &GoToTab9, _, cx| {
                let last = this.tabs.len().saturating_sub(1);
                this.go_to_tab(last, cx)
            }))
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .bg(theme::bg_app())
            .text_color(theme::text())
            .text_size(px(settings::Settings::get(cx).ui_font_size))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_1()
                    // Bir kaydırma kabının üstündeki her flex_1 ata `overflow_hidden` olmalı;
                    // yoksa içerik kendi boyutu kadar büyür ve hiçbir şey kaymaz.
                    .overflow_hidden()
                    .when(self.sidebar_visible && !self.first_launch(cx), |row| {
                        row.child(
                            div()
                                .w(px(self.sidebar_width))
                                .flex_shrink_0()
                                .h_full()
                                .child(self.sidebar.clone()),
                        )
                        .child(splitter::handle(
                            "sidebar-splitter",
                            splitter::Axis::Vertical,
                            self.resizing_sidebar && cx.has_active_drag(),
                            SidebarDrag,
                        ))
                    })
                    .child(
                        div()
                            .flex_1()
                            .overflow_hidden()
                            .flex()
                            .flex_col()
                            .when(!self.tabs.is_empty(), |content| {
                                content.child(self.render_tab_bar(cx))
                            })
                            .child(self.render_active_tab(cx)),
                    ),
            )
            .child(
                div()
                    .h(px(24.))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px_3()
                    .bg(theme::bg_panel())
                    .border_color(theme::line())
                    .border_t_1()
                    .text_xs()
                    .text_color(theme::text_faint())
                    .child(format!("{APP_NAME} {APP_VERSION}"))
                    .when(!self.tabs.is_empty(), |bar| {
                        bar.child(format!("{} sekme açık", self.tabs.len()))
                    }),
            )
            .when_some(self.dialog.clone(), |root, dialog| {
                root.child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(theme::overlay())
                        .occlude()
                        .child(dialog),
                )
            })
            .when_some(self.palette.as_ref(), |root, (palette, ..)| {
                root.child(
                    div()
                        .absolute()
                        .inset_0()
                        .pt(px(72.))
                        .flex()
                        .items_start()
                        .justify_center()
                        .bg(theme::overlay())
                        .occlude()
                        .on_mouse_down(
                            gpui::MouseButton::Left,
                            cx.listener(|this, _, window, cx| this.close_palette(window, cx)),
                        )
                        .child(palette.clone()),
                )
            })
    }
}

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    application()
        .with_assets(assets::Assets)
        .run(|cx: &mut App| {
            text_input::bind_keys(cx);
            data_grid::bind_keys(cx);
            code_editor::bind_keys(cx);
            value_editor::bind_keys(cx);
            query_tab::bind_keys(cx);
            palette::bind_keys(cx);
            selectable_text::bind_keys(cx);
            settings::Settings::init(cx);
            new_connection_dialog::bind_keys(cx);
            install_menus_and_keys(cx);
            let mut session = storage::load_session();
            // "Açılışta sekmeleri geri yükle" kapalıysa yalnızca pencere boyutu kalır.
            if !settings::Settings::get(cx).restore_session {
                session.tabs.clear();
                session.active = None;
            }
            let bounds = match session.window {
                Some((x, y, width, height)) if width > 200. && height > 200. => Bounds {
                    origin: gpui::point(px(x), px(y)),
                    size: size(px(width), px(height)),
                },
                _ => Bounds::centered(None, size(px(1200.), px(800.)), cx),
            };
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    titlebar: Some(TitlebarOptions {
                        title: Some(APP_NAME.into()),
                        ..Default::default()
                    }),
                    app_id: Some(APP_ID.to_string()),
                    ..Default::default()
                },
                |window, cx| cx.new(|cx| RootView::new(session, window, cx)),
            )
            .detach_and_log_err(cx);
            cx.activate(true);
        });
}
