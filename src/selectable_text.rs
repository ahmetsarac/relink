//! Salt okunur ama fareyle seçilip kopyalanabilen metin. Uzun satırlar alta kayar.
//!
//! Sürükleyerek seçilir; çift tık kelimeyi, üç tık tümünü seçer. ⌘C seçileni kopyalar.

use std::ops::Range;

use gpui::{
    App, ClipboardItem, Context, CursorStyle, FocusHandle, HighlightStyle, KeyBinding, MouseButton,
    MouseDownEvent, MouseMoveEvent, SharedString, StyledText, TextLayout, Window, actions, canvas,
    div, prelude::*,
};

use crate::theme;

actions!(selectable_text, [Copy, SelectAll]);

const CONTEXT: &str = "SelectableText";

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("cmd-c", Copy, Some(CONTEXT)),
        KeyBinding::new("cmd-a", SelectAll, Some(CONTEXT)),
    ]);
}

pub struct SelectableText {
    text: SharedString,
    focus: FocusHandle,
    /// Seçimin başladığı ve şu an bulunduğu yer (bayt). Geriye doğru seçimde
    /// `head`, `anchor`dan küçüktür.
    anchor: usize,
    head: usize,
    /// Fare basılı, seçim sürüyor.
    selecting: bool,
}

impl SelectableText {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            text: SharedString::default(),
            focus: cx.focus_handle(),
            anchor: 0,
            head: 0,
            selecting: false,
        }
    }

    /// Metin değiştiyse eski seçim anlamsızdır, sıfırlanır.
    pub fn set_text(&mut self, text: &str) {
        if self.text.as_ref() != text {
            self.text = text.to_string().into();
            self.anchor = 0;
            self.head = 0;
            self.selecting = false;
        }
    }

    fn selection(&self) -> Range<usize> {
        self.anchor.min(self.head)..self.anchor.max(self.head)
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(selected) = self.text.get(self.selection()).filter(|s| !s.is_empty()) {
            cx.write_to_clipboard(ClipboardItem::new_string(selected.to_string()));
        }
    }

    fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        self.anchor = 0;
        self.head = self.text.len();
        cx.notify();
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, layout: &TextLayout, cx: &mut Context<Self>) {
        let index = index_at(layout, event.position, self.text.len());
        let range = match event.click_count {
            1 => index..index,
            2 => word_at(&self.text, index),
            _ => 0..self.text.len(),
        };
        self.selecting = event.click_count == 1;
        self.anchor = range.start;
        self.head = range.end;
        cx.notify();
    }

    fn mouse_move(&mut self, event: &MouseMoveEvent, layout: &TextLayout, cx: &mut Context<Self>) {
        if !self.selecting {
            return;
        }
        // Düğme pencerenin dışında bırakılmış olabilir.
        if event.pressed_button != Some(MouseButton::Left) {
            self.selecting = false;
            return;
        }
        self.head = index_at(layout, event.position, self.text.len());
        cx.notify();
    }
}

/// Ekrandaki noktaya en yakın bayt konumu.
fn index_at(layout: &TextLayout, position: gpui::Point<gpui::Pixels>, len: usize) -> usize {
    if position.y > layout.bounds().bottom() {
        return len;
    }
    let (Ok(index) | Err(index)) = layout.index_for_position(position);
    index.min(len)
}

/// `index`teki kelime: harf, rakam ve `_`. Kelime değilse tek karakter.
fn word_at(text: &str, index: usize) -> Range<usize> {
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    let (before, after) = text.split_at(index);
    let start = index
        - before
            .chars()
            .rev()
            .take_while(|c| is_word(*c))
            .map(char::len_utf8)
            .sum::<usize>();
    let end = index
        + after
            .chars()
            .take_while(|c| is_word(*c))
            .map(char::len_utf8)
            .sum::<usize>();
    if start == end {
        index..index + after.chars().next().map_or(0, char::len_utf8)
    } else {
        start..end
    }
}

impl Render for SelectableText {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let selection = self.selection();
        // Odak başka yere geçince seçim boyanmaz.
        let highlight = (!selection.is_empty() && self.focus.is_focused(window)).then(|| {
            (
                selection,
                HighlightStyle {
                    background_color: Some(theme::text_selection().into()),
                    ..Default::default()
                },
            )
        });
        let text = StyledText::new(self.text.clone()).with_highlights(highlight);
        let down_layout = text.layout().clone();
        let move_layout = text.layout().clone();
        let this = cx.entity();

        div()
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::select_all))
            .relative()
            .cursor(CursorStyle::IBeam)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event, _, cx| this.mouse_down(event, &down_layout, cx)),
            )
            .child(text)
            // Fare hareketi pencere genelinde dinlenir: sürüklerken metnin dışına
            // çıkılsa da seçim sürsün.
            .child(
                canvas(
                    |_, _, _| (),
                    move |_, _, window, _| {
                        window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                            if phase.bubble() {
                                this.update(cx, |this, cx| {
                                    this.mouse_move(event, &move_layout, cx)
                                });
                            }
                        });
                    },
                )
                .absolute()
                .size_0(),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::word_at;

    #[test]
    fn double_click_selects_the_word() {
        let text = "near \"müşteri_id\": hata";
        let word = |index| &text[word_at(text, index)];
        assert_eq!(word(0), "near");
        assert_eq!(word(4), "near");
        assert_eq!(word(text.find("teri").unwrap()), "müşteri_id");
        assert_eq!(word(text.find(':').unwrap()), ":");
        assert_eq!(word(text.len()), "hata");
        assert_eq!(word_at("", 0), 0..0);
    }
}
