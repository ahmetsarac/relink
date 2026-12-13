//! Üzerine gelince açılan küçük ipucu kutusu (kesilen adlar, sonuç sekmesinin SQL'i...).
//!
//! gpui'nin `.tooltip(...)`'ı bir görünüm (view) ister; bu, yalnızca metin gösteren en
//! basit görünüm.

use gpui::{
    AnyView, App, AppContext, Context, IntoElement, ParentElement, Render, SharedString, Styled,
    Window, div, px,
};

use crate::theme;

struct TextTooltip(SharedString);

impl Render for TextTooltip {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .max_w(px(520.))
            .px_2()
            .py_1()
            .rounded_md()
            .border_1()
            .border_color(theme::line_strong())
            .bg(theme::bg_raised())
            .text_xs()
            .text_color(theme::text())
            .child(self.0.clone())
    }
}

/// `.tooltip(text_tooltip("..."))` için.
pub fn text_tooltip(
    text: impl Into<SharedString>,
) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let text = text.into();
    move |_window, cx| cx.new(|_| TextTooltip(text.clone())).into()
}
