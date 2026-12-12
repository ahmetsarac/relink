//! Sorgu sonucunu tablo olarak gösteren grid.
//!
//! Satırlar `uniform_list` ile çizilir: gpui yalnızca ekranda GÖRÜNEN satırları oluşturur,
//! bu yüzden 200 satır da 1 milyon satır da aynı hızda kayar. (gpui'nin
//! `examples/data_table.rs` örneğine dayanır.)
//!
//! Düzen:
//! ```text
//! ┌ kök (relative) ───────────────────────────────────────────────────┐
//! │ ┌ yatay kaydırma kabı (overflow_x_scroll) ────────────────────┐ ▐ │
//! │ │ ┌ iç kutu: genişliği = tüm sütunların toplamı ────────────┐ │ ▐ │ ← dikey çubuk
//! │ │ │ başlık satırı (sabit; sütun kenarları sürüklenebilir)   │ │   │
//! │ │ │ uniform_list (dikey kayar, yalnızca görünen satırlar)   │ │   │
//! │ │ └──────────────────────────────────────────────────────────┘ │   │
//! │ └─────────────────────────────────────────────────────────────┘   │
//! │ ▄▄▄▄▄▄▄▄                                                          │ ← yatay çubuk
//! │ alt bilgi: "200 satır"                                            │
//! └───────────────────────────────────────────────────────────────────┘
//! ```

use std::ops::Range;

use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, Bounds, ClipboardItem, Context, CursorStyle, Entity, FocusHandle, Focusable,
    FontWeight, InteractiveElement, IntoElement, KeyBinding, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Point, Render, ScrollHandle,
    StatefulInteractiveElement, Styled, UniformListScrollHandle, Window, actions, canvas, div,
    point, px, uniform_list,
};

use crate::db::{QueryResult, Value};
use crate::theme;

actions!(data_grid, [CopyCell]);

const CONTEXT: &str = "DataGrid";

/// Uygulama açılırken bir kez çağrılır.
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([KeyBinding::new("cmd-c", CopyCell, Some(CONTEXT))]);
}

const ROW_HEIGHT: f32 = 24.;
const HEADER_HEIGHT: f32 = 30.;
const FOOTER_HEIGHT: f32 = 24.;
/// Satır numarası sütununun genişliği.
const ROW_NUMBER_WIDTH: f32 = 56.;
const MIN_COLUMN_WIDTH: f32 = 40.;
const MAX_COLUMN_WIDTH: f32 = 320.;
/// Sütun genişliğini tahmin ederken bakılacak satır sayısı.
const WIDTH_SAMPLE_ROWS: usize = 100;
/// Yaklaşık karakter genişliği (px). Tam ölçüm yerine yeterince iyi bir tahmin.
const CHAR_WIDTH: f32 = 7.5;
const SCROLLBAR_SIZE: f32 = 8.;
const MIN_THUMB: f32 = 24.;

#[derive(Clone, Copy, PartialEq)]
enum Axis {
    Vertical,
    Horizontal,
}

/// Fareyle sürüklenen şey. Sürükleme bitene kadar fare hareketleri buraya göre yorumlanır.
#[derive(Clone, Copy)]
enum Drag {
    /// Kaydırma çubuğunun tutamacı; `grab`: farenin tutamacın başından uzaklığı.
    Scrollbar { axis: Axis, grab: Pixels },
    /// Sütun kenarı; başlangıçtaki fare x'i ve sütun genişliği.
    ResizeColumn {
        column: usize,
        start_x: Pixels,
        start_width: f32,
    },
}

pub struct DataGrid {
    result: QueryResult,
    /// Sonuç bir sınırda kesildi mi (alt bilgide gösterilir).
    truncated: bool,
    column_widths: Vec<f32>,
    /// Seçili hücre: (satır, sütun).
    selected: Option<(usize, usize)>,
    focus_handle: FocusHandle,
    /// Dikey kaydırma: uniform_list'in kendi tutamacı.
    rows_scroll: UniformListScrollHandle,
    /// Yatay kaydırma: dıştaki kabın tutamacı.
    columns_scroll: ScrollHandle,
    drag: Option<Drag>,
}

impl DataGrid {
    pub fn new(result: QueryResult, truncated: bool, cx: &mut Context<Self>) -> Self {
        let column_widths = estimate_column_widths(&result);
        Self {
            result,
            truncated,
            column_widths,
            selected: None,
            focus_handle: cx.focus_handle(),
            rows_scroll: UniformListScrollHandle::new(),
            columns_scroll: ScrollHandle::new(),
            drag: None,
        }
    }

    fn total_width(&self) -> f32 {
        ROW_NUMBER_WIDTH + self.column_widths.iter().sum::<f32>()
    }

