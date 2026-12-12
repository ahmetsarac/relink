//! Bir hücrenin değerini büyük bir pencerede düzenlemek (ya da yalnızca okumak) için.
//!
//! Grid'deki küçük kutu tek satırlık kısa değerler için yeterli. Çok satırlı metin, uzun
//! açıklamalar ve JSON için bu pencere açılır: içinde düz metin modunda `CodeEditor` var
//! (satır numaraları, geri al / yinele, yatay kaydırma), altta NULL seçeneği ve JSON'u
//! biçimlendirme düğmesi.

use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, KeyBinding, Subscription, Window,
    actions, div, prelude::*, px,
};

use crate::code_editor::{CodeEditor, CodeEditorEvent};
use crate::theme;

actions!(value_editor, [Close]);

const CONTEXT: &str = "ValueEditor";

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([KeyBinding::new("escape", Close, Some(CONTEXT))]);
}

pub enum ValueEditorEvent {
    /// Yeni değer (`None` = NULL).
    Apply(Option<String>),
    Cancel,
}

pub struct ValueEditor {
    column: String,
    data_type: String,
    editor: Entity<CodeEditor>,
    is_null: bool,
    read_only: bool,
    /// Kısa bilgi ya da hata: (mesaj, hata mı).
    message: Option<(String, bool)>,
    /// Açılınca odak editöre verilsin (açan yerde `Window` olmayabilir, çizimde var).
    focus_pending: bool,
    /// Editördeki son bilinen metin: değişince (yazı yazılınca) NULL işareti kalkar.
    last_text: String,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<ValueEditorEvent> for ValueEditor {}

impl ValueEditor {
    /// `value`: `None` = NULL. `read_only`: yalnızca bakmak için (Uygula yok).
    pub fn new(
        column: String,
        data_type: String,
        value: Option<String>,
        read_only: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        let is_null = value.is_none();
        let editor = cx.new(|cx| {
            let mut editor = CodeEditor::new(cx).plain(if read_only {
                "(boş)"
            } else {
                "Değeri yazın; ⌘↵ uygular, Esc kapatır"
            });
            editor.set_text(value.as_deref().unwrap_or(""), 0, cx);
            editor
        });
        // ⌘↵ (editörün "çalıştır" kısayolu) burada "Uygula" demek.
        let run = cx.subscribe(&editor, |this, _editor, event, cx| match event {
            CodeEditorEvent::Run => this.apply(cx),
        });
        // Editör her değiştiğinde (imleç hareketi dahil) haber verir; metin gerçekten
        // değiştiyse kullanıcı bir değer yazıyordur: NULL olmaktan çıkar.
        let edited = cx.observe(&editor, |this, editor, cx| {
            let text = editor.read(cx).text();
            if text != this.last_text {
                this.last_text = text.to_string();
                if this.is_null {
                    this.is_null = false;
                    cx.notify();
                }
            }
        });
        Self {
            column,
            data_type,
            editor,
            is_null,
            read_only,
            message: None,
            focus_pending: true,
            last_text: value.unwrap_or_default(),
            _subscriptions: vec![run, edited],
        }
    }

    fn apply(&mut self, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        let value = (!self.is_null).then(|| self.editor.read(cx).text().to_string());
        cx.emit(ValueEditorEvent::Apply(value));
    }

    fn close(&mut self, _: &Close, _window: &mut Window, cx: &mut Context<Self>) {
        cx.emit(ValueEditorEvent::Cancel);
    }

    fn toggle_null(&mut self, cx: &mut Context<Self>) {
        self.is_null = !self.is_null;
        cx.notify();
    }

    /// JSON'u girintili biçime çevirir (anahtar sırası korunur). Geri alınabilir.
    fn format_json(&mut self, cx: &mut Context<Self>) {
        let text = self.editor.read(cx).text().to_string();
        match serde_json::from_str::<serde_json::Value>(&text) {
            Ok(value) => {
                let pretty = serde_json::to_string_pretty(&value).unwrap_or(text);
                self.editor
                    .update(cx, |editor, cx| editor.replace_all(&pretty, cx));
                self.is_null = false;
                self.message = None;
            }
            Err(error) => self.message = Some((format!("Geçerli JSON değil: {error}"), true)),
        }
        cx.notify();
    }

    /// JSON'u tek satıra indirir (boşluklar atılır).
    fn compact_json(&mut self, cx: &mut Context<Self>) {
        let text = self.editor.read(cx).text().to_string();
        match serde_json::from_str::<serde_json::Value>(&text) {
            Ok(value) => {
                let compact = value.to_string();
                self.editor
                    .update(cx, |editor, cx| editor.replace_all(&compact, cx));
                self.message = None;
            }
            Err(error) => self.message = Some((format!("Geçerli JSON değil: {error}"), true)),
        }
        cx.notify();
    }
}

impl Focusable for ValueEditor {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.editor.read(cx).focus_handle(cx)
    }
}

fn button(id: &'static str, label: &'static str) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .h(px(28.))
        .px_3()
        .flex()
        .items_center()
        .rounded_md()
        .border_1()
        .border_color(theme::line_strong())
        .bg(theme::bg_raised())
        .text_xs()
        .cursor_pointer()
        .hover(|style| style.bg(theme::hover()))
        .child(label)
}

