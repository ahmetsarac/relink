use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, AppContext, Context, Div, ElementId, EventEmitter, FontWeight, IntoElement,
    MouseButton, MouseDownEvent, ParentElement, Pixels, Point, PromptButton, PromptLevel, Render,
    Rgba, Stateful, Styled, Task, Window, anchored, deferred, div, px, svg,
};
use gpui::{InteractiveElement, StatefulInteractiveElement};

use crate::assets::icon;
use crate::connection::ConnectionConfig;
use crate::connection::DbKind;
use crate::db::ObjectKind;
use crate::db::pool::Pool;
use crate::storage;
use crate::theme;

/// Ağaçta bir dalın içeriğinin yüklenme durumu.
enum LoadState<T> {
    NotLoaded,
    Loading,
    Loaded(T),
    Failed(String),
}

impl<T> LoadState<T> {
    /// Henüz yüklenmedi ya da hata aldı: açılınca (yeniden) yüklenmeli.
    fn needs_load(&self) -> bool {
        matches!(self, LoadState::NotLoaded | LoadState::Failed(_))
    }
}

/// Şemanın altındaki klasör: "Tables", "Views"... İçeriği ilk açılışta yüklenir.
struct FolderNode {
    kind: ObjectKind,
    expanded: bool,
    items: LoadState<Vec<String>>,
    load_task: Option<Task<()>>,
}

/// Bağlantının altındaki şema (Postgres: `public`, `sales`...; SQLite: `main`).
struct SchemaNode {
    name: String,
    expanded: bool,
    folders: Vec<FolderNode>,
}

impl SchemaNode {
    fn new(name: String) -> Self {
        Self {
            name,
            expanded: false,
            folders: ObjectKind::ALL
                .into_iter()
                .map(|kind| FolderNode {
                    kind,
                    expanded: false,
                    items: LoadState::NotLoaded,
                    load_task: None,
                })
                .collect(),
        }
    }
}

struct ConnectionNode {
    id: usize,
    config: ConnectionConfig,
    expanded: bool,
    /// Şemalar bağlantı ilk açıldığında yüklenir.
    schemas: LoadState<Vec<SchemaNode>>,
    load_task: Option<Task<()>>,
}

impl ConnectionNode {
    fn new(id: usize, config: ConnectionConfig) -> Self {
        Self {
            id,
            config,
            expanded: false,
            schemas: LoadState::NotLoaded,
            load_task: None,
        }
    }
}

/// Ağaçtaki bir satırın kimliği. Seçili satırı işaretlemek için kullanılır.
/// Bağlantıyı sıra numarasıyla değil id ile tuttuğumuz için liste değişse de doğru kalır.
/// Şema, nesne ve öğeler o dalın içindeki sıralarıyla tutulur.
#[derive(Clone, Copy, PartialEq)]
enum TreeKey {
    Connection(usize),
    Schema(usize, usize),
    Folder(usize, usize, ObjectKind),
    Item(usize, usize, ObjectKind, usize),
}

/// Sağ tıkla açılan menü: hangi bağlantı için ve ekranın neresinde.
struct ContextMenu {
    node_id: usize,
    position: Point<Pixels>,
}

pub struct Sidebar {
    nodes: Vec<ConnectionNode>,
    selected: Option<TreeKey>,
    next_id: usize,
    context_menu: Option<ContextMenu>,
}

pub enum SidebarEvent {
    TableSelected {
        connection_id: usize,
        config: ConnectionConfig,
        schema: String,
        table: String,
    },
    ConnectionRemoved {
        id: usize,
    },
    AddConnectionRequested,
    QueryEditorRequested {
        id: usize,
        config: ConnectionConfig,
    },
    EditConnectionRequested {
        id: usize,
        config: ConnectionConfig,
    },
}

impl EventEmitter<SidebarEvent> for Sidebar {}