    fn vertical_handle(&self) -> ScrollHandle {
        self.rows_scroll.0.borrow().base_handle.clone()
    }

    fn handle_for(&self, axis: Axis) -> ScrollHandle {
        match axis {
            Axis::Vertical => self.vertical_handle(),
            Axis::Horizontal => self.columns_scroll.clone(),
        }
    }

    // ---- Eylemler ----

    fn copy_cell(&mut self, _: &CopyCell, _window: &mut Window, cx: &mut Context<Self>) {
        let Some((row, column)) = self.selected else {
            return;
        };
        if let Some(value) = self.result.rows.get(row).and_then(|r| r.get(column)) {
            // NULL kopyalanınca boş metin olsun, "NULL" yazısı değil.
            let text = match value {
                Value::Null => String::new(),
                other => other.to_string(),
            };
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    // ---- Sürükleme ----

    fn on_drag_move(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        match self.drag {
            Some(Drag::ResizeColumn {
                column,
                start_x,
                start_width,
            }) => {
                let delta = f32::from(position.x - start_x);
                if let Some(width) = self.column_widths.get_mut(column) {
                    *width = (start_width + delta).clamp(MIN_COLUMN_WIDTH, 2000.);
                }
                cx.notify();
            }
            Some(Drag::Scrollbar { axis, grab }) => {
                let handle = self.handle_for(axis);
                let track = scrollbar_track(axis, &handle);
                let Some(thumb) = thumb_geometry(axis, &handle) else {
                    return;
                };
                let (mouse, track_start, track_len, max) = match axis {
                    Axis::Vertical => (
                        position.y,
                        track.origin.y,
                        track.size.height,
                        handle.max_offset().y,
                    ),
                    Axis::Horizontal => (
                        position.x,
                        track.origin.x,
                        track.size.width,
                        handle.max_offset().x,
                    ),
                };
                let free = track_len - thumb.1;
                if free <= px(0.) {
                    return;
                }
                let ratio = ((mouse - grab - track_start) / free).clamp(0., 1.);
                let current = handle.offset();
                let new = match axis {
                    Axis::Vertical => point(current.x, -(max * ratio)),
                    Axis::Horizontal => point(-(max * ratio), current.y),
                };
                handle.set_offset(new);
                cx.notify();
            }
            None => {}
        }
    }

    // ---- Çizim ----

    fn render_header(&self, cx: &Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_row()
            .flex_shrink_0()
            .h(px(HEADER_HEIGHT))
            .items_center()
            .bg(theme::bg_raised())
            .border_b_1()
            .border_color(theme::line_strong())
            .text_color(theme::text_muted())
            .font_weight(FontWeight::SEMIBOLD)
            .child(cell(ROW_NUMBER_WIDTH))
            .children(
                self.result
                    .columns
                    .iter()
                    .zip(&self.column_widths)
                    .enumerate()
                    .map(|(column, (name, width))| {
                        let start_width = *width;
                        cell(*width)
                            .relative()
                            .h_full()
                            .flex()
                            .items_center()
                            .border_r_1()
                            .border_color(theme::line())
                            .child(name.clone())
                            // Sütunun sağ kenarı: sürükleyerek genişlik değiştirilir.
                            .child(
                                div()
                                    .absolute()
                                    .top_0()
                                    .bottom_0()
                                    // Hücre taşanı kestiği (truncate) için tutamaç tamamen
                                    // hücrenin İÇİNDE olmalı; dışarı taşan kısım tıklanamaz.
                                    .right_0()
                                    .w(px(6.))
                                    .cursor(CursorStyle::ResizeLeftRight)
                                    .hover(|style| style.bg(theme::accent()))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(
                                            move |this, event: &MouseDownEvent, _window, cx| {
                                                cx.stop_propagation();
                                                this.drag = Some(Drag::ResizeColumn {
                                                    column,
                                                    start_x: event.position.x,
                                                    start_width,
                                                });
                                                cx.notify();
                                            },
                                        ),
                                    ),
                            )
                    }),
            )
    }

    /// `uniform_list` bunu yalnızca görünen aralık (`range`) için çağırır.
    fn render_rows(&self, range: Range<usize>, cx: &Context<Self>) -> Vec<AnyElement> {
        range
            .filter_map(|ix| self.result.rows.get(ix).map(|row| (ix, row)))
            .map(|(ix, row)| {
                div()
                    .flex()
                    .flex_row()
                    .h(px(ROW_HEIGHT))
                    .items_center()
                    // Okumayı kolaylaştırmak için her ikinci satır biraz farklı.
                    .when(ix % 2 == 1, |row| row.bg(theme::bg_zebra()))
                    .hover(|style| style.bg(theme::hover()))
                    .child(
                        cell(ROW_NUMBER_WIDTH)
                            .h_full()
                            .flex()
                            .items_center()
                            .justify_end()
                            .border_r_1()
                            .border_color(theme::line())
                            .text_color(theme::text_faint())
                            .child((ix + 1).to_string()),
                    )
                    .children(row.iter().zip(&self.column_widths).enumerate().map(
                        |(column, (value, width))| {
                            let is_null = matches!(value, Value::Null);
                            // Sayılar sağa yaslanır: basamaklar alt alta gelir.
                            let is_number = matches!(
                                value,
                                Value::Integer(_) | Value::Real(_) | Value::Numeric(_)
                            );
                            let is_selected = self.selected == Some((ix, column));
                            cell(*width)
                                .h_full()
                                .flex()
                                .items_center()
                                .when(is_number, |cell| cell.justify_end())
                                .when(is_null, |cell| {
                                    cell.text_color(theme::text_faint()).italic()
                                })
                                .when(is_selected, |cell| {
                                    cell.bg(theme::selection())
                                        .border_1()
                                        .border_color(theme::accent())
                                })
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _event, _window, cx| {
                                        this.selected = Some((ix, column));
                                        cx.notify();
                                    }),
                                )
                                .child(display_value(value))
                        },
                    ))
                    .into_any_element()
            })
            .collect()
    }

    fn render_scrollbar(&self, axis: Axis, cx: &Context<Self>) -> Option<AnyElement> {
        let handle = self.handle_for(axis);
        let (thumb_start, thumb_len) = thumb_geometry(axis, &handle)?;
        let dragging = matches!(self.drag, Some(Drag::Scrollbar { axis: a, .. }) if a == axis);

        // Çubuk, kaydırılan alanın kenarına yapışık duran ince bir şerit.
        let track = match axis {
            Axis::Vertical => div()
                .absolute()
                .top(px(HEADER_HEIGHT))
                .bottom(px(FOOTER_HEIGHT + SCROLLBAR_SIZE))
                .right_0()
                .w(px(SCROLLBAR_SIZE)),
            Axis::Horizontal => div()
                .absolute()
                .left_0()
                .right(px(SCROLLBAR_SIZE))
                .bottom(px(FOOTER_HEIGHT))
                .h(px(SCROLLBAR_SIZE)),
        };
        let thumb = match axis {
            Axis::Vertical => div()
                .absolute()
                .left(px(1.))
                .right(px(1.))
                .top(thumb_start)
                .h(thumb_len),
            Axis::Horizontal => div()
                .absolute()
                .top(px(1.))
                .bottom(px(1.))
                .left(thumb_start)
                .w(thumb_len),
        };

        Some(
            track
                .child(
                    thumb
                        .rounded_full()
                        .bg(if dragging {
                            theme::scrollbar_hover()
                        } else {
                            theme::scrollbar()
                        })
                        .hover(|style| style.bg(theme::scrollbar_hover()))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, event: &MouseDownEvent, _window, cx| {
                                cx.stop_propagation();
                                let handle = this.handle_for(axis);
                                let track = scrollbar_track(axis, &handle);
                                let Some((thumb_start, _)) = thumb_geometry(axis, &handle) else {
                                    return;
                                };
                                let grab = match axis {
                                    Axis::Vertical => {
                                        event.position.y - track.origin.y - thumb_start
                                    }
                                    Axis::Horizontal => {
                                        event.position.x - track.origin.x - thumb_start
                                    }
                                };
                                this.drag = Some(Drag::Scrollbar { axis, grab });
                                cx.notify();
                            }),
                        ),
                )
                .into_any_element(),
        )
    }

    /// Sürükleme sürerken fare grid'in dışına çıksa bile hareketleri yakalamak için,
    /// pencere seviyesinde dinleyici kurar (yalnızca sürükleme varken).
    fn render_drag_listener(&self, cx: &Context<Self>) -> Option<AnyElement> {
        self.drag?;
        let entity: Entity<Self> = cx.entity();
        Some(
            canvas(
                |_, _, _| (),
                move |_, _, window, _| {
                    window.on_mouse_event({
                        let entity = entity.clone();
                        move |event: &MouseMoveEvent, _, _, cx| {
                            entity.update(cx, |this, cx| this.on_drag_move(event.position, cx));
                        }
                    });
                    window.on_mouse_event(move |_: &MouseUpEvent, _, _, cx| {
                        entity.update(cx, |this, cx| {
                            this.drag = None;
                            cx.notify();
                        });
                    });
                },
            )
            .size_0()
            .into_any_element(),
        )
    }
}

