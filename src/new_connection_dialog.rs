use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, AppContext, Context, Div, Entity, EventEmitter, Focusable, FontWeight,
    InteractiveElement, IntoElement, ParentElement, PathPromptOptions, Render, Rgba, Stateful,
    StatefulInteractiveElement, Styled, Window, div, px, svg,
};

use crate::assets::icon;
use crate::connection::{ConnectionConfig, DbKind};
use crate::text_input::TextInput;
use crate::theme;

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
            .gap_4()
            .child(field("Ad", self.name_input.clone()))
            .child(field(
                "Veritabanı dosyası",
                div()
                    .flex()
                    .flex_row()
                    .gap_2()
                    .child(div().flex_1().child(self.path_input.clone()))
                    .child(
                        icon_button("pick-file", icon::FOLDER)
                            .on_click(cx.listener(|this, _event, _window, cx| this.pick_file(cx))),
                    ),
            ))
            .into_any_element()
    }

    fn render_kind_choice(&self, cx: &Context<Self>) -> AnyElement {
        let kinds = [
            (DbKind::Sqlite, "Bilgisayarındaki bir .db dosyası"),
            (DbKind::Postgres, "Sunucudaki bir PostgreSQL veritabanı"),
            (DbKind::MySql, "Sunucudaki bir MySQL veritabanı"),
        ];
        div()
            .flex()
            .flex_col()
            .gap_2()
            .children(
                kinds
                    .into_iter()
                    .enumerate()
                    .map(|(ix, (kind, description))| {
                        let enabled = matches!(kind, DbKind::Sqlite);
                        div()
                            .id(("kind", ix))
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_3()
                            .px_3()
                            .py_2p5()
                            .rounded_lg()
                            .border_1()
                            .border_color(theme::line())
                            .bg(theme::bg_panel())
                            .child(
                                svg()
                                    .path(icon::DATABASE)
                                    .size(px(20.))
                                    .flex_shrink_0()
                                    .text_color(if enabled {
                                        theme::icon_database()
                                    } else {
                                        theme::text_faint()
                                    }),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(kind.to_string()),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(theme::text_muted())
                                            .child(description),
                                    ),
                            )
                            .when(!enabled, |card| {
                                card.text_color(theme::text_faint()).child(
                                    div()
                                        .px_2()
                                        .rounded_md()
                                        .border_1()
                                        .border_color(theme::line())
                                        .text_xs()
                                        .child("yakında"),
                                )
                            })
                            .when(enabled, |card| {
                                card.cursor_pointer()
                                    .hover(|style| {
                                        style.bg(theme::hover()).border_color(theme::line_strong())
                                    })
                                    .on_click(cx.listener(move |this, _event, window, cx| {
                                        this.step = Step::Form(kind.clone());
                                        // Form açılınca ilk kutuya odaklan, kullanıcı hemen yazabilsin.
                                        this.name_input.focus_handle(cx).focus(window, cx);
                                        cx.notify();
                                    }))
                            })
                    }),
            )
            .into_any_element()
    }
}

/// Etiket + altında alan.
fn field(label: &'static str, input: impl IntoElement) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_1p5()
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::text_muted())
                .child(label),
        )
        .child(input)
}

/// İkincil buton: sade, zeminle uyumlu.
fn button(id: &'static str, label: &'static str) -> Stateful<Div> {
    styled_button(id, theme::bg_panel(), theme::hover())
        .border_1()
        .border_color(theme::line_strong())
        .child(label)
}

/// Ana eylem butonu (Kaydet gibi): amber, koyu yazı.
fn primary_button(id: &'static str, label: &'static str) -> Stateful<Div> {
    styled_button(id, theme::accent(), theme::accent_hover())
        .text_color(theme::text_on_accent())
        .font_weight(FontWeight::SEMIBOLD)
        .child(label)
}

/// Kare, yalnızca ikonlu buton (dosya seçici gibi).
fn icon_button(id: &'static str, icon_path: &'static str) -> Stateful<Div> {
    styled_button(id, theme::bg_panel(), theme::hover())
        .w(px(30.))
        .px_0()
        .justify_center()
        .border_1()
        .border_color(theme::line_strong())
        .child(
            svg()
                .path(icon_path)
                .size(px(15.))
                .text_color(theme::text_muted()),
        )
}

/// gpui bir elemana yalnızca BİR hover stili verilmesine izin verir; bu yüzden renkleri
/// parametre olarak alıp hover'ı tek yerde kuruyoruz.
fn styled_button(id: &'static str, bg: Rgba, hover_bg: Rgba) -> Stateful<Div> {
    div()
        .id(id)
        .h(px(30.))
        .px_4()
        .flex()
        .items_center()
        .rounded_md()
        .bg(bg)
        .cursor_pointer()
        .hover(move |style| style.bg(hover_bg))
}

impl Render for NewConnectionDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let editing = self.editing.is_some();
        let title = match &self.step {
            Step::ChooseKind => "Yeni bağlantı".to_string(),
            Step::Form(kind) if editing => format!("{kind} bağlantısını düzenle"),
            Step::Form(kind) => format!("Yeni {kind} bağlantısı"),
        };

        let body = match &self.step {
            Step::ChooseKind => self.render_kind_choice(cx),
            Step::Form(DbKind::Sqlite) => self.render_sqlite_form(cx),
            Step::Form(kind) => div()
                .text_color(theme::text_muted())
                .child(format!("{kind} bağlantı formu henüz hazır değil."))
                .into_any_element(),
        };

        let subtitle = match &self.step {
            Step::ChooseKind => "Hangi veritabanına bağlanmak istiyorsun?",
            Step::Form(_) if editing => "Değişiklikler kaydedilince bağlantı yeniden açılır.",
            Step::Form(_) => "Bağlantıya bir ad ver ve veritabanı dosyasını seç.",
        };

        let in_form = matches!(self.step, Step::Form(_));
        let can_save = matches!(self.step, Step::Form(DbKind::Sqlite));

        div()
            .w(px(460.))
            .flex()
            .flex_col()
            .gap_5()
            .p_5()
            .bg(theme::bg_raised())
            .border_1()
            .border_color(theme::line_strong())
            .rounded_lg()
            .shadow_lg()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_size(px(16.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title),
                    )
                    .child(div().text_color(theme::text_muted()).child(subtitle)),
            )
            .child(body)
            .when_some(self.error.clone(), |dialog, error| {
                dialog.child(div().text_xs().text_color(theme::danger()).child(error))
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
