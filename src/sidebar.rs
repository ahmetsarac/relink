use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, AppContext, Context, EventEmitter, IntoElement, ParentElement, Render, Styled,
    Task, Window, div, px, rgb,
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
    config: ConnectionConfig,
    expanded: bool,
    tables: TablesState,
    load_task: Option<Task<()>>,
}

pub struct Sidebar {
    nodes: Vec<ConnectionNode>,
    selected: Option<usize>,
}

pub enum SidebarEvent {
    ConnectionSelected(ConnectionConfig),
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
        let nodes = connections
            .into_iter()
            .map(|config| ConnectionNode {
                config,
                expanded: false,
                tables: TablesState::NotLoaded,
                load_task: None,
            })
            .collect();
        Self {
            nodes,
            selected: None,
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
        self.nodes[ix].tables = TablesState::Loading;
        let task = cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    db::connect(&config).and_then(|mut driver| driver.list_tables())
                })
                .await;
            this.update(cx, |this, cx| {
                if let Some(node) = this.nodes.get_mut(ix) {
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

                let row = div()
                    .id(ix)
                    .px_2()
                    .py_1()
                    .cursor_pointer()
                    .child(format!(
                        "{chevron} {} ({})",
                        node.config.name, node.config.kind
                    ))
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
                        this.child(render_tables(&node.tables))
                    })
            }))
    }
}

fn render_tables(tables: &TablesState) -> AnyElement {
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
            .children(names.iter().map(|name| div().pl_6().child(name.clone())))
            .into_any_element(),
        TablesState::Failed(error) => div()
            .pl_6()
            .text_color(rgb(0xf48771))
            .child(error.clone())
            .into_any_element(),
    }
}
