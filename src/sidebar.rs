use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, AppContext, Context, Div, ElementId, EventEmitter, IntoElement, MouseButton,
    MouseDownEvent, ParentElement, Pixels, Point, PromptButton, PromptLevel, Render, Rgba,
    Stateful, Styled, Task, Window, anchored, deferred, div, px, rgb, svg,
};
use gpui::{InteractiveElement, StatefulInteractiveElement};

use crate::assets::icon;
use crate::connection::ConnectionConfig;
use crate::connection::DbKind;
use crate::db::{self, ObjectKind};
use crate::storage;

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
    ConnectionSelected(ConnectionConfig),
    TableSelected {
        config: ConnectionConfig,
        table: String,
    },
    ConnectionRemoved,
    AddConnectionRequested,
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
                path: None,
            },
            ConnectionConfig {
                name: String::from("local mysql"),
                kind: DbKind::MySql,
                path: None,
            },
            ConnectionConfig {
                name: String::from("local sqlite"),
                kind: DbKind::Sqlite,
                path: None,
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
        let config = node.config.clone();
        cx.emit(SidebarEvent::ConnectionSelected(config));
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
        let task = cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    db::connect(&config).and_then(|mut driver| driver.list_objects(kind))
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
        self.nodes.retain(|node| node.id != id);
        self.selected = None;
        self.save();
        cx.emit(SidebarEvent::ConnectionRemoved);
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
                    (icon::DATABASE, rgb(0x75beff)),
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
                        (icon::FOLDER, rgb(0xd7a13a)),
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
            .flex()
            .flex_col()
            .bg(rgb(0x252526))
            .border_color(rgb(0x3c3c3c))
            .border_r_1()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .justify_between()
                    .px_2()
                    .child("Bağlantılar")
                    .child(
                        div()
                            .id("add-connection")
                            .px_1()
                            .cursor_pointer()
                            .text_color(rgb(0x808080))
                            .hover(|style| style.text_color(rgb(0xd4d4d4)))
                            .child("+")
                            .on_click(cx.listener(|_this, _event, _window, cx| {
                                cx.emit(SidebarEvent::AddConnectionRequested);
                            })),
                    ),
            )
            .children(self.render_rows(cx))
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
        Some(true) => "▾",
        Some(false) => "▸",
        None => "",
    };
    div()
        .id(id)
        .flex()
        .flex_row()
        .items_center()
        .gap_1()
        .pl(px(8. + depth as f32 * INDENT))
        .pr_2()
        .py(px(2.))
        .cursor_pointer()
        .when(selected, |row| row.bg(rgb(0x094771)))
        .when(!selected, |row| row.hover(|style| style.bg(rgb(0x2a2d2e))))
        .child(
            div()
                .w(px(10.))
                .flex_shrink_0()
                .text_color(rgb(0x808080))
                .child(chevron),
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
        ObjectKind::Table => (icon::TABLE, rgb(0x75beff)),
        ObjectKind::View => (icon::VIEW, rgb(0xd7a13a)),
        ObjectKind::Index => (icon::INDEX, rgb(0xdcdcaa)),
        ObjectKind::Trigger => (icon::TRIGGER, rgb(0xd7a13a)),
    }
}

/// Tıklanamayan bilgi satırı: "Yükleniyor...", hata mesajı, "(boş)".
fn message_row(depth: usize, text: &str, is_error: bool) -> AnyElement {
    div()
        .pl(px(8. + depth as f32 * INDENT + 14.))
        // 14 = ok kutusu (10) + boşluk (4); ikonun bulunduğu yerden başlar.
        .pr_2()
        .py(px(2.))
        .text_color(if is_error {
            rgb(0xf48771)
        } else {
            rgb(0x808080)
        })
        .child(text.to_string())
        .into_any_element()
}

fn render_context_menu(node_id: usize, cx: &Context<Sidebar>) -> Stateful<Div> {
    div()
        .id("connection-menu")
        .min_w(px(160.))
        .py_1()
        .bg(rgb(0x252526))
        .border_1()
        .border_color(rgb(0x454545))
        .rounded_md()
        .shadow_lg()
        // Menünün dışına tıklanınca kapan.
        .on_mouse_down_out(cx.listener(|this, _event, _window, cx| {
            this.context_menu = None;
            cx.notify();
        }))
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
        .px_3()
        .py_1()
        .cursor_pointer()
        .when(danger, |item| item.text_color(rgb(0xf48771)))
        .hover(|style| style.bg(rgb(0x094771)))
        .child(label)
}
