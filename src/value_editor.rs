//! Bir hücrenin değerini büyük bir pencerede düzenlemek (ya da yalnızca okumak) için.
//!
//! Grid'deki küçük kutu tek satırlık kısa değerler için yeterli. Çok satırlı metin, uzun
//! açıklamalar ve JSON için bu pencere açılır: içinde düz metin modunda `CodeEditor` var
//! (satır numaraları, geri al / yinele, yatay kaydırma), altta NULL seçeneği ve JSON'u
//! biçimlendirme düğmesi.

use std::path::PathBuf;
use std::sync::Arc;

use chrono::{Datelike, Local, NaiveDate};
use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, Image, ImageFormat, KeyBinding,
    Subscription, Task, Window, actions, div, img, prelude::*, px,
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
    /// İkili (BLOB) değer: hex dökümü gösterilir, dosyaya kaydedilebilir.
    bytes: Option<Arc<Vec<u8>>>,
    /// Bayt'lar bir görselse (PNG, JPEG, GIF, WebP) kendisi gösterilir.
    image: Option<Arc<Image>>,
    save_task: Option<Task<()>>,
    /// Tarih/zaman sütunu: yanda takvim (görünen ay).
    calendar: Option<(i32, u32)>,
    /// Pencerenin kendi odağı: görsel gösterilirken editör çizilmez, Esc buraya gelsin.
    focus_handle: FocusHandle,
}

/// Tarih ya da zaman tipi mi (takvim gösterilsin mi)?
fn is_temporal(data_type: &str) -> bool {
    let lower = data_type.to_lowercase();
    ["date", "time", "timestamp", "datetime"]
        .iter()
        .any(|word| {
            lower
                .split(|c: char| !c.is_alphanumeric())
                .any(|part| part == *word)
        })
        || lower.starts_with("timestamp")
}

/// Metnin başındaki `YYYY-MM-DD`.
fn leading_date(text: &str) -> Option<NaiveDate> {
    text.get(..10)
        .and_then(|head| NaiveDate::parse_from_str(head, "%Y-%m-%d").ok())
}

/// Görsel biçimi (ilk baytlarına bakarak).
fn image_format(bytes: &[u8]) -> Option<ImageFormat> {
    match bytes {
        [0x89, b'P', b'N', b'G', ..] => Some(ImageFormat::Png),
        [0xFF, 0xD8, 0xFF, ..] => Some(ImageFormat::Jpeg),
        [b'G', b'I', b'F', b'8', ..] => Some(ImageFormat::Gif),
        [
            b'R',
            b'I',
            b'F',
            b'F',
            _,
            _,
            _,
            _,
            b'W',
            b'E',
            b'B',
            b'P',
            ..,
        ] => Some(ImageFormat::Webp),
        _ => None,
    }
}