impl Focusable for DataGrid {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for DataGrid {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let row_count = self.result.rows.len();
        let column_count = self.result.columns.len();
        let footer = if self.truncated {
            format!("İlk {row_count} satır gösteriliyor, {column_count} sütun")
        } else {
            format!("{row_count} satır, {column_count} sütun")
        };
        // Seçili hücrenin yeri: "satır 12, price".
        let position = self.selected.and_then(|(row, column)| {
            let name = self.result.columns.get(column)?;
            Some(format!("satır {}, {name}", row + 1))
        });

        div()
            .key_context(CONTEXT)
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::copy_cell))
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .text_sm()
            .child(
                div()
                    .id("data-grid")
                    .flex_1()
                    .overflow_x_scroll()
                    // gpui, yalnızca yatay kayan bir kabın DİKEY tekerlek hareketini yataya
                    // çevirir. Burada bunu istemiyoruz: dikey tekerlek sadece satırları kaydırsın.
                    .restrict_scroll_to_axis()
                    .track_scroll(&self.columns_scroll)
                    .pr(px(SCROLLBAR_SIZE))
                    .pb(px(SCROLLBAR_SIZE))
                    .child(
                        div()
                            .w(px(self.total_width()))
                            .h_full()
                            .flex()
                            .flex_col()
                            .child(self.render_header(cx))
                            .when(row_count == 0, |grid| {
                                grid.child(
                                    div()
                                        .p_3()
                                        .text_color(theme::text_faint())
                                        .child("Bu tabloda henüz satır yok."),
                                )
                            })
                            .child(
                                uniform_list(
                                    "data-grid-rows",
                                    row_count,
                                    cx.processor(|this, range: Range<usize>, _window, cx| {
                                        this.render_rows(range, cx)
                                    }),
                                )
                                .flex_1()
                                .font_family(theme::DATA_FONT)
                                .text_size(px(12.))
                                .track_scroll(&self.rows_scroll),
                            ),
                    ),
            )
            .child(
                div()
                    .h(px(FOOTER_HEIGHT))
                    .flex_shrink_0()
                    .px_2()
                    .flex()
                    .items_center()
                    .justify_between()
                    .bg(theme::bg_panel())
                    .border_t_1()
                    .border_color(theme::line())
                    .text_xs()
                    .text_color(theme::text_faint())
                    .child(footer)
                    .children(position),
            )
            .children(self.render_scrollbar(Axis::Vertical, cx))
            .children(self.render_scrollbar(Axis::Horizontal, cx))
            .children(self.render_drag_listener(cx))
    }
}

