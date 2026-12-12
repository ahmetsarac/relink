use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, AppContext, Context, Div, Entity, EventEmitter, Focusable, InteractiveElement,
    IntoElement, ParentElement, PathPromptOptions, Render, Rgba, Stateful,
    StatefulInteractiveElement, Styled, Window, div, px, rgb,
};

use crate::connection::{ConnectionConfig, DbKind};
use crate::text_input::TextInput;

pub enum DialogEvent {
    Cancelled,
    Created(ConnectionConfig),
    Updated { id: usize, config: ConnectionConfig },
}

enum Step {
    ChooseKind,
    Form(DbKind),
}

pub struct NewConnectionDialog {
    step: Step,
    name_input: Entity<TextInput>,
    path_input: Entity<TextInput>,
    /// Kaydet'e basıldığında bulunan hata (boş ad, olmayan dosya...). Formun altında gösterilir.
    error: Option<String>,
    /// Düzenleme modunda: düzenlenen bağlantının id'si. Yeni bağlantıda `None`.
    editing: Option<usize>,
}

impl EventEmitter<DialogEvent> for NewConnectionDialog {}

impl NewConnectionDialog {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            step: Step::ChooseKind,
            name_input: cx.new(|cx| TextInput::new("Bağlantı adı", cx)),
            path_input: cx.new(|cx| TextInput::new("/yol/veritabani.db", cx)),
            error: None,
            editing: None,
        }
    }

    /// Var olan bir bağlantıyı düzenlemek için: tür seçimi atlanır, alanlar dolu gelir.
    pub fn edit(id: usize, config: &ConnectionConfig, cx: &mut Context<Self>) -> Self {
        let name = config.name.clone();
        let path = config.path.clone().unwrap_or_default();
        Self {
            step: Step::Form(config.kind.clone()),
            name_input: cx.new(|cx| TextInput::new("Bağlantı adı", cx).with_text(name)),
            path_input: cx.new(|cx| TextInput::new("/yol/veritabani.db", cx).with_text(path)),
            error: None,
            editing: Some(id),
        }
    }

    /// Alanları kontrol eder; her şey doğruysa `Created` olayını gönderir, değilse hatayı gösterir.
    fn submit(&mut self, cx: &mut Context<Self>) {
        let name = self.name_input.read(cx).text().trim().to_string();
        let path = self.path_input.read(cx).text().trim().to_string();

        let error = if name.is_empty() {
            Some("Bağlantı adı boş olamaz.".to_string())
        } else if path.is_empty() {
            Some("Bir veritabanı dosyası seçin.".to_string())
        } else if !std::path::Path::new(&path).is_file() {
            Some(format!("Dosya bulunamadı: {path}"))
        } else {
            None
        };

        if let Some(error) = error {
            self.error = Some(error);
            cx.notify();
            return;
        }

        let config = ConnectionConfig {
            name,
            kind: DbKind::Sqlite,
            path: Some(path),
        };
        match self.editing {
            Some(id) => cx.emit(DialogEvent::Updated { id, config }),
            None => cx.emit(DialogEvent::Created(config)),
        }
    }

    /// Native dosya seçiciyi açar; seçilen yolu yol kutusuna yazar. Ad boşsa dosya adını
    /// ad olarak da önerir.
    fn pick_file(&mut self, cx: &mut Context<Self>) {
        let answer = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Seç".into()),
        });
        let name_input = self.name_input.clone();
        let path_input = self.path_input.clone();

        cx.spawn(async move |_this, cx| {
            let Ok(Ok(Some(paths))) = answer.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let file_name = path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            let path_text = path.to_string_lossy().into_owned();

            cx.update(|cx| {
                path_input.update(cx, |input, cx| input.set_text(path_text, cx));
                name_input.update(cx, |input, cx| {
                    if input.text().is_empty() {
                        input.set_text(file_name, cx);
                    }
                });
            });
        })
        .detach();
    }

    fn render_sqlite_form(&self, cx: &Context<Self>) -> AnyElement {
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child("Ad")
            .child(self.name_input.clone())
            .child(div().mt_2().child("Dosya"))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap_2()
                    .child(div().flex_1().child(self.path_input.clone()))
                    .child(
                        button("pick-file", "📁")
                            .on_click(cx.listener(|this, _event, _window, cx| this.pick_file(cx))),
                    ),
            )
            .into_any_element()
    }

    fn render_kind_choice(&self, cx: &Context<Self>) -> AnyElement {
        let kinds = [DbKind::Sqlite, DbKind::Postgres, DbKind::MySql];
        div()
            .flex()
            .flex_col()
            .gap_2()
            .children(kinds.into_iter().enumerate().map(|(ix, kind)| {
                let enabled = matches!(kind, DbKind::Sqlite);
                div()
                    .id(("kind", ix))
                    .flex()
                    .flex_row()
                    .justify_between()
                    .px_3()
                    .py_2()
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(0x3c3c3c))
                    .child(kind.to_string())
                    .when(!enabled, |card| {
                        card.text_color(rgb(0x6a6a6a)).child("yakında")
                    })
                    .when(enabled, |card| {
                        card.cursor_pointer()
                            .hover(|style| style.bg(rgb(0x2a2d2e)))
                            .on_click(cx.listener(move |this, _event, window, cx| {
                                this.step = Step::Form(kind.clone());
                                // Form açılınca ilk kutuya odaklan, kullanıcı hemen yazabilsin.
                                this.name_input.focus_handle(cx).focus(window, cx);
                                cx.notify();
                            }))
                    })
            }))
            .into_any_element()
    }
}