impl Sidebar {
    pub fn new() -> Self {
        let connections = match storage::load_connections() {
            Ok(list) if list.is_empty() => {
                let connections = Self::sample_connections();
                if let Err(error) = storage::save_connections(&connections) {
                    log::error!("bağlantılar kaydedilemedi: {error}");
                }
                connections
            }
            Ok(list) => list,
            Err(error) => {
                log::error!("bağlantılar okunamadı: {error}");
                Vec::new()
            }
        };
        let nodes: Vec<ConnectionNode> = connections
            .into_iter()
            .enumerate()
            .map(|(id, config)| ConnectionNode::new(id, config))
            .collect();
        let next_id = nodes.len();
        Self {
            nodes,
            selected: None,
            next_id,
            context_menu: None,
        }
    }

    fn sample_connections() -> Vec<ConnectionConfig> {
        vec![
            ConnectionConfig {
                name: String::from("local postgres"),
                kind: DbKind::Postgres,
                ..Default::default()
            },
            ConnectionConfig {
                name: String::from("local mysql"),
                kind: DbKind::MySql,
                ..Default::default()
            },
            ConnectionConfig {
                name: String::from("local sqlite"),
                kind: DbKind::Sqlite,
                ..Default::default()
            },
        ]
    }

    fn node_mut(&mut self, id: usize) -> Option<&mut ConnectionNode> {
        self.nodes.iter_mut().find(|node| node.id == id)
    }

    /// `id` bağlantısının `sx` sıradaki şeması (şemalar yüklendiyse).
    fn schema_at(&mut self, id: usize, sx: usize) -> Option<&mut SchemaNode> {
        match &mut self.node_mut(id)?.schemas {
            LoadState::Loaded(schemas) => schemas.get_mut(sx),
            _ => None,
        }
    }

    /// Şemayı adıyla bulur: arka plan yüklemesi bittiğinde sıra değişmiş olabilir.
    fn folder_mut(&mut self, id: usize, schema: &str, kind: ObjectKind) -> Option<&mut FolderNode> {
        let LoadState::Loaded(schemas) = &mut self.node_mut(id)?.schemas else {
            return None;
        };
        schemas
            .iter_mut()
            .find(|node| node.name == schema)?
            .folders
            .iter_mut()
            .find(|folder| folder.kind == kind)
    }

    // ---- Tıklamalar ----

    fn click_connection(&mut self, id: usize, cx: &mut Context<Self>) {
        self.selected = Some(TreeKey::Connection(id));
        let Some(node) = self.node_mut(id) else {
            return;
        };
        node.expanded = !node.expanded;
        if node.expanded && node.schemas.needs_load() {
            self.load_schemas(id, cx);
        }
        cx.notify();
    }

    fn click_schema(&mut self, id: usize, sx: usize, cx: &mut Context<Self>) {
        self.selected = Some(TreeKey::Schema(id, sx));
        if let Some(schema) = self.schema_at(id, sx) {
            schema.expanded = !schema.expanded;
        }
        cx.notify();
    }

    fn click_folder(&mut self, id: usize, sx: usize, kind: ObjectKind, cx: &mut Context<Self>) {
        self.selected = Some(TreeKey::Folder(id, sx, kind));
        let Some(schema) = self.schema_at(id, sx) else {
            return;
        };
        let schema_name = schema.name.clone();
        let Some(folder) = schema.folders.iter_mut().find(|folder| folder.kind == kind) else {
            return;
        };
        folder.expanded = !folder.expanded;
        if folder.expanded && folder.items.needs_load() {
            self.load_folder(id, schema_name, kind, cx);
        }
        cx.notify();
    }

    fn click_item(
        &mut self,
        id: usize,
        sx: usize,
        kind: ObjectKind,
        ix: usize,
        cx: &mut Context<Self>,
    ) {
        self.selected = Some(TreeKey::Item(id, sx, kind, ix));
        // Şimdilik yalnızca tablolar veri gösteriyor.
        if kind == ObjectKind::Table {
            let Some(config) = self.node_mut(id).map(|node| node.config.clone()) else {
                return;
            };
            let Some(schema) = self.schema_at(id, sx) else {
                return;
            };
            let schema_name = schema.name.clone();
            let table = schema
                .folders
                .iter()
                .find(|folder| folder.kind == kind)
                .and_then(|folder| match &folder.items {
                    LoadState::Loaded(items) => items.get(ix).cloned(),
                    _ => None,
                });
            if let Some(table) = table {
                cx.emit(SidebarEvent::TableSelected {
                    connection_id: id,
                    config,
                    schema: schema_name,
                    table,
                });
            }
        }
        cx.notify();
    }

