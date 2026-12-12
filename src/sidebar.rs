use gpui::prelude::FluentBuilder;
use gpui::{
    Context, EventEmitter, IntoElement, ParentElement, Render, Styled, Window, div, px, rgb,
};
use gpui::{InteractiveElement, StatefulInteractiveElement};

use crate::connection::ConnectionConfig;
use crate::connection::DbKind;
use crate::storage;

pub struct Sidebar {
    connections: Vec<ConnectionConfig>,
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
        Self {
            connections,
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
}

impl Render for Sidebar {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .w(px(250.))
            .bg(rgb(0x252526))
            .border_color(rgb(0x3c3c3c))
            .border_r_1()
            .child(div().px_2().child("Bağlantılar"))
            .children(self.connections.iter().enumerate().map(|(ix, connection)| {
                let is_selected = self.selected == Some(ix);
                div()
                    .px_2()
                    .py_1()
                    .id(ix)
                    .child(format!("{} ({})", connection.name, connection.kind))
                    .on_click(cx.listener(move |this, _event, _window, cx| {
                        this.selected = Some(ix);
                        let connection = this.connections[ix].clone();
                        cx.emit(SidebarEvent::ConnectionSelected(connection));
                        cx.notify();
                    }))
                    .cursor_pointer()
                    .when(is_selected, |row| row.bg(rgb(0x094771)))
                    .when(!is_selected, |row| {
                        row.hover(|style| style.bg(rgb(0x2a2d2e)))
                    })
            }))
    }
}