/// Kaydırılan alanın ekrandaki sınırları (çubuğun uzandığı şerit).
fn scrollbar_track(_axis: Axis, handle: &ScrollHandle) -> Bounds<Pixels> {
    handle.bounds()
}

/// Tutamacın şerit içindeki başlangıcı ve uzunluğu. Kaydırılacak bir şey yoksa `None`.
fn thumb_geometry(axis: Axis, handle: &ScrollHandle) -> Option<(Pixels, Pixels)> {
    let bounds = handle.bounds();
    let (visible, max, offset) = match axis {
        Axis::Vertical => (
            bounds.size.height,
            handle.max_offset().y,
            -handle.offset().y,
        ),
        Axis::Horizontal => (bounds.size.width, handle.max_offset().x, -handle.offset().x),
    };
    if max <= px(0.) || visible <= px(0.) {
        return None;
    }
    let content = visible + max;
    let len = (visible * (visible / content))
        .max(px(MIN_THUMB))
        .min(visible);
    let start = (visible - len) * (offset / max).clamp(0., 1.);
    Some((start, len))
}

/// Sabit genişlikte, tek satırlık, taşanı `…` ile kesen hücre.
fn cell(width: f32) -> gpui::Div {
    div().w(px(width)).flex_shrink_0().px_2().truncate()
}

/// Hücrede gösterilecek metin. Çok satırlı metinler tek satıra indirilir.
fn display_value(value: &Value) -> String {
    let text = value.to_string();
    if text.contains('\n') {
        text.replace(['\r', '\n'], " ")
    } else {
        text
    }
}

/// Her sütun için başlığa ve ilk birkaç satırdaki en uzun değere göre bir genişlik tahmin eder.
fn estimate_column_widths(result: &QueryResult) -> Vec<f32> {
    result
        .columns
        .iter()
        .enumerate()
        .map(|(col, name)| {
            let longest_value = result
                .rows
                .iter()
                .take(WIDTH_SAMPLE_ROWS)
                .filter_map(|row| row.get(col))
                .map(|value| display_value(value).chars().count())
                .max()
                .unwrap_or(0);
            let chars = longest_value.max(name.chars().count());
            // + 16: hücrenin iki yanındaki boşluk (px_2).
            (chars as f32 * CHAR_WIDTH + 16.).clamp(60., MAX_COLUMN_WIDTH)
        })
        .collect()
}