    // ---- Yükleme ----

    fn load_schemas(&mut self, id: usize, cx: &mut Context<Self>) {
        let Some(node) = self.node_mut(id) else {
            return;
        };
        let config = node.config.clone();
        let pool = Pool::global(cx);
        let task = cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(
                    async move { pool.run(id, &config, |driver| driver.list_schemas()) },
                )
                .await;
            this.update(cx, |this, cx| {
                // Beklerken bağlantı silinmiş olabilir: id ile ara.
                if let Some(node) = this.node_mut(id) {
                    node.schemas = match result {
                        Ok(names) => {
                            let mut schemas: Vec<SchemaNode> =
                                names.into_iter().map(SchemaNode::new).collect();
                            // Tek şema varsa (SQLite'ta genelde `main`) kullanıcı bir tık daha
                            // atmasın: kendiliğinden açık gelsin.
                            if let [only] = schemas.as_mut_slice() {
                                only.expanded = true;
                            }
                            LoadState::Loaded(schemas)
                        }
                        Err(error) => LoadState::Failed(error.to_string()),
                    };
                }
                cx.notify();
            })
            .ok();
        });
        if let Some(node) = self.node_mut(id) {
            node.schemas = LoadState::Loading;
            node.load_task = Some(task);
        }
    }

    fn load_folder(&mut self, id: usize, schema: String, kind: ObjectKind, cx: &mut Context<Self>) {
        let Some(node) = self.node_mut(id) else {
            return;
        };
        let config = node.config.clone();
        let pool = Pool::global(cx);
        // İki kopya: biri arka planda sorguya, biri sonucu yerine yazarken aramaya.
        // `schema`'nın kendisi bu fonksiyonun sonunda klasörü bulmak için lazım.
        let schema_for_query = schema.clone();
        let schema_for_update = schema.clone();
        let task = cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    pool.run(id, &config, |driver| {
                        driver.list_objects(&schema_for_query, kind)
                    })
                })
                .await;
            this.update(cx, |this, cx| {
                // Beklerken bağlantı silinmiş olabilir: id ve şema adıyla ara.
                if let Some(folder) = this.folder_mut(id, &schema_for_update, kind) {
                    folder.items = match result {
                        Ok(items) => LoadState::Loaded(items),
                        Err(error) => LoadState::Failed(error.to_string()),
                    };
                }
                cx.notify();
            })
            .ok();
        });
        if let Some(folder) = self.folder_mut(id, &schema, kind) {
            folder.items = LoadState::Loading;
            folder.load_task = Some(task);
        }
    }

    // ---- Bağlantı ekle / düzenle / sil ----

    fn save(&self) {
        let configs: Vec<ConnectionConfig> =
            self.nodes.iter().map(|node| node.config.clone()).collect();
        if let Err(error) = storage::save_connections(&configs) {
            log::error!("bağlantılar kaydedilemedi: {error}");
        }
    }

    /// Yeni bir bağlantıyı listenin sonuna ekler ve diske kaydeder.
    pub fn add_connection(&mut self, config: ConnectionConfig, cx: &mut Context<Self>) {
        let id = self.next_id;
        self.next_id += 1;
        self.nodes.push(ConnectionNode::new(id, config));
        self.save();
        cx.notify();
    }

    /// Var olan bir bağlantının ayarlarını değiştirir. Klasörler eski ayara göre yüklendiği
    /// için sıfırlanır; bağlantı kapanır, açılınca yeniden yüklenir.
    pub fn update_connection(
        &mut self,
        id: usize,
        config: ConnectionConfig,
        cx: &mut Context<Self>,
    ) {
        let Some(node) = self.node_mut(id) else {
            return;
        };
        *node = ConnectionNode::new(id, config);
        // Açık bağlantı eski ayarlarla kurulmuştu: kapat, bir sonraki işlem yenisini açar.
        Pool::global(cx).forget(id);
        self.save();
        cx.notify();
    }

    fn confirm_remove(&mut self, id: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(node) = self.nodes.iter().find(|node| node.id == id) else {
            return;
        };
        let message = format!("\"{}\" bağlantısı silinsin mi?", node.config.name);

        let answer = window.prompt(
            PromptLevel::Warning,
            &message,
            Some("Yalnızca bağlantı kaydı silinir, veritabanının kendisine dokunulmaz."),
            &[PromptButton::ok("Sil"), PromptButton::cancel("Vazgeç")],
            cx,
        );

        cx.spawn(async move |this, cx| {
            if matches!(answer.await, Ok(0)) {
                this.update(cx, |this, cx| this.remove_connection(id, cx))
                    .ok();
            }
        })
        .detach();
    }

    fn remove_connection(&mut self, id: usize, cx: &mut Context<Self>) {
        Pool::global(cx).forget(id);
        // Bağlantının Keychain'deki şifresi de gitsin; arkada sahipsiz kayıt kalmasın.
        if let Some(secret_id) = self
            .nodes
            .iter()
            .find(|node| node.id == id)
            .and_then(|node| node.config.secret_id.clone())
        {
            crate::secrets::delete_password(&secret_id);
        }
        self.nodes.retain(|node| node.id != id);
        self.selected = None;
        self.save();
        cx.emit(SidebarEvent::ConnectionRemoved { id });
        cx.notify();
    }

    // ---- Çizim ----

    /// Ağacı düz bir satır listesine çevirir: yalnızca açık olan dalların çocukları eklenir.
    fn render_rows(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let mut rows = Vec::new();

        for node in &self.nodes {
            let id = node.id;
            rows.push(
                tree_row(
                    format!("c{id}"),
                    0,
                    Some(node.expanded),
                    (icon::DATABASE, theme::icon_database()),
                    format!("{} ({})", node.config.name, node.config.kind),
                    self.selected == Some(TreeKey::Connection(id)),
                )
                .on_click(
                    cx.listener(move |this, _event, _window, cx| this.click_connection(id, cx)),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, event: &MouseDownEvent, _window, cx| {
                        this.context_menu = Some(ContextMenu {
                            node_id: id,
                            position: event.position,
                        });
                        cx.notify();
                    }),
                )
                .into_any_element(),
            );
            if !node.expanded {
                continue;
            }

            let schemas = match &node.schemas {
                LoadState::NotLoaded => continue,
                LoadState::Loading => {
                    rows.push(message_row(1, "Bağlanılıyor...", false));
                    continue;
                }
                LoadState::Failed(error) => {
                    rows.push(message_row(1, error, true));
                    continue;
                }
                LoadState::Loaded(schemas) => schemas,
            };
            for (sx, schema) in schemas.iter().enumerate() {
                self.render_schema(id, sx, schema, &mut rows, cx);
            }
        }
        rows
    }

    fn render_schema(
        &self,
        id: usize,
        sx: usize,
        schema: &SchemaNode,
        rows: &mut Vec<AnyElement>,
        cx: &Context<Self>,
    ) {
        rows.push(
            tree_row(
                format!("s{id}-{sx}"),
                1,
                Some(schema.expanded),
                (icon::SCHEMA, theme::icon_schema()),
                schema.name.clone(),
                self.selected == Some(TreeKey::Schema(id, sx)),
            )
            .on_click(cx.listener(move |this, _event, _window, cx| this.click_schema(id, sx, cx)))
            .into_any_element(),
        );
        if !schema.expanded {
            return;
        }

        for folder in &schema.folders {
            let kind = folder.kind;
            let label = match &folder.items {
                LoadState::Loaded(items) => format!("{} ({})", kind.label(), items.len()),
                _ => kind.label().to_string(),
            };
            rows.push(
                tree_row(
                    format!("f{id}-{sx}-{kind:?}"),
                    2,
                    Some(folder.expanded),
                    (icon::FOLDER, theme::icon_folder()),
                    label,
                    self.selected == Some(TreeKey::Folder(id, sx, kind)),
                )
                .on_click(
                    cx.listener(move |this, _event, _window, cx| {
                        this.click_folder(id, sx, kind, cx)
                    }),
                )
                .into_any_element(),
            );
            if !folder.expanded {
                continue;
            }

            match &folder.items {
                LoadState::NotLoaded => {}
                LoadState::Loading => rows.push(message_row(3, "Yükleniyor...", false)),
                LoadState::Failed(error) => rows.push(message_row(3, error, true)),
                LoadState::Loaded(items) if items.is_empty() => {
                    rows.push(message_row(3, "(boş)", false))
                }
                LoadState::Loaded(items) => {
                    for (ix, name) in items.iter().enumerate() {
                        rows.push(
                            tree_row(
                                format!("i{id}-{sx}-{kind:?}-{ix}"),
                                3,
                                None,
                                item_icon(kind),
                                name.clone(),
                                self.selected == Some(TreeKey::Item(id, sx, kind, ix)),
                            )
                            .on_click(cx.listener(move |this, _event, _window, cx| {
                                this.click_item(id, sx, kind, ix, cx)
                            }))
                            .into_any_element(),
                        );
                    }
                }
            }
        }
    }
}