impl Render for ValueEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.focus_pending) {
            let focus = self.editor.read(cx).focus_handle(cx);
            window.focus(&focus, cx);
        }

        let text = self.editor.read(cx).text();
        let stats = format!(
            "{} karakter, {} satır",
            text.chars().count(),
            text.lines().count().max(1)
        );
        let looks_like_json = {
            let trimmed = text.trim_start();
            trimmed.starts_with('{') || trimmed.starts_with('[')
        };

        let header = div()
            .h(px(44.))
            .flex_shrink_0()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .px_4()
            .border_b_1()
            .border_color(theme::line())
            .child(
                div()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(self.column.clone()),
            )
            .when(!self.data_type.is_empty(), |header| {
                header.child(
                    div()
                        .text_xs()
                        .font_family(theme::DATA_FONT)
                        .text_color(theme::text_faint())
                        .child(self.data_type.clone()),
                )
            })
            .when(self.read_only, |header| {
                header.child(
                    div()
                        .text_xs()
                        .text_color(theme::text_faint())
                        .child("salt okunur"),
                )
            })
            .child(div().flex_1())
            .child(
                div()
                    .id("value-editor-close")
                    .size(px(26.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_md()
                    .text_color(theme::text_muted())
                    .cursor_pointer()
                    .hover(|style| style.bg(theme::hover()))
                    .on_click(cx.listener(|_this, _, _, cx| cx.emit(ValueEditorEvent::Cancel)))
                    .child("×"),
            );

        let body = div()
            .flex_1()
            .min_h_0()
            .relative()
            .child(
                div()
                    .size_full()
                    .when(self.is_null, |body| body.opacity(0.35))
                    .child(self.editor.clone()),
            )
            .when(self.is_null, |body| {
                body.child(
                    div()
                        .absolute()
                        .top(px(10.))
                        .right(px(14.))
                        .px_2()
                        .py_1()
                        .rounded_md()
                        .bg(theme::bg_raised())
                        .text_xs()
                        .text_color(theme::text_muted())
                        .child("NULL kaydedilecek; yazıya dönmek için NULL'u kaldırın"),
                )
            });

        let mut footer = div()
            .h(px(48.))
            .flex_shrink_0()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .px_4()
            .border_t_1()
            .border_color(theme::line())
            .text_xs();

        if !self.read_only {
            let is_null = self.is_null;
            footer = footer.child(
                div()
                    .id("value-null")
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_null(cx)))
                    .child(
                        div()
                            .size(px(14.))
                            .rounded_sm()
                            .border_1()
                            .border_color(if is_null {
                                theme::accent()
                            } else {
                                theme::line_strong()
                            })
                            .when(is_null, |check| check.bg(theme::accent()))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_color(theme::text_on_accent())
                            .when(is_null, |check| check.child("✓")),
                    )
                    .child("NULL"),
            );
        }
        if looks_like_json && !self.is_null {
            footer = footer.child(
                button("json-format", "JSON'u biçimlendir")
                    .on_click(cx.listener(|this, _, _, cx| this.format_json(cx))),
            );
            if !self.read_only {
                footer = footer.child(
                    button("json-compact", "Tek satıra indir")
                        .on_click(cx.listener(|this, _, _, cx| this.compact_json(cx))),
                );
            }
        }
        footer = footer
            .children(self.message.as_ref().map(|(text, error)| {
                div()
                    .truncate()
                    .text_color(if *error {
                        theme::danger()
                    } else {
                        theme::text_muted()
                    })
                    .child(text.clone())
            }))
            .child(div().flex_1())
            .child(div().text_color(theme::text_faint()).child(stats));

        if self.read_only {
            footer =
                footer
                    .child(button("value-close", "Kapat").on_click(
                        cx.listener(|_this, _, _, cx| cx.emit(ValueEditorEvent::Cancel)),
                    ));
        } else {
            footer = footer
                .child(
                    button("value-cancel", "Vazgeç")
                        .on_click(cx.listener(|_this, _, _, cx| cx.emit(ValueEditorEvent::Cancel))),
                )
                .child(
                    div()
                        .id("value-apply")
                        .h(px(28.))
                        .px_3()
                        .flex()
                        .items_center()
                        .gap_2()
                        .rounded_md()
                        .bg(theme::accent())
                        .text_color(theme::text_on_accent())
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .cursor_pointer()
                        .hover(|style| style.bg(theme::accent_hover()))
                        .on_click(cx.listener(|this, _, _, cx| this.apply(cx)))
                        .child("Uygula")
                        .child(div().opacity(0.7).child("⌘↵")),
                );
        }

        div()
            .key_context(CONTEXT)
            .on_action(cx.listener(Self::close))
            .w(px(780.))
            .h(px(520.))
            .max_w(gpui::relative(0.92))
            .max_h(gpui::relative(0.9))
            .flex()
            .flex_col()
            .overflow_hidden()
            .rounded_lg()
            .border_1()
            .border_color(theme::line_strong())
            .bg(theme::bg_panel())
            .shadow_lg()
            .child(header)
            .child(body)
            .child(footer)
    }
}
