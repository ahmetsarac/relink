mod app_info;
mod assets;
mod connection;
mod db;
mod new_connection_dialog;
mod sidebar;
mod storage;
mod text_input;

use new_connection_dialog::{DialogEvent, NewConnectionDialog};
use sidebar::Sidebar;

use app_info::{APP_ID, APP_NAME, APP_VERSION};
use gpui::{
    AnyElement, App, Bounds, Context, Entity, Subscription, Task, TitlebarOptions, Window,
    WindowBounds, WindowOptions, div, prelude::*, px, rgb, rgba, size,
};
use gpui_platform::application;

use crate::{connection::ConnectionConfig, db::QueryResult, sidebar::SidebarEvent};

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
    data: DataState,
    data_task: Option<Task<()>>,
    dialog: Option<Entity<NewConnectionDialog>>,
    dialog_subscription: Option<Subscription>,
}

impl RootView {
    fn new(cx: &mut Context<Self>) -> Self {
        // 1) sidebar'ı oluştur: cx.new(...)
        let sidebar = cx.new(|_| Sidebar::new());
        // 2) ona abone ol: cx.subscribe(&sidebar, ...) → sonucu bir değişkende tut
        let subscription = cx.subscribe(&sidebar, |this, _sidebar, event, cx| match event {
            SidebarEvent::ConnectionSelected(connection) => {
                this.selected = Some(connection.clone());
                cx.notify();
            }
            SidebarEvent::AddConnectionRequested => this.open_dialog(None, cx),
            SidebarEvent::EditConnectionRequested { id, config } => {
                this.open_dialog(Some((*id, config.clone())), cx)
            }
            SidebarEvent::ConnectionRemoved => {
                this.selected = None;
                this.data = DataState::Idle;
                this.data_task = None;
                cx.notify();
            }
            SidebarEvent::TableSelected { config, table } => {
                this.selected = Some(config.clone());
                this.load_table(table.clone(), cx);
            }
        });
        // 3) Self { ... } döndür
        Self {
            sidebar,
            selected: None,
            _subscriptions: vec![subscription],
            data: DataState::Idle,
            data_task: None,
            dialog: None,
            dialog_subscription: None,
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
                // Sağ taraf eski ayara göre yüklenmiş olabilir; temizle.
                this.selected = None;
                this.data = DataState::Idle;
                this.data_task = None;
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
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .relative()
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
            .when_some(self.dialog.clone(), |root, dialog| {
                root.child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(rgba(0x00000099))
                        .occlude()
                        .child(dialog),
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