impl Render for Sidebar {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .w(px(250.))
            .flex_shrink_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(theme::bg_panel())
            .border_color(theme::line())
            .border_r_1()
            .child(
                div()
                    .h(px(36.))
                    .flex_shrink_0()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .pl_3()
                    .pr_2()
                    .text_color(theme::text_muted())
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Bağlantılar")
                    .child(
                        div()
                            .id("add-connection")
                            .size(px(22.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_md()
                            .cursor_pointer()
                            .text_color(theme::text_muted())
                            .hover(|style| style.bg(theme::hover()).text_color(theme::text()))
                            .child("+")
                            .on_click(cx.listener(|_this, _event, _window, cx| {
                                cx.emit(SidebarEvent::AddConnectionRequested);
                            })),
                    ),
            )
            // Satırlar ayrı bir kapta: başlık sabit kalır, ağaç uzarsa yalnızca bu kısım kayar.
            .child(
                div()
                    .id("sidebar-tree")
                    .flex_1()
                    .px_1()
                    .pb_2()
                    .overflow_y_scroll()
                    .restrict_scroll_to_axis()
                    .children(self.render_rows(cx)),
            )
            .when_some(
                self.context_menu
                    .as_ref()
                    .map(|menu| (menu.node_id, menu.position)),
                |sidebar, (node_id, position)| {
                    // `deferred`: diğer her şeyden SONRA, en üstte çizilir.
                    // `anchored`: farenin olduğu noktaya yerleşir, pencereden taşmaz.
                    sidebar.child(
                        deferred(
                            anchored()
                                .position(position)
                                .snap_to_window()
                                .child(render_context_menu(node_id, cx)),
                        )
                        .with_priority(1),
                    )
                },
            )
    }
}

/// Her seviyede bu kadar içeri girer.
const INDENT: f32 = 14.;

/// Ağacın tek bir satırı. `expanded`: `Some(açık mı)` ise ok gösterir, `None` ise
/// yaprak satırdır (ok yerine boşluk, hizalama bozulmasın diye).
fn tree_row(
    id: impl Into<ElementId>,
    depth: usize,
    expanded: Option<bool>,
    (icon_path, icon_color): (&'static str, Rgba),
    label: String,
    selected: bool,
) -> Stateful<Div> {
    let chevron = match expanded {
        Some(true) => Some(icon::CHEVRON_DOWN),
        Some(false) => Some(icon::CHEVRON_RIGHT),
        None => None,
    };
    div()
        .id(id)
        .flex()
        .flex_row()
        .items_center()
        .gap_1p5()
        .h(px(26.))
        .rounded_md()
        .pl(px(6. + depth as f32 * INDENT))
        .pr_2()
        .cursor_pointer()
        .when(selected, |row| row.bg(theme::selection()))
        .when(!selected, |row| row.hover(|style| style.bg(theme::hover())))
        // Ok yoksa (yaprak satır) aynı genişlikte boş bir kutu: ikonlar hizalı kalsın.
        .child(
            div()
                .size(px(12.))
                .flex_shrink_0()
                .when_some(chevron, |slot, path| {
                    slot.child(
                        svg()
                            .path(path)
                            .size(px(12.))
                            .text_color(theme::text_muted()),
                    )
                }),
        )
        .child(
            svg()
                .path(icon_path)
                .size(px(14.))
                .flex_shrink_0()
                .text_color(icon_color),
        )
        .child(div().truncate().child(label))
}

/// Bir klasörün içindeki nesnelerin ikonu ve rengi.
fn item_icon(kind: ObjectKind) -> (&'static str, Rgba) {
    match kind {
        ObjectKind::Table => (icon::TABLE, theme::icon_table()),
        ObjectKind::View => (icon::VIEW, theme::icon_view()),
        ObjectKind::Index => (icon::INDEX, theme::icon_index()),
        ObjectKind::Trigger => (icon::TRIGGER, theme::icon_trigger()),
    }
}

/// Tıklanamayan bilgi satırı: "Yükleniyor...", hata mesajı, "(boş)".
fn message_row(depth: usize, text: &str, is_error: bool) -> AnyElement {
    div()
        // 18 = ok kutusu (12) + boşluk (6); ikonun bulunduğu yerden başlar.
        .pl(px(6. + depth as f32 * INDENT + 18.))
        .pr_2()
        .py(px(4.))
        .text_xs()
        .text_color(if is_error {
            theme::danger()
        } else {
            theme::text_faint()
        })
        .child(text.to_string())
        .into_any_element()
}

fn render_context_menu(node_id: usize, cx: &Context<Sidebar>) -> Stateful<Div> {
    div()
        .id("connection-menu")
        .min_w(px(170.))
        .p_1()
        .bg(theme::bg_raised())
        .border_1()
        .border_color(theme::line_strong())
        .rounded_lg()
        .shadow_lg()
        // Menünün dışına tıklanınca kapan.
        .on_mouse_down_out(cx.listener(|this, _event, _window, cx| {
            this.context_menu = None;
            cx.notify();
        }))
        .child(
            menu_item("menu-query", "Yeni SQL editörü", false).on_click(cx.listener(
                move |this, _event, _window, cx| {
                    this.context_menu = None;
                    if let Some(node) = this.nodes.iter().find(|node| node.id == node_id) {
                        cx.emit(SidebarEvent::QueryEditorRequested {
                            id: node.id,
                            config: node.config.clone(),
                        });
                    }
                    cx.notify();
                },
            )),
        )
        .child(
            menu_item("menu-edit", "Düzenle", false).on_click(cx.listener(
                move |this, _event, _window, cx| {
                    this.context_menu = None;
                    if let Some(node) = this.nodes.iter().find(|node| node.id == node_id) {
                        cx.emit(SidebarEvent::EditConnectionRequested {
                            id: node.id,
                            config: node.config.clone(),
                        });
                    }
                    cx.notify();
                },
            )),
        )
        .child(menu_item("menu-delete", "Sil", true).on_click(cx.listener(
            move |this, _event, window, cx| {
                this.context_menu = None;
                this.confirm_remove(node_id, window, cx);
                cx.notify();
            },
        )))
}

fn menu_item(id: &'static str, label: &'static str, danger: bool) -> Stateful<Div> {
    div()
        .id(id)
        .px_2()
        .h(px(26.))
        .flex()
        .items_center()
        .rounded_md()
        .cursor_pointer()
        .when(danger, |item| item.text_color(theme::danger()))
        .hover(|style| style.bg(theme::hover()))
        .child(label)
}
