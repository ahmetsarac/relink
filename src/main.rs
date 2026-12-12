mod app_info;
mod connection;
mod sidebar;

use sidebar::Sidebar;

use app_info::{APP_ID, APP_NAME, APP_VERSION};
use gpui::{
    App, Bounds, Context, Entity, TitlebarOptions, Window, WindowBounds, WindowOptions, div,
    prelude::*, px, rgb, size,
};
use gpui_platform::application;

/// Ana pencerenin kök görünümü. İleride sidebar, sorgu editörü vb. buraya gelecek.
struct RootView {
    sidebar: Entity<Sidebar>,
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
                    .child(div().flex_1().child(APP_NAME)),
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
            |_, cx| {
                let sidebar = cx.new(|_| Sidebar::new());
                cx.new(|_| RootView { sidebar })
            },
        )
        .detach_and_log_err(cx);
        cx.activate(true);
    });
}
