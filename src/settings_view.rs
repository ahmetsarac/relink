//! Ayarlar sekmesi. Her değişiklik hemen uygulanır ve `settings.json`'a yazılır.

use gpui::{AnyElement, Context, IntoElement, Render, SharedString, Window, div, prelude::*, px};

use crate::settings::Settings;
use crate::theme;

pub struct SettingsView;

/// Ayar satırı: solda başlık ve açıklama, sağda kontrol.
fn row(
    title: &'static str,
    description: &'static str,
    control: impl IntoElement,
) -> impl IntoElement {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap_6()
        .py_3()
        .border_b_1()
        .border_color(theme::line())
        .child(
            div()
                .flex_1()
                .flex()
                .flex_col()
                .gap_0p5()
                .child(div().font_weight(gpui::FontWeight::SEMIBOLD).child(title))
                .child(
                    div()
                        .text_xs()
                        .text_color(theme::text_muted())
                        .child(description),
                ),
        )
        .child(control)
}

fn section(title: &'static str) -> impl IntoElement {
    div()
        .pt_6()
        .pb_1()
        .text_xs()
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(theme::accent())
        .child(title)
}

impl SettingsView {
    /// −  13  +  (yazı boyutları için).
    fn stepper(
        id: &'static str,
        value: f32,
        cx: &Context<Self>,
        change: fn(&mut Settings, f32),
    ) -> impl IntoElement {
        let button = |suffix: &'static str, label: &'static str, delta: f32| {
            div()
                .id(SharedString::from(format!("{id}-{suffix}")))
                .size(px(26.))
                .flex()
                .items_center()
                .justify_center()
                .rounded_md()
                .border_1()
                .border_color(theme::line_strong())
                .bg(theme::bg_raised())
                .cursor_pointer()
                .hover(|style| style.bg(theme::hover()))
                .on_click(cx.listener(move |_this, _, _, cx| {
                    Settings::update(cx, |settings| change(settings, delta));
                }))
                .child(label)
        };
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .child(button("minus", "−", -1.))
            .child(
                div()
                    .w(px(44.))
                    .flex()
                    .justify_center()
                    .font_family(theme::DATA_FONT)
                    .child(format!("{value:.0} px")),
            )
            .child(button("plus", "+", 1.))
    }

    fn toggle(
        id: &'static str,
        on: bool,
        cx: &Context<Self>,
        change: fn(&mut Settings, bool),
    ) -> impl IntoElement {
        div()
            .id(id)
            .w(px(38.))
            .h(px(22.))
            .p(px(2.))
            .flex()
            .flex_row()
            .rounded_full()
            .cursor_pointer()
            .bg(if on {
                theme::accent()
            } else {
                theme::line_strong()
            })
            .when(on, |track| track.justify_end())
            .on_click(cx.listener(move |_this, _, _, cx| {
                Settings::update(cx, |settings| change(settings, !on));
            }))
            .child(div().size(px(18.)).rounded_full().bg(theme::text()))
    }

    fn batch_choice(current: usize, cx: &Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_row()
            .p(px(2.))
            .gap(px(2.))
            .rounded_md()
            .bg(theme::bg_sunken())
            .border_1()
            .border_color(theme::line())
            .children(
                [1_000usize, 5_000, 10_000, 50_000]
                    .into_iter()
                    .map(|batch| {
                        let selected = batch == current;
                        div()
                            .id(("batch", batch))
                            .px_3()
                            .h(px(24.))
                            .flex()
                            .items_center()
                            .rounded_sm()
                            .text_xs()
                            .cursor_pointer()
                            .when(selected, |option| {
                                option
                                    .bg(theme::bg_raised())
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                            })
                            .when(!selected, |option| {
                                option
                                    .text_color(theme::text_muted())
                                    .hover(|style| style.bg(theme::hover()))
                            })
                            .on_click(cx.listener(move |_this, _, _, cx| {
                                Settings::update(cx, |settings| settings.row_batch = batch);
                            }))
                            .child(format_thousands(batch))
                    }),
            )
    }
}

