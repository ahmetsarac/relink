mod app_info;
mod connection;
mod db;
mod sidebar;
mod storage;

use sidebar::Sidebar;

use app_info::{APP_ID, APP_NAME, APP_VERSION};
use gpui::{
    AnyElement, App, Bounds, Context, Entity, Subscription, Task, TitlebarOptions, Window,
    WindowBounds, WindowOptions, div, prelude::*, px, rgb, size,
};
use gpui_platform::application;

use crate::{connection::ConnectionConfig, db::QueryResult, sidebar::SidebarEvent};

enum TablesState {
    Idle,                // henüz bir şey istenmedi
    Loading,             // istendi, bekleniyor
    Loaded(Vec<String>), // geldi
    Failed(String),      // hata oldu (mesajıyla birlikte)
}

enum DataState {
    Idle,
    Loading,
    Loaded(QueryResult),
    Failed(String),
}

/// Ana pencerenin kök görünümü. İleride sidebar, sorgu editörü vb. buraya gelecek.
struct RootView {
    sidebar: Entity<Sidebar>,
    selected: Option<ConnectionConfig>,
    _subscriptions: Vec<Subscription>,
    tables: TablesState,
    /// Devam eden tablo yükleme görevi. Yeni bir görev yazıldığında eskisi silinir ve iptal olur.
    load_task: Option<Task<()>>,
    data: DataState,
    data_task: Option<Task<()>>,
}

impl RootView {
    fn new(cx: &mut Context<Self>) -> Self {
        // 1) sidebar'ı oluştur: cx.new(...)
        let sidebar = cx.new(|_| Sidebar::new());
        // 2) ona abone ol: cx.subscribe(&sidebar, ...) → sonucu bir değişkende tut
        let subscription = cx.subscribe(&sidebar, |this, _sidebar, event, cx| match event {
            SidebarEvent::ConnectionSelected(connection) => {
                this.selected = Some(connection.clone());
                this.tables = TablesState::Loading;
                let config = connection.clone();
                this.load_task = Some(cx.spawn(async move |this, cx| {
                    let result = cx
                        .background_spawn(async move {
                            db::connect(&config).and_then(|mut driver| driver.list_tables())
                        })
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
            data: DataState::Idle,
            data_task: None,
        }
    }

    fn load_table(&mut self, table: String, cx: &mut Context<Self>) {
        let Some(config) = self.selected.clone() else {
            return;
        };
        let sql = format!("SELECT * FROM \"{}\" LIMIT 200", table.replace('"', "\"\""));
        self.data = DataState::Loading;
        self.data_task = Some(cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    db::connect(&config).and_then(|mut driver| driver.query(&sql))
                })
                .await;
            this.update(cx, |this, cx| {
                this.data = match result {
                    Ok(data) => DataState::Loaded(data),
                    Err(error) => DataState::Failed(error.to_string()),
                };
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn render_tables(&self, cx: &mut Context<Self>) -> AnyElement {
        match &self.tables {
            TablesState::Idle => div().into_any_element(),
            TablesState::Loading => div().child("Yükleniyor...").into_any_element(),
            TablesState::Loaded(tables) => div()
                .flex()
                .flex_col()
                .children(tables.iter().enumerate().map(|(ix, table)| {
                    let name = table.clone();
                    div()
                        .id(ix)
                        .pl_4()
                        .cursor_pointer()
                        .hover(|style| style.bg(rgb(0x2a2d2e)))
                        .child(table.clone())
                        .on_click(cx.listener(move |this, _event, _window, cx| {
                            this.load_table(name.clone(), cx);
                        }))
                }))
                .into_any_element(),
            TablesState::Failed(error) => div()
                .text_color(rgb(0xf48771))
                .child(error.clone())
                .into_any_element(),
        }
    }

    fn render_data(&self) -> AnyElement {
        match &self.data {
            DataState::Idle => div().into_any_element(),
            DataState::Loading => div().child("Veri yukleniyor...").into_any_element(),
            DataState::Loaded(result) => div()
                .child(format!(
                    "{} sutun {} satir",
                    result.columns.len(),
                    result.rows.len()
                ))
                .into_any_element(),
            DataState::Failed(error) => div()
                .text_color(rgb(0xf48771))
                .child(error.clone())
                .into_any_element(),
        }
    }
}

impl Render for RootView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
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
                            .child(self.render_tables(cx))
                            .child(self.render_data()),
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
