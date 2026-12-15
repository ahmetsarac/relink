//! Kopyala düğmesi (yalnızca ikon): verilen metni panoya koyar, kısa süre onay işareti olur.
//! Hata mesajlarının yanında kullanılır.

use std::time::Duration;

use gpui::{App, ClipboardItem, ElementId, IntoElement, Window, div, prelude::*, px, svg};

use crate::assets::icon;
use crate::selectable_text::SelectableText;
use crate::theme;
use crate::tooltip::text_tooltip;

#[derive(IntoElement)]
pub struct CopyButton {
    id: ElementId,
    text: String,
}

impl CopyButton {
    pub fn new(id: impl Into<ElementId>, text: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            text: text.into(),
        }
    }
}

impl RenderOnce for CopyButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        // En son kopyalanan metin. Metnin kendisi tutulur ki araya yeni bir hata
        // girerse düğme onun için onay işareti göstermesin.
        let copied = window.use_keyed_state(self.id.clone(), cx, |_, _| None::<String>);
        let just_copied = copied.read(cx).as_ref() == Some(&self.text);
        let text = self.text;
        let (icon, color) = if just_copied {
            (icon::CHECK, theme::success())
        } else {
            (icon::COPY, theme::text())
        };

        div()
            .id(self.id)
            .flex_none()
            .size(px(24.))
            .flex()
            .items_center()
            .justify_center()
            .rounded_md()
            .border_1()
            .border_color(theme::line_strong())
            .bg(theme::bg_raised())
            .cursor_pointer()
            .hover(|style| style.bg(theme::hover()))
            .tooltip(text_tooltip("Kopyala"))
            .on_click(move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                copied.update(cx, |copied, cx| {
                    *copied = Some(text.clone());
                    cx.notify();
                    cx.spawn(async move |copied, cx| {
                        cx.background_executor()
                            .timer(Duration::from_millis(1500))
                            .await;
                        copied
                            .update(cx, |copied, cx| {
                                *copied = None;
                                cx.notify();
                            })
                            .ok();
                    })
                    .detach();
                });
            })
            .child(svg().path(icon).size(px(14.)).text_color(color))
    }
}

/// Kırmızı, fareyle seçilebilen hata metni ve sağ üst köşede "Kopyala" düğmesi.
#[derive(IntoElement)]
pub struct ErrorMessage {
    id: ElementId,
    error: String,
}

pub fn error_message(id: impl Into<ElementId>, error: &str) -> ErrorMessage {
    ErrorMessage {
        id: id.into(),
        error: error.to_string(),
    }
}

impl RenderOnce for ErrorMessage {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let text = window.use_keyed_state(self.id.clone(), cx, |_, cx| SelectableText::new(cx));
        text.update(cx, |text, _| text.set_text(&self.error));
        div()
            .flex()
            .flex_row()
            .w_full()
            .items_start()
            // Metin kısa da olsa düğme hep sağ üst köşede durur.
            .justify_between()
            .gap_3()
            .child(div().min_w_0().text_color(theme::danger()).child(text))
            .child(CopyButton::new(self.id, self.error))
    }
}