fn format_thousands(n: usize) -> String {
    let text = n.to_string();
    let mut out = String::new();
    for (ix, ch) in text.chars().enumerate() {
        if ix > 0 && (text.len() - ix) % 3 == 0 {
            out.push('.');
        }
        out.push(ch);
    }
    out
}

fn clamp_font(value: f32) -> f32 {
    value.clamp(10., 22.)
}

impl Render for SettingsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let settings = Settings::get(cx).clone();
        let content: Vec<AnyElement> = vec![
            div()
                .text_size(px(20.))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child("Ayarlar")
                .into_any_element(),
            div()
                .text_xs()
                .text_color(theme::text_faint())
                .child("Değişiklikler hemen uygulanır ve kaydedilir.")
                .into_any_element(),
            section("GÖRÜNÜM").into_any_element(),
            row(
                "Arayüz yazı boyutu",
                "Menüler, ağaç, araç çubukları.",
                Self::stepper("ui-font", settings.ui_font_size, cx, |s, d| {
                    s.ui_font_size = clamp_font(s.ui_font_size + d)
                }),
            )
            .into_any_element(),
            row(
                "Editör yazı boyutu",
                "SQL editörü ve değer düzenleyici.",
                Self::stepper("editor-font", settings.editor_font_size, cx, |s, d| {
                    s.editor_font_size = clamp_font(s.editor_font_size + d)
                }),
            )
            .into_any_element(),
            row(
                "Grid yazı boyutu",
                "Sorgu sonuçları ve tablo verisi.",
                Self::stepper("grid-font", settings.grid_font_size, cx, |s, d| {
                    s.grid_font_size = (s.grid_font_size + d).clamp(10., 16.)
                }),
            )
            .into_any_element(),
            section("SORGULAR").into_any_element(),
            row(
                "Satır partisi",
                "Bir seferde okunan satır sayısı; kaydırdıkça sonraki parti gelir.",
                Self::batch_choice(settings.row_batch, cx),
            )
            .into_any_element(),
            row(
                "Yeni SQL sekmelerinde otomatik commit",
                "Kapalıysa her ifade, Commit'e basılana kadar bir işlem içinde bekler.",
                Self::toggle("auto-commit-default", settings.auto_commit, cx, |s, on| {
                    s.auto_commit = on
                }),
            )
            .into_any_element(),
            row(
                "Prod bağlantılarında onay iste",
                "Veriyi değiştiren ifadeler ve tablo kayıtları çalışmadan önce sorulur.",
                Self::toggle("confirm-prod", settings.confirm_production, cx, |s, on| {
                    s.confirm_production = on
                }),
            )
            .into_any_element(),
            section("BAŞLANGIÇ").into_any_element(),
            row(
                "Açılışta sekmeleri geri yükle",
                "Kapatırken açık olan tablo ve SQL sekmeleri (metinleriyle) geri gelir.",
                Self::toggle("restore-session", settings.restore_session, cx, |s, on| {
                    s.restore_session = on
                }),
            )
            .into_any_element(),
            // Satır düzeni: buton yalnızca içeriği kadar geniş olsun.
            div()
                .pt_6()
                .flex()
                .child(
                    div()
                        .id("reset-settings")
                        .h(px(28.))
                        .px_3()
                        .flex()
                        .items_center()
                        .rounded_md()
                        .border_1()
                        .border_color(theme::line_strong())
                        .text_xs()
                        .cursor_pointer()
                        .hover(|style| style.bg(theme::hover()))
                        .on_click(cx.listener(|_this, _, _, cx| {
                            Settings::update(cx, |settings| *settings = Settings::default());
                        }))
                        .child("Varsayılanlara dön"),
                )
                .into_any_element(),
        ];
        div()
            .id("settings-scroll")
            .size_full()
            .overflow_y_scroll()
            .flex()
            .justify_center()
            .child(
                div()
                    .w_full()
                    .max_w(px(680.))
                    .px_8()
                    .py_8()
                    .flex()
                    .flex_col()
                    .children(content),
            )
    }
}
