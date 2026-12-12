mod app_info;
mod connection;
mod sidebar;
mod sqlite;
mod storage;

use sidebar::Sidebar;

use app_info::{APP_ID, APP_NAME, APP_VERSION};
use gpui::{
    AnyElement, App, Bounds, Context, Entity, Subscription, Task, TitlebarOptions, Window,
    WindowBounds, WindowOptions, div, prelude::*, px, rgb, size,
};
use gpui_platform::application;

use crate::{connection::ConnectionConfig, sidebar::SidebarEvent};

enum TablesState {
    Idle,                // henüz bir şey istenmedi
    Loading,             // istendi, bekleniyor
    Loaded(Vec<String>), // geldi
    Failed(String),      // hata oldu (mesajıyla birlikte)
}

/// Ana pencerenin kök görünümü. İleride sidebar, sorgu editörü vb. buraya gelecek.
struct RootView {
    sidebar: Entity<Sidebar>,
    selected: Option<ConnectionConfig>,
    _subscriptions: Vec<Subscription>,
    tables: TablesState,
    /// Devam eden tablo yükleme görevi. Yeni bir görev yazıldığında eskisi silinir ve iptal olur.
    load_task: Option<Task<()>>,
}

impl RootView {
    fn new(cx: &mut Context<Self>) -> Self {
        // 1) sidebar'ı oluştur: cx.new(...)
        let sidebar = cx.new(|_| Sidebar::new());
        // 2) ona abone ol: cx.subscribe(&sidebar, ...) → sonucu bir değişkende tut
        let subscription = cx.subscribe(&sidebar, |this, _sidebar, event, cx| match event {
            SidebarEvent::ConnectionSelected(connection) => {
                this.selected = Some(connection.clone());
                if let Some(path) = connection.path.clone() {
                    this.tables = TablesState::Loading;
                    this.load_task = Some(cx.spawn(async move |this, cx| {
                        let result = cx
                            .background_spawn(async move { crate::sqlite::list_tables(&path) })
                            .await;
                        this.update(cx, |this, cx| {
                            this.tables = match result {
                                Ok(tables) => TablesState::Loaded(tables),
                                Err(error) => TablesState::Failed(error.to_string()),
                            };
                            cx.notify();
                        })
                        .ok();
                    }));
                } else {
                    this.tables = TablesState::Idle;
                    this.load_task = None;
                }
                cx.notify();
            }
        });
        // 3) Self { ... } döndür
        Self {
            sidebar,
            selected: None,
            _subscriptions: vec![subscription],
            tables: TablesState::Idle,
            load_task: None,
        }
    }

    fn render_tables(&self) -> AnyElement {
        match &self.tables {
            TablesState::Idle => div().into_any_element(),
            TablesState::Loading => div().child("Yükleniyor...").into_any_element(),
            TablesState::Loaded(tables) => div()
                .flex()
                .flex_col()
                .children(tables.iter().map(|table| div().pl_4().child(table.clone())))
                .into_any_element(),
            TablesState::Failed(error) => div()
                .text_color(rgb(0xf48771))
                .child(error.clone())
                .into_any_element(),
        }
    }
}

impl Render for RootView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(0x1e1e1e))
            .text_color(rgb(0xd4d4d4))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_1()
                    .child(self.sidebar.clone())
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .px_2()
                            .child(match &self.selected {
                                Some(connection) => {
                                    format!("{} — {}", connection.name, connection.kind)
                                }
                                None => "Bir bağlantı seçin".to_string(),
                            })
                            .child(self.render_tables()),
                    ),
            )
            .child(
                div()
                    .h(px(24.))
                    .border_color(rgb(0x3c3c3c))
                    .border_t_1()
                    .px_2()
                    .child(format!("v{APP_VERSION}")),
            )
    }
}

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    application().run(|cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(1200.), px(800.)), cx);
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
            |_, cx| cx.new(|cx| RootView::new(cx)),
        )
        .detach_and_log_err(cx);
        cx.activate(true);
    });
}