fn button(id: &'static str, label: &'static str) -> Stateful<Div> {
    styled_button(id, label, rgb(0x3c3c3c), rgb(0x4a4a4a))
}

/// Ana eylem butonu (Kaydet gibi): mavi.
fn primary_button(id: &'static str, label: &'static str) -> Stateful<Div> {
    styled_button(id, label, rgb(0x0e639c), rgb(0x1177bb))
}

/// gpui bir elemana yalnızca BİR hover stili verilmesine izin verir; bu yüzden renkleri
/// parametre olarak alıp hover'ı tek yerde kuruyoruz.
fn styled_button(id: &'static str, label: &'static str, bg: Rgba, hover_bg: Rgba) -> Stateful<Div> {
    div()
        .id(id)
        .px_3()
        .py_1()
        .rounded_md()
        .bg(bg)
        .cursor_pointer()
        .hover(move |style| style.bg(hover_bg))
        .child(label)
}

impl Render for NewConnectionDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let editing = self.editing.is_some();
        let title = match &self.step {
            Step::ChooseKind => "Yeni bağlantı: tür seçin".to_string(),
            Step::Form(kind) if editing => format!("{kind} bağlantısını düzenle"),
            Step::Form(kind) => format!("Yeni {kind} bağlantısı"),
        };

        let body = match &self.step {
            Step::ChooseKind => self.render_kind_choice(cx),
            Step::Form(DbKind::Sqlite) => self.render_sqlite_form(cx),
            Step::Form(kind) => div()
                .text_color(rgb(0x808080))
                .child(format!("{kind} bağlantı formu henüz hazır değil."))
                .into_any_element(),
        };

        let in_form = matches!(self.step, Step::Form(_));
        let can_save = matches!(self.step, Step::Form(DbKind::Sqlite));

        div()
            .w(px(420.))
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .bg(rgb(0x252526))
            .border_1()
            .border_color(rgb(0x3c3c3c))
            .rounded_md()
            .child(title)
            .child(body)
            .when_some(self.error.clone(), |dialog, error| {
                dialog.child(div().text_color(rgb(0xf48771)).child(error))
            })
            .child(
                div()
                    .flex()
                    .flex_row()
                    .justify_end()
                    .gap_2()
                    .when(in_form && !editing, |footer| {
                        footer.child(button("back", "Geri").on_click(cx.listener(
                            |this, _event, _window, cx| {
                                this.step = Step::ChooseKind;
                                this.error = None;
                                cx.notify();
                            },
                        )))
                    })
                    .child(button("cancel", "İptal").on_click(cx.listener(
                        |_this, _event, _window, cx| {
                            cx.emit(DialogEvent::Cancelled);
                        },
                    )))
                    .when(can_save, |footer| {
                        footer.child(primary_button("save", "Kaydet").on_click(cx.listener(
                            |this, _event, _window, cx| {
                                this.submit(cx);
                            },
                        )))
                    }),
            )
    }
}
