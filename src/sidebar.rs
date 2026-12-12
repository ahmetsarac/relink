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

/// Bir klasörün içeriğinin yüklenme durumu.
enum LoadState {
    NotLoaded,
    Loading,
    Loaded(Vec<String>),
    Failed(String),
}

/// Bağlantının altındaki klasör: "Tables", "Views"... İçeriği ilk açılışta yüklenir.
struct FolderNode {
    kind: ObjectKind,
    expanded: bool,
    items: LoadState,
    load_task: Option<Task<()>>,
}

struct ConnectionNode {
    id: usize,
    config: ConnectionConfig,
    expanded: bool,
    folders: Vec<FolderNode>,
}

impl ConnectionNode {
    fn new(id: usize, config: ConnectionConfig) -> Self {
        Self {
            id,
            config,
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

/// Ağaçtaki bir satırın kimliği. Seçili satırı işaretlemek için kullanılır.
/// Bağlantıyı sıra numarasıyla değil id ile tuttuğumuz için liste değişse de doğru kalır.
#[derive(Clone, Copy, PartialEq)]
enum TreeKey {
    Connection(usize),
    Folder(usize, ObjectKind),
    Item(usize, ObjectKind, usize),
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

    fn folder_mut(&mut self, id: usize, kind: ObjectKind) -> Option<&mut FolderNode> {
        self.node_mut(id)?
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
        cx.notify();
    }

    fn click_folder(&mut self, id: usize, kind: ObjectKind, cx: &mut Context<Self>) {
        self.selected = Some(TreeKey::Folder(id, kind));
        let Some(folder) = self.folder_mut(id, kind) else {
            return;
        };
        folder.expanded = !folder.expanded;
        let needs_load = matches!(folder.items, LoadState::NotLoaded | LoadState::Failed(_));
        if folder.expanded && needs_load {
            self.load_folder(id, kind, cx);
        }
        cx.notify();
    }

    fn click_item(&mut self, id: usize, kind: ObjectKind, ix: usize, cx: &mut Context<Self>) {
        self.selected = Some(TreeKey::Item(id, kind, ix));
        // Şimdilik yalnızca tablolar veri gösteriyor.
        if kind == ObjectKind::Table {
            let Some(node) = self.nodes.iter().find(|node| node.id == id) else {
                return;
            };
            let table = node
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
                    config: node.config.clone(),
                    table,
                });
            }
        }
        cx.notify();
    }

    // ---- Yükleme ----

    fn load_folder(&mut self, id: usize, kind: ObjectKind, cx: &mut Context<Self>) {
        let Some(node) = self.node_mut(id) else {
            return;
        };
        let config = node.config.clone();
        let pool = Pool::global(cx);
        let task = cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    pool.run(id, &config, |driver| driver.list_objects(kind))
                })
                .await;
            this.update(cx, |this, cx| {
                // Beklerken bağlantı silinmiş olabilir: id ile ara.
                if let Some(folder) = this.folder_mut(id, kind) {
                    folder.items = match result {
                        Ok(items) => LoadState::Loaded(items),
                        Err(error) => LoadState::Failed(error.to_string()),
                    };
                }
                cx.notify();
            })
            .ok();
        });
        if let Some(folder) = self.folder_mut(id, kind) {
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

            for folder in &node.folders {
                let kind = folder.kind;
                let label = match &folder.items {
                    LoadState::Loaded(items) => format!("{} ({})", kind.label(), items.len()),
                    _ => kind.label().to_string(),
                };
                rows.push(
                    tree_row(
                        format!("f{id}-{kind:?}"),
                        1,
                        Some(folder.expanded),
                        (icon::FOLDER, theme::icon_folder()),
                        label,
                        self.selected == Some(TreeKey::Folder(id, kind)),
                    )
                    .on_click(
                        cx.listener(move |this, _event, _window, cx| {
                            this.click_folder(id, kind, cx)
                        }),
                    )
                    .into_any_element(),
                );
                if !folder.expanded {
                    continue;
                }

                match &folder.items {
                    LoadState::NotLoaded => {}
                    LoadState::Loading => rows.push(message_row(2, "Yükleniyor...", false)),
                    LoadState::Failed(error) => rows.push(message_row(2, error, true)),
                    LoadState::Loaded(items) if items.is_empty() => {
                        rows.push(message_row(2, "(boş)", false))
                    }
                    LoadState::Loaded(items) => {
                        for (ix, name) in items.iter().enumerate() {
                            rows.push(
                                tree_row(
                                    format!("i{id}-{kind:?}-{ix}"),
                                    2,
                                    None,
                                    item_icon(kind),
                                    name.clone(),
                                    self.selected == Some(TreeKey::Item(id, kind, ix)),
                                )
                                .on_click(cx.listener(move |this, _event, _window, cx| {
                                    this.click_item(id, kind, ix, cx)
                                }))
                                .into_any_element(),
                            );
                        }
                    }
                }
            }
        }
        rows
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
