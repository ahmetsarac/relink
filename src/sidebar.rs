use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, AppContext, Context, EventEmitter, IntoElement, ParentElement, PromptButton,
    PromptLevel, Render, Styled, Task, Window, div, px, rgb,
};
use gpui::{InteractiveElement, StatefulInteractiveElement};

use crate::connection::ConnectionConfig;
use crate::connection::DbKind;
use crate::{db, storage};

enum TablesState {
    NotLoaded,
    Loading,
    Loaded(Vec<String>),
    Failed(String),
}

struct ConnectionNode {
    id: usize,
    config: ConnectionConfig,
    expanded: bool,
    tables: TablesState,
    load_task: Option<Task<()>>,
}

pub struct Sidebar {
    nodes: Vec<ConnectionNode>,
    selected: Option<usize>,
    next_id: usize,
}

pub enum SidebarEvent {
    ConnectionSelected(ConnectionConfig),
    TableSelected {
        config: ConnectionConfig,
        table: String,
    },
    ConnectionRemoved,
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
            .map(|(id, config)| ConnectionNode {
                id,
                config,
                expanded: false,
                tables: TablesState::NotLoaded,
                load_task: None,
            })
            .collect();
        let next_id = nodes.len();
        Self {
            nodes,
            selected: None,
            next_id,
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

    fn toggle(&mut self, ix: usize, cx: &mut Context<Self>) {
        let node = &mut self.nodes[ix];
        node.expanded = !node.expanded;
        let needs_load = matches!(node.tables, TablesState::NotLoaded | TablesState::Failed(_));
        if node.expanded && needs_load {
            self.load_tables(ix, cx);
        }
    }

    fn load_tables(&mut self, ix: usize, cx: &mut Context<Self>) {
        let config = self.nodes[ix].config.clone();
        let id = self.nodes[ix].id;
        self.nodes[ix].tables = TablesState::Loading;
        let task = cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    db::connect(&config).and_then(|mut driver| driver.list_tables())
                })
                .await;
            this.update(cx, |this, cx| {
                if let Some(node) = this.nodes.iter_mut().find(|node| node.id == id) {
                    node.tables = match result {
                        Ok(tables) => TablesState::Loaded(tables),
                        Err(error) => TablesState::Failed(error.to_string()),
                    };
                }
                cx.notify();
            })
            .ok();
        });
        self.nodes[ix].load_task = Some(task);
    }

    fn save(&self) {
        let configs: Vec<ConnectionConfig> =
            self.nodes.iter().map(|node| node.config.clone()).collect();
        if let Err(error) = storage::save_connections(&configs) {
            log::error!("bağlantılar kaydedilemedi: {error}");
        }
    }

    fn confirm_remove(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let node = &self.nodes[ix];
        let id = node.id;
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
                this.update(cx, |this, cx| {
                    if let Some(ix) = this.nodes.iter().position(|node| node.id == id) {
                        this.remove_connection(ix, cx);
                    }
                })
                .ok();
            }
        })
        .detach();
    }

    fn remove_connection(&mut self, ix: usize, cx: &mut Context<Self>) {
        self.nodes.remove(ix);
        self.selected = None;
        self.save();
        cx.emit(SidebarEvent::ConnectionRemoved);
        cx.notify();
    }
}

impl Render for Sidebar {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .w(px(250.))
            .bg(rgb(0x252526))
            .border_color(rgb(0x3c3c3c))
            .border_r_1()
            .child(div().px_2().child("Bağlantılar"))
            .children(self.nodes.iter().enumerate().map(|(ix, node)| {
                let is_selected = self.selected == Some(ix);
                let chevron = if node.expanded { "▾" } else { "▸" };

                let delete_button = div()
                    .id(("delete", ix))
                    .px_1()
                    .text_color(rgb(0x808080))
                    .invisible()
                    .group_hover("connection-row", |style| style.visible())
                    .hover(|style| style.text_color(rgb(0xf48771)))
                    .child("×")
                    .on_click(cx.listener(move |this, _event, window, cx| {
                        cx.stop_propagation();
                        this.confirm_remove(ix, window, cx);
                    }));

                let row = div()
                    .id(ix)
                    .group("connection-row")
                    .flex()
                    .flex_row()
                    .justify_between()
                    .px_2()
                    .py_1()
                    .cursor_pointer()
                    .child(format!(
                        "{chevron} {} ({})",
                        node.config.name, node.config.kind
                    ))
                    .child(delete_button)
                    .when(is_selected, |row| row.bg(rgb(0x094771)))
                    .when(!is_selected, |row| {
                        row.hover(|style| style.bg(rgb(0x2a2d2e)))
                    })
                    .on_click(cx.listener(move |this, _event, _window, cx| {
                        this.selected = Some(ix);
                        this.toggle(ix, cx);
                        let config = this.nodes[ix].config.clone();
                        cx.emit(SidebarEvent::ConnectionSelected(config));
                        cx.notify();
                    }));

                div()
                    .flex()
                    .flex_col()
                    .child(row)
                    .when(node.expanded, |this| {
                        this.child(render_tables(ix, &node.tables, cx))
                    })
            }))
    }
}

fn render_tables(node_ix: usize, tables: &TablesState, cx: &Context<Sidebar>) -> AnyElement {
    match tables {
        TablesState::NotLoaded => div().into_any_element(),
        TablesState::Loading => div()
            .pl_6()
            .text_color(rgb(0x808080))
            .child("Yükleniyor...")
            .into_any_element(),
        TablesState::Loaded(names) => div()
            .flex()
            .flex_col()
            .children(names.iter().enumerate().map(|(table_ix, name)| {
                let table = name.clone();
                div()
                    .id(format!("table-{node_ix}-{table_ix}"))
                    .pl_6()
                    .cursor_pointer()
                    .hover(|style| style.bg(rgb(0x2a2d2e)))
                    .child(name.clone())
                    .on_click(cx.listener(move |this, _event, _window, cx| {
                        let config = this.nodes[node_ix].config.clone();
                        cx.emit(SidebarEvent::TableSelected {
                            config,
                            table: table.clone(),
                        });
                    }))
            }))
            .into_any_element(),
        TablesState::Failed(error) => div()
            .pl_6()
            .text_color(rgb(0xf48771))
            .child(error.clone())
            .into_any_element(),
    }
}