/// Klasik hex dökümü: `00000010  48 65 6c 6c 6f ...  |Hello...|` (en fazla 64 KB).
fn hex_dump(bytes: &[u8]) -> String {
    const LIMIT: usize = 64 * 1024;
    let mut out = String::new();
    for (line, chunk) in bytes[..bytes.len().min(LIMIT)].chunks(16).enumerate() {
        let hex: Vec<String> = chunk.iter().map(|b| format!("{b:02x}")).collect();
        let ascii: String = chunk
            .iter()
            .map(|&b| {
                if (0x20..0x7f).contains(&b) {
                    b as char
                } else {
                    '.'
                }
            })
            .collect();
        out.push_str(&format!(
            "{:08x}  {:<47}  |{ascii}|\n",
            line * 16,
            hex.join(" ")
        ));
    }
    if bytes.len() > LIMIT {
        out.push_str(&format!("… ilk {} KB gösteriliyor\n", LIMIT / 1024));
    }
    out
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
        let temporal = !read_only && is_temporal(&data_type);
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
            calendar: temporal.then(|| {
                let date = value
                    .as_deref()
                    .and_then(leading_date)
                    .unwrap_or_else(|| Local::now().date_naive());
                (date.year(), date.month())
            }),
            last_text: value.unwrap_or_default(),
            _subscriptions: vec![run, edited],
            bytes: None,
            image: None,
            save_task: None,
            focus_handle: cx.focus_handle(),
        }
    }

    /// İkili değeri göstermek için (salt okunur): hex dökümü ya da görsel, "Dosyaya kaydet".
    pub fn bytes(
        column: String,
        data_type: String,
        bytes: Vec<u8>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self::new(column, data_type, Some(hex_dump(&bytes)), true, cx);
        this.image =
            image_format(&bytes).map(|format| Arc::new(Image::from_bytes(format, bytes.clone())));
        this.bytes = Some(Arc::new(bytes));
        this
    }

    fn save_bytes(&mut self, cx: &mut Context<Self>) {
        let Some(bytes) = self.bytes.clone() else {
            return;
        };
        let directory = std::env::var_os("HOME")
            .map(|home| PathBuf::from(home).join("Downloads"))
            .filter(|dir| dir.is_dir())
            .unwrap_or_else(|| PathBuf::from("/"));
        let extension = match image_format(&bytes) {
            Some(ImageFormat::Png) => "png",
            Some(ImageFormat::Jpeg) => "jpg",
            Some(ImageFormat::Gif) => "gif",
            Some(ImageFormat::Webp) => "webp",
            _ => "bin",
        };
        let name = format!("{}.{extension}", self.column);
        let receiver = cx.prompt_for_new_path(&directory, Some(&name));
        self.save_task = Some(cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(path))) = receiver.await else {
                return;
            };
            let written = cx
                .background_spawn(
                    async move { std::fs::write(&path, bytes.as_slice()).map(|_| path) },
                )
                .await;
            this.update(cx, |this, cx| {
                this.message = Some(match written {
                    Ok(path) => (format!("Kaydedildi: {}", path.display()), false),
                    Err(error) => (format!("Kaydedilemedi: {error}"), true),
                });
                cx.notify();
            })
            .ok();
        }));
    }

    /// Takvimde bir güne tıklandı: metnin tarih kısmını değiştir (saat kalır).
    fn pick_date(&mut self, date: NaiveDate, cx: &mut Context<Self>) {
        let text = self.editor.read(cx).text().to_string();
        let formatted = date.format("%Y-%m-%d").to_string();
        let has_time = self.data_type.to_lowercase().contains("time");
        let new_text = if leading_date(&text).is_some() {
            format!("{formatted}{}", &text[10..])
        } else if has_time {
            format!("{formatted} 00:00:00")
        } else {
            formatted
        };
        self.editor
            .update(cx, |editor, cx| editor.replace_all(&new_text, cx));
        self.is_null = false;
        cx.notify();
    }

    fn pick_now(&mut self, cx: &mut Context<Self>) {
        let now = Local::now();
        let has_time = self.data_type.to_lowercase().contains("time");
        let text = if has_time {
            now.format("%Y-%m-%d %H:%M:%S").to_string()
        } else {
            now.format("%Y-%m-%d").to_string()
        };
        self.calendar = Some((now.year(), now.month()));
        self.editor
            .update(cx, |editor, cx| editor.replace_all(&text, cx));
        self.is_null = false;
        cx.notify();
    }

    fn shift_month(&mut self, delta: i32, cx: &mut Context<Self>) {
        if let Some((year, month)) = self.calendar {
            let index = year * 12 + month as i32 - 1 + delta;
            self.calendar = Some((index.div_euclid(12), index.rem_euclid(12) as u32 + 1));
            cx.notify();
        }
    }

    /// Ay görünümlü küçük takvim.
    fn render_calendar(&self, cx: &Context<Self>) -> Option<impl IntoElement> {
        let (year, month) = self.calendar?;
        let first = NaiveDate::from_ymd_opt(year, month, 1)?;
        let selected = leading_date(self.editor.read(cx).text());
        let today = Local::now().date_naive();
        const MONTHS: [&str; 12] = [
            "Ocak", "Şubat", "Mart", "Nisan", "Mayıs", "Haziran", "Temmuz", "Ağustos", "Eylül",
            "Ekim", "Kasım", "Aralık",
        ];
        // Pazartesi'den başlayan 6 haftalık ızgara.
        let offset = first.weekday().num_days_from_monday() as i64;
        let start = first - chrono::Duration::days(offset);
        let nav = |id: &'static str, label: &'static str, delta: i32| {
            div()
                .id(id)
                .size(px(22.))
                .flex()
                .items_center()
                .justify_center()
                .rounded_md()
                .cursor_pointer()
                .hover(|style| style.bg(theme::hover()))
                .on_click(cx.listener(move |this, _, _, cx| this.shift_month(delta, cx)))
                .child(label)
        };
        let weeks = (0..6).map(|week| {
            div().flex().flex_row().children(
                (0..7)
                    .map(move |day| {
                        let date = start + chrono::Duration::days(week * 7 + day);
                        (date, date.month() == month)
                    })
                    .map(|(date, in_month)| {
                        let is_selected = selected == Some(date);
                        div()
                            .id(("day", (date - NaiveDate::default()).num_days() as usize))
                            .size(px(26.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_md()
                            .text_xs()
                            .cursor_pointer()
                            .when(!in_month, |cell| cell.text_color(theme::text_faint()))
                            .when(date == today && !is_selected, |cell| {
                                cell.border_1().border_color(theme::accent())
                            })
                            .when(is_selected, |cell| {
                                cell.bg(theme::accent()).text_color(theme::text_on_accent())
                            })
                            .hover(|style| style.bg(theme::hover()))
                            .on_click(cx.listener(move |this, _, _, cx| this.pick_date(date, cx)))
                            .child(date.day().to_string())
                    }),
            )
        });
        Some(
            div()
                .w(px(206.))
                .flex_shrink_0()
                .p_2()
                .flex()
                .flex_col()
                .gap_1()
                .border_l_1()
                .border_color(theme::line())
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(nav("month-prev", "‹", -1))
                        .child(
                            div()
                                .text_xs()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .child(format!("{} {year}", MONTHS[month as usize - 1])),
                        )
                        .child(nav("month-next", "›", 1)),
                )
                .child(div().flex().flex_row().children(
                    ["Pt", "Sa", "Ça", "Pe", "Cu", "Ct", "Pz"].map(|name| {
                        div()
                            .size(px(26.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_xs()
                            .text_color(theme::text_faint())
                            .child(name)
                    }),
                ))
                .children(weeks)
                .child(
                    div()
                        .pt_1()
                        .flex()
                        .flex_row()
                        .gap_1()
                        .child(
                            button("pick-today", "Bugün").on_click(
                                cx.listener(move |this, _, _, cx| this.pick_date(today, cx)),
                            ),
                        )
                        .child(
                            button("pick-now", "Şimdi")
                                .on_click(cx.listener(|this, _, _, cx| this.pick_now(cx))),
                        ),
                ),
        )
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
            let focus = if self.image.is_some() {
                self.focus_handle.clone()
            } else {
                self.editor.read(cx).focus_handle(cx)
            };
            window.focus(&focus, cx);
        }

        let text = self.editor.read(cx).text();
        let stats = match &self.bytes {
            Some(bytes) => match image_format(bytes) {
                Some(format) => format!("{} bayt, görsel ({format:?})", bytes.len()),
                None => format!("{} bayt", bytes.len()),
            },
            None => format!(
                "{} karakter, {} satır",
                text.chars().count(),
                text.lines().count().max(1)
            ),
        };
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
            .flex()
            .flex_row()
            .child(match &self.image {
                // Görsel: kendisini göster (sığacak kadar küçültülerek).
                Some(image) => div()
                    .flex_1()
                    .p_3()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(theme::bg_sunken())
                    .child(img(image.clone()).max_w_full().max_h_full())
                    .into_any_element(),
                None => div()
                    .flex_1()
                    .min_w_0()
                    .when(self.is_null, |body| body.opacity(0.35))
                    .child(self.editor.clone())
                    .into_any_element(),
            })
            .children(self.render_calendar(cx))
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

        if self.bytes.is_some() {
            footer = footer.child(
                button("save-bytes", "Dosyaya kaydet…")
                    .on_click(cx.listener(|this, _, _, cx| this.save_bytes(cx))),
            );
        }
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
            .track_focus(&self.focus_handle)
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
