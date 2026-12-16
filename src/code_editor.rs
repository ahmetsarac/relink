//! Çok satırlı SQL editörü.
//!
//! `TextInput` (tek satır) ile aynı temel üzerine kurulu: durum + eylemler + işletim
//! sistemi giriş arayüzü (`EntityInputHandler`) + metni kendisi çizen bir `Element`.
//! Farkı: metin satırlara bölünür, her satır ayrı şekillendirilir (`shape_line`) ve alt
//! alta çizilir. Solda satır numaraları, SQL anahtar sözcükleri renkli.
//!
//! `plain()` ile düz metin editörü olur (vurgu yok); tablo hücresindeki uzun değerleri
//! düzenleyen pencere bunu kullanır. Uzun satırlar yatay kaydırılır.

use gpui::{DispatchPhase, Task, anchored, deferred};
use std::cell::Cell;
use std::sync::Arc;

use crate::completion::{Catalog, Completions, Kind};
use std::ops::Range;
use std::time::{Duration, Instant};

use gpui::{
    App, Bounds, ClipboardItem, Context, CursorStyle, ElementId, ElementInputHandler, Entity,
    EntityInputHandler, EventEmitter, FocusHandle, Focusable, FontStyle, GlobalElementId,
    KeyBinding, LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PaintQuad,
    Pixels, Point, Rgba, ScrollEvent, ScrollHandle, ShapedLine, SharedString, Style, TextRun,
    UTF16Selection, Window, actions, div, fill, point, prelude::*, px, relative, size,
};

use crate::text_edit::{self, Edit, INDENT};
use crate::text_input::{TextInput, TextInputEvent};
use crate::theme;

actions!(
    code_editor,
    [
        Backspace,
        Delete,
        Left,
        Right,
        Up,
        Down,
        SelectLeft,
        SelectRight,
        SelectUp,
        SelectDown,
        SelectAll,
        Home,
        End,
        SelectHome,
        SelectEnd,
        Newline,
        Indent,
        Paste,
        Copy,
        Cut,
        Run,
        Undo,
        Redo,
        CloseCompletions,
        ShowCompletions,
        WordLeft,
        WordRight,
        SelectWordLeft,
        SelectWordRight,
        DeleteWordLeft,
        Outdent,
        ToggleComment,
        Find,
        FindNext,
        FindPrevious,
        CloseFind,
    ]
);

const CONTEXT: &str = "CodeEditor";
/// Editör ile arama çubuğunu saran kap: ikisinden birindeyken geçerli kısayollar.
const FRAME: &str = "CodeEditorFrame";

/// Uygulama açılırken bir kez çağrılır.
pub fn bind_keys(cx: &mut App) {
    let c = Some(CONTEXT);
    cx.bind_keys([
        KeyBinding::new("backspace", Backspace, c),
        KeyBinding::new("delete", Delete, c),
        KeyBinding::new("left", Left, c),
        KeyBinding::new("right", Right, c),
        KeyBinding::new("up", Up, c),
        KeyBinding::new("down", Down, c),
        KeyBinding::new("shift-left", SelectLeft, c),
        KeyBinding::new("shift-right", SelectRight, c),
        KeyBinding::new("shift-up", SelectUp, c),
        KeyBinding::new("shift-down", SelectDown, c),
        KeyBinding::new("cmd-a", SelectAll, c),
        KeyBinding::new("home", Home, c),
        KeyBinding::new("end", End, c),
        KeyBinding::new("cmd-left", Home, c),
        KeyBinding::new("cmd-right", End, c),
        KeyBinding::new("shift-home", SelectHome, c),
        KeyBinding::new("shift-end", SelectEnd, c),
        KeyBinding::new("cmd-shift-left", SelectHome, c),
        KeyBinding::new("cmd-shift-right", SelectEnd, c),
        KeyBinding::new("enter", Newline, c),
        KeyBinding::new("tab", Indent, c),
        KeyBinding::new("cmd-v", Paste, c),
        KeyBinding::new("cmd-c", Copy, c),
        KeyBinding::new("cmd-x", Cut, c),
        KeyBinding::new("cmd-enter", Run, c),
        KeyBinding::new("cmd-z", Undo, c),
        KeyBinding::new("cmd-shift-z", Redo, c),
        KeyBinding::new("escape", CloseCompletions, c),
        KeyBinding::new("ctrl-space", ShowCompletions, c),
        KeyBinding::new("alt-left", WordLeft, c),
        KeyBinding::new("alt-right", WordRight, c),
        KeyBinding::new("alt-shift-left", SelectWordLeft, c),
        KeyBinding::new("alt-shift-right", SelectWordRight, c),
        KeyBinding::new("alt-backspace", DeleteWordLeft, c),
        KeyBinding::new("shift-tab", Outdent, c),
        KeyBinding::new("cmd-/", ToggleComment, c),
        KeyBinding::new("cmd-f", Find, Some(FRAME)),
        KeyBinding::new("cmd-g", FindNext, Some(FRAME)),
        KeyBinding::new("cmd-shift-g", FindPrevious, Some(FRAME)),
        KeyBinding::new("escape", CloseFind, Some(FRAME)),
        KeyBinding::new("shift-enter", FindPrevious, Some("FindBar")),
    ]);
}

pub enum CodeEditorEvent {
    /// Kullanıcı ⌘↵ ile çalıştırmak istedi.
    Run,
}

const GUTTER_WIDTH: f32 = 48.;
const PADDING_Y: f32 = 8.;
const PLACEHOLDER: &str = "-- SQL yazın; ⌘↵ imleçteki ifadeyi (ya da seçimi) çalıştırır";

pub struct CodeEditor {
    focus_handle: FocusHandle,
    /// SQL Server lehçesi: `GO`, `[ad]` ve `DECLARE`/`BEGIN` blokları tanınır.
    tsql: bool,
    content: String,
    /// Seçili aralık (bayt). Boşsa yalnızca imleçtir.
    selected_range: Range<usize>,
    selection_reversed: bool,
    /// IME ile henüz tamamlanmamış metin.
    marked_range: Option<Range<usize>>,
    scroll: ScrollHandle,
    /// Son çizimden kalan yerleşim: fare konumunu harfe çevirmek, imleci görünür tutmak için.
    layout: Option<EditorLayout>,
    is_selecting: bool,
    /// Sürükleyerek seçerken fare görünen alanın dışındaysa son konumu ve kaydırmaya devam
    /// eden zamanlayıcı.
    drag_position: Option<Point<Pixels>>,
    drag_task: Option<Task<()>>,
    /// Geri al / yinele için geçmiş: her biri bir düzenlemeden ÖNCEKİ durum.
    undo_stack: Vec<Snapshot>,
    redo_stack: Vec<Snapshot>,
    /// Son düzenlemenin türü, ne zaman olduğu ve bittiği yer: art arda yazılan harfleri
    /// tek bir geri alma adımında toplamak için.
    last_edit: Option<(EditKind, Instant, usize)>,
    /// Düz metin modu: SQL vurgusu yok.
    plain: bool,
    placeholder: SharedString,
    /// Yatay kaydırma (piksel, ≥ 0). Dikey kaydırmayı gpui yapıyor; yataydakini biz,
    /// çünkü metni kendimiz çiziyoruz. `Cell`: çizim sırasında (`&self` ile) güncellenir.
    scroll_x: Cell<f32>,
    /// İmleç hareket etti: bir sonraki çizimde yatayda görünür alana alınsın.
    reveal_x: Cell<bool>,
    /// En uzun satırın genişliği ve görünen metin alanının genişliği (son çizimden).
    content_width: Cell<f32>,
    visible_width: Cell<f32>,
    /// Otomatik tamamlama için bağlantının tabloları/sütunları (sorgu sekmesi verir).
    catalog: Option<Arc<Catalog>>,
    /// Salt okunur: seçilip kopyalanabilir ama değiştirilemez (örn. tablo DDL'i).
    read_only: bool,
    /// Açık öneri listesi.
    completions: Option<CompletionMenu>,
    /// Odak kaybını dinler: editörden çıkılınca öneri listesi kapanır.
    blur_subscription: Option<gpui::Subscription>,
    /// Açık arama çubuğu (⌘F).
    find: Option<FindBar>,
}

/// Bul ve değiştir çubuğu. Eşleşmeler saklanmaz: metin her değiştiğinde eskirdi.
struct FindBar {
    query: Entity<TextInput>,
    replacement: Entity<TextInput>,
    /// Son aranan metin: kutu her bildirimde değil, metni değişince arasın.
    last_query: String,
    _subscriptions: Vec<gpui::Subscription>,
}

/// Editörün altında açılan öneri listesi.
struct CompletionMenu {
    list: Completions,
    selected: usize,
    /// Görünen pencerenin ilk satırı (liste uzunsa kaydırılır).
    top: usize,
}

/// Listede aynı anda görünen öneri sayısı.
const MENU_ROWS: usize = 8;

/// Metnin ve imlecin bir anlık kopyası.
#[derive(Clone)]
struct Snapshot {
    content: String,
    selected_range: Range<usize>,
}

/// Düzenlemenin türü. Aynı türden, art arda ve kısa aralıklarla yapılan düzenlemeler
/// (örn. bir sözcüğü harf harf yazmak) tek adımda geri alınır.
#[derive(Clone, Copy, PartialEq)]
enum EditKind {
    Insert,
    Delete,
    Other,
}

/// Bu süreden uzun ara verilirse yeni bir geri alma adımı başlar.
const UNDO_GROUP_TIMEOUT: Duration = Duration::from_millis(1000);
/// Geçmişte en fazla bu kadar adım tutulur.
const UNDO_LIMIT: usize = 500;

struct EditorLayout {
    lines: Vec<ShapedLine>,
    /// İlk satırın metninin sol üst köşesi (pencere koordinatı, çizildiği andaki kaydırmayla).
    text_origin: Point<Pixels>,
    /// Çizildiği andaki dikey kaydırma; `text_origin`'den çıkarınca kaydırmasız konum kalır.
    scroll_y: Pixels,
}

impl EventEmitter<CodeEditorEvent> for CodeEditor {}

impl CodeEditor {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            focus_handle: cx.focus_handle(),
            tsql: false,
            content: String::new(),
            selected_range: 0..0,
            selection_reversed: false,
            marked_range: None,
            scroll: ScrollHandle::new(),
            layout: None,
            is_selecting: false,
            drag_position: None,
            drag_task: None,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            last_edit: None,
            plain: false,
            placeholder: PLACEHOLDER.into(),
            scroll_x: Cell::new(0.),
            reveal_x: Cell::new(false),
            content_width: Cell::new(0.),
            visible_width: Cell::new(0.),
            catalog: None,
            completions: None,
            blur_subscription: None,
            find: None,
            read_only: false,
        }
    }

    pub fn read_only(mut self) -> Self {
        self.read_only = true;
        self
    }

    /// Düz metin modu: vurgu yok, kendi boşken-ipucu.
    pub fn plain(mut self, placeholder: impl Into<SharedString>) -> Self {
        self.plain = true;
        self.placeholder = placeholder.into();
        self
    }

    pub fn text(&self) -> &str {
        &self.content
    }

    /// Otomatik tamamlamayı açar (ya da tabloları/sütunları tazeler).
    pub fn set_catalog(&mut self, catalog: Arc<Catalog>) {
        self.catalog = Some(catalog);
    }

    // ---- Otomatik tamamlama ----

    /// İmlecin önüne bakıp listeyi açar, günceller ya da (öneri yoksa) kapatır.
    fn update_completions(&mut self, forced: bool) {
        let list = self.catalog.as_ref().and_then(|catalog| {
            if !self.selected_range.is_empty() || self.marked_range.is_some() {
                return None;
            }
            catalog.complete(&self.content, self.cursor_offset(), forced)
        });
        self.completions = list.map(|list| CompletionMenu {
            list,
            selected: 0,
            top: 0,
        });
    }

    fn move_completion(&mut self, delta: isize, cx: &mut Context<Self>) {
        if let Some(menu) = &mut self.completions {
            let len = menu.list.items.len() as isize;
            menu.selected = (menu.selected as isize + delta).rem_euclid(len) as usize;
            if menu.selected < menu.top {
                menu.top = menu.selected;
            } else if menu.selected >= menu.top + MENU_ROWS {
                menu.top = menu.selected + 1 - MENU_ROWS;
            }
            cx.notify();
        }
    }

    /// Seçili öneriyi yarım sözcüğün yerine yazar.
    fn accept_completion(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(menu) = self.completions.take() else {
            return;
        };
        let Some(item) = menu.list.items.get(index) else {
            return;
        };
        let range = menu.list.range.clone();
        self.record_edit(
            EditKind::Other,
            range.start,
            range.start + item.insert.len(),
        );
        self.content.replace_range(range.clone(), &item.insert);
        let cursor = range.start + item.insert.len();
        self.selected_range = cursor..cursor;
        self.selection_reversed = false;
        window.notify_text_input_changed(&self.focus_handle);
        self.ensure_cursor_visible();
        cx.notify();
    }

    fn close_completions(&mut self, _: &CloseCompletions, _: &mut Window, cx: &mut Context<Self>) {
        if self.completions.take().is_some() {
            cx.notify();
        } else {
            // Liste yoksa Esc başkasının (örn. değer düzenleyici penceresini kapatmak).
            cx.propagate();
        }
    }

    fn show_completions(&mut self, _: &ShowCompletions, _: &mut Window, cx: &mut Context<Self>) {
        self.update_completions(true);
        cx.notify();
    }

    /// Metni baştan koyar (geri alma geçmişi de sıfırlanır).
    pub fn set_text(&mut self, text: &str, cursor: usize, cx: &mut Context<Self>) {
        self.content = text.to_string();
        let cursor = cursor.min(self.content.len());
        self.selected_range = cursor..cursor;
        self.undo_stack.clear();
        self.redo_stack.clear();
        self.last_edit = None;
        self.scroll_x.set(0.);
        cx.notify();
    }

    /// Metni geri alınabilir tek bir düzenleme olarak değiştirir (örn. JSON biçimlendirme).
    pub fn replace_all(&mut self, text: &str, cx: &mut Context<Self>) {
        self.record_edit(EditKind::Other, 0, text.len());
        self.content = text.to_string();
        self.selected_range = 0..0;
        self.scroll_x.set(0.);
        self.scroll.set_offset(point(px(0.), px(0.)));
        cx.notify();
    }

    /// Seçili metin (seçim yoksa `None`).
    pub fn selected_text(&self) -> Option<String> {
        (!self.selected_range.is_empty())
            .then(|| self.content[self.selected_range.clone()].to_string())
    }

    pub fn tsql(mut self, on: bool) -> Self {
        self.tsql = on;
        self
    }

    pub fn is_tsql(&self) -> bool {
        self.tsql
    }

    /// Çalıştırılacak SQL: seçim varsa seçim, yoksa imlecin bulunduğu ifade.
    pub fn sql_to_run(&self) -> Option<String> {
        let text = if self.selected_range.is_empty() {
            let range = statement_at(&self.content, self.cursor_offset(), self.tsql);
            self.content[range].to_string()
        } else {
            self.content[self.selected_range.clone()].to_string()
        };
        let text = text.trim().trim_end_matches(';').trim();
        (!text.is_empty()).then(|| text.to_string())
    }

    // ---- Satır yardımcıları ----

    fn line_starts(&self) -> Vec<usize> {
        std::iter::once(0)
            .chain(self.content.match_indices('\n').map(|(ix, _)| ix + 1))
            .collect()
    }

    /// Bayt konumunu (satır, satır içi bayt) çiftine çevirir.
    fn line_col(&self, offset: usize) -> (usize, usize) {
        let starts = self.line_starts();
        let line = starts.partition_point(|start| *start <= offset) - 1;
        (line, offset - starts[line])
    }

    fn line_range(&self, line: usize) -> Range<usize> {
        let starts = self.line_starts();
        let start = starts[line];
        let end = starts
            .get(line + 1)
            .map(|next| next - 1)
            .unwrap_or(self.content.len());
        start..end
    }

    fn line_count(&self) -> usize {
        self.content.matches('\n').count() + 1
    }

    // ---- İmleç / seçim ----

    fn cursor_offset(&self) -> usize {
        if self.selection_reversed {
            self.selected_range.start
        } else {
            self.selected_range.end
        }
    }

    fn move_to(&mut self, offset: usize, cx: &mut Context<Self>) {
        // İmleç başka yere gitti: öneriler artık geçersiz.
        self.completions = None;
        self.selected_range = offset..offset;
        self.selection_reversed = false;
        self.ensure_cursor_visible();
        cx.notify();
    }

    fn select_to(&mut self, offset: usize, cx: &mut Context<Self>) {
        if self.selection_reversed {
            self.selected_range.start = offset
        } else {
            self.selected_range.end = offset
        };
        if self.selected_range.end < self.selected_range.start {
            self.selection_reversed = !self.selection_reversed;
            self.selected_range = self.selected_range.end..self.selected_range.start;
        }
        self.ensure_cursor_visible();
        cx.notify();
    }

    fn previous_boundary(&self, offset: usize) -> usize {
        self.content[..offset]
            .char_indices()
            .next_back()
            .map(|(ix, _)| ix)
            .unwrap_or(0)
    }

    fn next_boundary(&self, offset: usize) -> usize {
        self.content[offset..]
            .chars()
            .next()
            .map(|ch| offset + ch.len_utf8())
            .unwrap_or(self.content.len())
    }

    /// Bir satır yukarı/aşağı: aynı yatay konuma en yakın harf.
    fn vertical_target(&self, delta: isize) -> usize {
        let (line, col) = self.line_col(self.cursor_offset());
        let target = line as isize + delta;
        if target < 0 {
            return 0;
        }
        let target = target as usize;
        if target >= self.line_count() {
            return self.content.len();
        }
        let range = self.line_range(target);
        let col_in_target = match &self.layout {
            Some(layout) if layout.lines.len() == self.line_count() => {
                let x = layout.lines[line].x_for_index(col);
                layout.lines[target].closest_index_for_x(x)
            }
            // Henüz çizilmediyse: aynı sütun (satır kısaysa sonu).
            _ => col,
        };
        let mut offset = (range.start + col_in_target).min(range.end);
        while !self.content.is_char_boundary(offset) {
            offset -= 1;
        }
        offset
    }

    /// Fare konumu → bayt konumu.
    fn index_for_position(&self, position: Point<Pixels>) -> usize {
        let Some(layout) = &self.layout else {
            return self.content.len();
        };
        if layout.lines.len() != self.line_count() {
            return self.content.len();
        }
        let relative_y = position.y - layout.text_origin.y;
        if relative_y < px(0.) {
            return 0;
        }
        let line = (f32::from(relative_y) / crate::settings::editor_line_height()) as usize;
        if line >= layout.lines.len() {
            return self.content.len();
        }
        let col = layout.lines[line].closest_index_for_x(position.x - layout.text_origin.x);
        let range = self.line_range(line);
        (range.start + col).min(range.end)
    }

    /// İmleç görünen alanın dışındaysa kaydırarak içeri alır.
    fn ensure_cursor_visible(&self) {
        // Yatay kısım bir sonraki çizimde yapılır: o anda satırın şekli kesin bilinir.
        self.reveal_x.set(true);
        let Some(layout) = &self.layout else {
            return;
        };
        let viewport = self.scroll.bounds();
        if viewport.size.height <= px(0.) {
            return;
        }
        let (line, _) = self.line_col(self.cursor_offset());
        let mut offset = self.scroll.offset();
        let unscrolled_top = layout.text_origin.y - layout.scroll_y;
        let cursor_top =
            unscrolled_top + offset.y + px(line as f32 * crate::settings::editor_line_height());
        let cursor_bottom = cursor_top + px(crate::settings::editor_line_height());
        if cursor_top < viewport.top() {
            offset.y += viewport.top() - cursor_top;
        } else if cursor_bottom > viewport.bottom() {
            offset.y -= cursor_bottom - viewport.bottom() + px(PADDING_Y);
        } else {
            return;
        }
        offset.y = offset.y.min(px(0.));
        self.scroll.set_offset(offset);
    }

    // ---- Eylemler ----

    fn left(&mut self, _: &Left, _: &mut Window, cx: &mut Context<Self>) {
        let target = if self.selected_range.is_empty() {
            self.previous_boundary(self.cursor_offset())
        } else {
            self.selected_range.start
        };
        self.move_to(target, cx);
    }

    fn right(&mut self, _: &Right, _: &mut Window, cx: &mut Context<Self>) {
        let target = if self.selected_range.is_empty() {
            self.next_boundary(self.cursor_offset())
        } else {
            self.selected_range.end
        };
        self.move_to(target, cx);
    }

    fn up(&mut self, _: &Up, _: &mut Window, cx: &mut Context<Self>) {
        if self.completions.is_some() {
            return self.move_completion(-1, cx);
        }
        self.move_to(self.vertical_target(-1), cx);
    }

    fn down(&mut self, _: &Down, _: &mut Window, cx: &mut Context<Self>) {
        if self.completions.is_some() {
            return self.move_completion(1, cx);
        }
        self.move_to(self.vertical_target(1), cx);
    }

    fn select_left(&mut self, _: &SelectLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.previous_boundary(self.cursor_offset()), cx);
    }

    fn select_right(&mut self, _: &SelectRight, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.next_boundary(self.cursor_offset()), cx);
    }

    fn select_up(&mut self, _: &SelectUp, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.vertical_target(-1), cx);
    }

    fn select_down(&mut self, _: &SelectDown, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.vertical_target(1), cx);
    }

    fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        self.selected_range = 0..self.content.len();
        self.selection_reversed = false;
        cx.notify();
    }

    fn home(&mut self, _: &Home, _: &mut Window, cx: &mut Context<Self>) {
        let (line, _) = self.line_col(self.cursor_offset());
        self.move_to(self.line_range(line).start, cx);
    }

    fn end(&mut self, _: &End, _: &mut Window, cx: &mut Context<Self>) {
        let (line, _) = self.line_col(self.cursor_offset());
        self.move_to(self.line_range(line).end, cx);
    }

    fn select_home(&mut self, _: &SelectHome, _: &mut Window, cx: &mut Context<Self>) {
        let (line, _) = self.line_col(self.cursor_offset());
        self.select_to(self.line_range(line).start, cx);
    }

    fn select_end(&mut self, _: &SelectEnd, _: &mut Window, cx: &mut Context<Self>) {
        let (line, _) = self.line_col(self.cursor_offset());
        self.select_to(self.line_range(line).end, cx);
    }

    fn backspace(&mut self, _: &Backspace, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            let prev = self.previous_boundary(self.cursor_offset());
            if prev == self.cursor_offset() {
                return;
            }
            self.select_to(prev, cx);
        }
        self.replace_text_in_range(None, "", window, cx);
    }

    fn delete(&mut self, _: &Delete, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            let next = self.next_boundary(self.cursor_offset());
            if next == self.cursor_offset() {
                return;
            }
            self.select_to(next, cx);
        }
        self.replace_text_in_range(None, "", window, cx);
    }

    /// Enter: yeni satır, bir önceki satırın girintisini koruyarak.
    fn newline(&mut self, _: &Newline, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(menu) = &self.completions {
            return self.accept_completion(menu.selected, window, cx);
        }
        let (line, _) = self.line_col(self.cursor_offset());
        let indent: String = self.content[self.line_range(line)]
            .chars()
            .take_while(|ch| *ch == ' ' || *ch == '\t')
            .collect();
        self.replace_text_in_range(None, &format!("\n{indent}"), window, cx);
    }

    fn indent(&mut self, _: &Indent, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(menu) = &self.completions {
            return self.accept_completion(menu.selected, window, cx);
        }
        if self.selected_range.is_empty() {
            self.replace_text_in_range(None, INDENT, window, cx);
        } else {
            let edits = text_edit::indent(&self.content, &self.selected_range);
            self.apply_edits(edits, window, cx);
        }
    }

    fn outdent(&mut self, _: &Outdent, window: &mut Window, cx: &mut Context<Self>) {
        let edits = text_edit::outdent(&self.content, &self.selected_range);
        self.apply_edits(edits, window, cx);
    }

    fn toggle_comment(&mut self, _: &ToggleComment, window: &mut Window, cx: &mut Context<Self>) {
        // Düz metinde (hücre değeri, JSON) `--` yorum değildir.
        if !self.plain {
            let edits = text_edit::toggle_comment(&self.content, &self.selected_range);
            self.apply_edits(edits, window, cx);
        }
    }

    /// Birkaç satırı birden değiştirir; hepsi tek adımda geri alınır, seçim yerinde kalır.
    fn apply_edits(&mut self, edits: Vec<Edit>, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only || edits.is_empty() {
            return;
        }
        let (content, selection) = text_edit::apply(&self.content, &edits, &self.selected_range);
        self.record_edit(EditKind::Other, selection.start, selection.end);
        self.content = content;
        self.selected_range = selection;
        self.marked_range = None;
        self.completions = None;
        window.notify_text_input_changed(&self.focus_handle);
        self.ensure_cursor_visible();
        cx.notify();
    }

    fn word_left(&mut self, _: &WordLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(
            text_edit::word_left(&self.content, self.cursor_offset()),
            cx,
        );
    }

    fn word_right(&mut self, _: &WordRight, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(
            text_edit::word_right(&self.content, self.cursor_offset()),
            cx,
        );
    }

    fn select_word_left(&mut self, _: &SelectWordLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(
            text_edit::word_left(&self.content, self.cursor_offset()),
            cx,
        );
    }

    fn select_word_right(&mut self, _: &SelectWordRight, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(
            text_edit::word_right(&self.content, self.cursor_offset()),
            cx,
        );
    }

    fn delete_word_left(
        &mut self,
        _: &DeleteWordLeft,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.selected_range.is_empty() {
            let start = text_edit::word_left(&self.content, self.cursor_offset());
            if start == self.cursor_offset() {
                return;
            }
            self.select_to(start, cx);
        }
        self.replace_text_in_range(None, "", window, cx);
    }

    // ---- Bul ve değiştir ----

    /// ⌘F: çubuğu açar (açıksa arama kutusuna döner). Tek satırlık seçim aranan metin olur.
    pub fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.completions = None;
        let selected = self.selected_text().filter(|text| !text.contains('\n'));
        if self.find.is_none() {
            let query = cx.new(|cx| TextInput::new("Bul", cx));
            let replacement = cx.new(|cx| TextInput::new("Yerine yaz", cx));
            let subscriptions = vec![
                cx.subscribe_in(&query, window, |this, _, event, window, cx| match event {
                    TextInputEvent::Submit => this.find_step(true, cx),
                    TextInputEvent::Cancel => this.close_find_bar(window, cx),
                }),
                cx.subscribe_in(
                    &replacement,
                    window,
                    |this, _, event, window, cx| match event {
                        TextInputEvent::Submit => this.replace_current(window, cx),
                        TextInputEvent::Cancel => this.close_find_bar(window, cx),
                    },
                ),
                // Yazdıkça ilk eşleşmeye git.
                cx.observe(&query, |this, query, cx| {
                    let text = query.read(cx).text().to_string();
                    if let Some(find) = &mut this.find
                        && find.last_query != text
                    {
                        find.last_query = text;
                        this.select_match_from(this.selected_range.start, cx);
                        cx.notify();
                    }
                }),
            ];
            self.find = Some(FindBar {
                query,
                replacement,
                last_query: String::new(),
                _subscriptions: subscriptions,
            });
        }
        if let Some(find) = &self.find {
            let query = find.query.clone();
            query.update(cx, |query, cx| {
                if let Some(selected) = selected {
                    query.set_text(selected, cx);
                }
                query.select_all_text(cx);
            });
            query.focus_handle(cx).focus(window, cx);
        }
        cx.notify();
    }

    fn close_find_bar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.find.take().is_some() {
            window.focus(&self.focus_handle, cx);
            cx.notify();
        }
    }

    fn close_find(&mut self, _: &CloseFind, window: &mut Window, cx: &mut Context<Self>) {
        if self.find.is_some() {
            self.close_find_bar(window, cx);
        } else {
            cx.propagate();
        }
    }

    fn find_matches(&self) -> Vec<Range<usize>> {
        self.find
            .as_ref()
            .map(|find| text_edit::find_all(&self.content, &find.last_query))
            .unwrap_or_default()
    }

    fn select_match(&mut self, range: Range<usize>, cx: &mut Context<Self>) {
        self.completions = None;
        self.selected_range = range;
        self.selection_reversed = false;
        self.ensure_cursor_visible();
        cx.notify();
    }

    /// `offset`'ten sonraki ilk eşleşmeyi seçer; yoksa baştan devam eder.
    fn select_match_from(&mut self, offset: usize, cx: &mut Context<Self>) {
        let matches = self.find_matches();
        let next = matches
            .iter()
            .find(|range| range.start >= offset)
            .or(matches.first());
        if let Some(range) = next {
            self.select_match(range.clone(), cx);
        }
    }

    fn find_step(&mut self, forward: bool, cx: &mut Context<Self>) {
        if forward {
            return self.select_match_from(self.selected_range.end, cx);
        }
        let matches = self.find_matches();
        let previous = matches
            .iter()
            .rev()
            .find(|range| range.end <= self.selected_range.start)
            .or(matches.last());
        if let Some(range) = previous {
            self.select_match(range.clone(), cx);
        }
    }

    /// Seçili eşleşmeyi değiştirip sonrakine geçer. Seçili olan bir eşleşme değilse yalnızca
    /// sonrakini seçer: ne değişeceği önce görülsün.
    fn replace_current(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(find) = &self.find else {
            return;
        };
        let text = find.replacement.read(cx).text().to_string();
        if !self.read_only && self.find_matches().contains(&self.selected_range) {
            let range = self.selected_range.clone();
            self.replace_range(range, &text, window, cx);
        }
        self.select_match_from(self.selected_range.end, cx);
    }

    fn replace_range(
        &mut self,
        range: Range<usize>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let cursor = range.start + text.len();
        self.record_edit(EditKind::Other, range.start, cursor);
        self.content.replace_range(range, text);
        self.selected_range = cursor..cursor;
        self.selection_reversed = false;
        self.marked_range = None;
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    fn replace_every(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let matches = self.find_matches();
        let (Some(find), false) = (&self.find, self.read_only || matches.is_empty()) else {
            return;
        };
        let text = find.replacement.read(cx).text().to_string();
        let mut content = self.content.clone();
        for range in matches.iter().rev() {
            content.replace_range(range.clone(), &text);
        }
        // Bütün metni tek değişiklik say: ⌘Z hepsini birden geri alır.
        self.replace_range(0..self.content.len(), &content, window, cx);
        self.select_match(0..0, cx);
    }

    fn render_find_bar(&self, cx: &Context<Self>) -> Option<impl IntoElement> {
        let find = self.find.as_ref()?;
        let matches = self.find_matches();
        let current = matches
            .iter()
            .position(|range| *range == self.selected_range);
        let status = match (find.last_query.is_empty(), matches.len(), current) {
            (true, ..) => String::new(),
            (_, 0, _) => "Sonuç yok".into(),
            (_, count, Some(ix)) => format!("{}/{count}", ix + 1),
            (_, count, None) => format!("{count} sonuç"),
        };
        let button = |id: &'static str, label: &'static str, tip: &'static str| {
            div()
                .id(id)
                .h(px(26.))
                .px_2()
                .flex()
                .flex_shrink_0()
                .items_center()
                .rounded_md()
                .text_color(theme::text_muted())
                .cursor_pointer()
                .hover(|style| style.bg(theme::hover()).text_color(theme::text()))
                .tooltip(crate::tooltip::text_tooltip(tip))
                .child(label)
        };
        Some(
            div()
                .key_context("FindBar")
                .flex_shrink_0()
                .flex()
                .flex_row()
                .items_center()
                .gap_1()
                .px_2()
                .py_1()
                .bg(theme::bg_panel())
                .border_b_1()
                .border_color(theme::line())
                .text_xs()
                .child(div().flex_1().max_w(px(260.)).child(find.query.clone()))
                .child(
                    div()
                        .w(px(64.))
                        .flex_shrink_0()
                        .text_color(theme::text_faint())
                        .child(status),
                )
                .child(
                    button("find-previous", "↑", "Önceki (⇧↵)")
                        .on_click(cx.listener(|this, _, _, cx| this.find_step(false, cx))),
                )
                .child(
                    button("find-next", "↓", "Sonraki (↵)")
                        .on_click(cx.listener(|this, _, _, cx| this.find_step(true, cx))),
                )
                .when(!self.read_only, |bar| {
                    bar.child(
                        div()
                            .flex_1()
                            .max_w(px(260.))
                            .child(find.replacement.clone()),
                    )
                    .child(
                        button("replace-one", "Değiştir", "Seçili eşleşmeyi değiştir (↵)")
                            .on_click(
                                cx.listener(|this, _, window, cx| this.replace_current(window, cx)),
                            ),
                    )
                    .child(
                        button("replace-all", "Tümü", "Bütün eşleşmeleri değiştir").on_click(
                            cx.listener(|this, _, window, cx| this.replace_every(window, cx)),
                        ),
                    )
                })
                .child(div().flex_1())
                .child(
                    button("close-find", "×", "Kapat (Esc)").on_click(
                        cx.listener(|this, _, window, cx| this.close_find_bar(window, cx)),
                    ),
                ),
        )
    }

    fn paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            self.replace_text_in_range(None, &text.replace("\r\n", "\n"), window, cx);
        }
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if !self.selected_range.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(
                self.content[self.selected_range.clone()].to_string(),
            ));
        }
    }

    fn cut(&mut self, _: &Cut, window: &mut Window, cx: &mut Context<Self>) {
        if !self.selected_range.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(
                self.content[self.selected_range.clone()].to_string(),
            ));
            self.replace_text_in_range(None, "", window, cx);
        }
    }

    // ---- Geri al / yinele ----

    fn snapshot(&self) -> Snapshot {
        Snapshot {
            content: self.content.clone(),
            selected_range: self.selected_range.clone(),
        }
    }

    fn restore(&mut self, snapshot: Snapshot, window: &mut Window, cx: &mut Context<Self>) {
        self.content = snapshot.content;
        self.selected_range = snapshot.selected_range;
        self.selection_reversed = false;
        self.marked_range = None;
        // Geri almadan sonra yazılan ilk harf yeni bir adım başlatsın.
        self.last_edit = None;
        window.notify_text_input_changed(&self.focus_handle);
        self.ensure_cursor_visible();
        cx.notify();
    }

    /// Bir düzenlemeden hemen ÖNCE çağrılır: gerekiyorsa şimdiki durumu geçmişe ekler.
    /// `start`/`end`: düzenlemenin metindeki başlangıcı ve bittikten sonraki imleç yeri.
    fn record_edit(&mut self, kind: EditKind, start: usize, end: usize) {
        let now = Instant::now();
        // Aynı türden, kısa süre içinde ve kaldığı yerden devam eden düzenleme: önceki
        // adımın parçası say (geçmişe yeni kayıt ekleme).
        let continues = matches!(
            self.last_edit,
            Some((last_kind, at, last_end))
                if last_kind == kind
                    && kind != EditKind::Other
                    && now.duration_since(at) < UNDO_GROUP_TIMEOUT
                    && last_end == start
        );
        if !continues {
            self.undo_stack.push(self.snapshot());
            if self.undo_stack.len() > UNDO_LIMIT {
                self.undo_stack.remove(0);
            }
        }
        self.last_edit = Some((kind, now, end));
        // Yeni bir düzenleme yapıldı: "yinele" geçmişi artık geçersiz.
        self.redo_stack.clear();
    }

    fn undo(&mut self, _: &Undo, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        if let Some(previous) = self.undo_stack.pop() {
            self.redo_stack.push(self.snapshot());
            self.restore(previous, window, cx);
        }
    }

    fn redo(&mut self, _: &Redo, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        if let Some(next) = self.redo_stack.pop() {
            self.undo_stack.push(self.snapshot());
            self.restore(next, window, cx);
        }
    }

    fn run(&mut self, _: &Run, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(CodeEditorEvent::Run);
    }

    /// Yatay tekerlek / trackpad: metni sağa-sola kaydırır.
    fn on_scroll_wheel(
        &mut self,
        event: &ScrollEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let delta = event.delta.pixel_delta(window.line_height());
        let dx = f32::from(delta.x);
        if dx == 0. {
            return;
        }
        let max = (self.content_width.get() - self.visible_width.get() + 24.).max(0.);
        let next = (self.scroll_x.get() - dx).clamp(0., max);
        if next != self.scroll_x.get() {
            self.scroll_x.set(next);
            cx.notify();
        }
    }

    // ---- Fare ----

    fn on_mouse_down(&mut self, event: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.is_selecting = true;
        let offset = self.index_for_position(event.position);
        if event.modifiers.shift {
            self.select_to(offset, cx);
        } else {
            self.move_to(offset, cx);
        }
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.drag_position = None;
        self.drag_task = None;
        self.is_selecting = false;
    }

    /// Sürükleyerek seçim; pencere düzeyinde dinlenir (bkz. `CodeElement::paint`), çünkü
    /// gpui'nin `on_mouse_move`'u fare editörün dışına çıkınca çalışmaz.
    fn drag_to(&mut self, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let viewport = self.scroll.bounds();
        // Görünen alanın içindeki en yakın noktayı seç; dışarısını zamanlayıcı kaydırır.
        let inside = point(
            position.x,
            position
                .y
                .clamp(viewport.top() + px(1.), viewport.bottom() - px(1.)),
        );
        self.select_to(self.index_for_position(inside), cx);
        let text_left = viewport.left() + px(GUTTER_WIDTH);
        let outside = position.y < viewport.top()
            || position.y > viewport.bottom()
            || position.x < text_left
            || position.x > viewport.right();
        if !outside {
            self.drag_position = None;
            self.drag_task = None;
            return;
        }
        self.drag_position = Some(position);
        if self.drag_task.is_none() {
            self.drag_task = Some(cx.spawn_in(window, async move |this, cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(30))
                        .await;
                    let more = this
                        .update_in(cx, |this, _window, cx| this.drag_tick(cx))
                        .unwrap_or(false);
                    if !more {
                        break;
                    }
                }
            }));
        }
    }

    /// Fare dışarıda beklerken seçimi görünen alanın bir adım ötesine uzatır; imleci
    /// görünür tutan kaydırma metni o kadar kaydırır. Uzaklaştıkça hızlanır.
    fn drag_tick(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(position) = self.drag_position.filter(|_| self.is_selecting) else {
            return false;
        };
        let viewport = self.scroll.bounds();
        let text_left = viewport.left() + px(GUTTER_WIDTH);
        let step = |beyond: Pixels| (beyond / 3.).clamp(px(4.), px(40.));
        let y = if position.y < viewport.top() {
            viewport.top() - step(viewport.top() - position.y)
        } else if position.y > viewport.bottom() {
            viewport.bottom() + step(position.y - viewport.bottom())
        } else {
            position.y
        };
        let x = if position.x < text_left {
            text_left - step(text_left - position.x)
        } else if position.x > viewport.right() {
            viewport.right() + step(position.x - viewport.right())
        } else {
            position.x
        };
        self.select_to(self.index_for_position(point(x, y)), cx);
        true
    }

    // ---- UTF-16 çevirileri (işletim sistemi konumları UTF-16 birimiyle verir) ----

    fn offset_from_utf16(&self, offset: usize) -> usize {
        let mut utf8 = 0;
        let mut utf16 = 0;
        for ch in self.content.chars() {
            if utf16 >= offset {
                break;
            }
            utf16 += ch.len_utf16();
            utf8 += ch.len_utf8();
        }
        utf8
    }

    fn offset_to_utf16(&self, offset: usize) -> usize {
        let mut utf16 = 0;
        let mut utf8 = 0;
        for ch in self.content.chars() {
            if utf8 >= offset {
                break;
            }
            utf8 += ch.len_utf8();
            utf16 += ch.len_utf16();
        }
        utf16
    }

    fn range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.offset_to_utf16(range.start)..self.offset_to_utf16(range.end)
    }

    fn range_from_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.offset_from_utf16(range.start)..self.offset_from_utf16(range.end)
    }
}

impl EntityInputHandler for CodeEditor {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.range_from_utf16(&range_utf16);
        actual_range.replace(self.range_to_utf16(&range));
        Some(self.content[range].to_string())
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.range_to_utf16(&self.selected_range),
            reversed: self.selection_reversed,
        })
    }

    fn set_selected_text_range(
        &mut self,
        range_utf16: Range<usize>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.selected_range = self.range_from_utf16(&range_utf16);
        self.selection_reversed = false;
        cx.notify();
    }

    fn text_length_utf16(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        Some(self.content.encode_utf16().count())
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked_range
            .as_ref()
            .map(|range| self.range_to_utf16(range))
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.marked_range = None;
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.read_only {
            return;
        }
        let range = range_utf16
            .as_ref()
            .map(|range| self.range_from_utf16(range))
            .or(self.marked_range.clone())
            .unwrap_or(self.selected_range.clone());
        // IME ile yazılan (henüz tamamlanmamış) metin bittiğinde kaydı zaten
        // `replace_and_mark_text_in_range` almıştı; burada tekrar kaydetme.
        if self.marked_range.is_none() {
            let kind = if new_text.is_empty() {
                EditKind::Delete
            } else if new_text.chars().count() == 1 && new_text != "\n" {
                EditKind::Insert
            } else {
                EditKind::Other
            };
            // Silmede imleç geriye gider: "kaldığı yer" silinen aralığın başıdır.
            let (start, end) = match kind {
                EditKind::Delete => (range.end, range.start),
                _ => (range.start, range.start + new_text.len()),
            };
            self.record_edit(kind, start, end);
        }
        self.content.replace_range(range.clone(), new_text);
        let cursor = range.start + new_text.len();
        self.selected_range = cursor..cursor;
        self.selection_reversed = false;
        self.marked_range = None;
        // Ad yazılıyorsa (harf, rakam, `_`, `.`) öneriler açılır/güncellenir; liste açıkken
        // silmek de günceller. Başka her şey (boşluk, yapıştırma, Enter) listeyi kapatır.
        let typed = {
            let mut chars = new_text.chars();
            matches!((chars.next(), chars.next()), (Some(ch), None)
                if ch.is_alphanumeric() || ch == '_' || ch == '.')
        };
        if typed || (new_text.is_empty() && self.completions.is_some()) {
            self.update_completions(false);
        } else {
            self.completions = None;
        }
        window.notify_text_input_changed(&self.focus_handle);
        self.ensure_cursor_visible();
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.read_only {
            return;
        }
        let range = range_utf16
            .as_ref()
            .map(|range| self.range_from_utf16(range))
            .or(self.marked_range.clone())
            .unwrap_or(self.selected_range.clone());
        // IME bileşimi başlıyor: tamamı tek bir geri alma adımı olsun.
        if self.marked_range.is_none() {
            self.record_edit(EditKind::Other, range.start, range.start);
        }
        self.content.replace_range(range.clone(), new_text);
        self.marked_range =
            (!new_text.is_empty()).then(|| range.start..range.start + new_text.len());
        let insertion_utf16 = self.offset_to_utf16(range.start);
        let inserted_len_utf16 = new_text.encode_utf16().count();
        self.selected_range = new_selected_range_utf16
            .map(|selected| {
                self.range_from_utf16(
                    &(insertion_utf16 + selected.start.min(inserted_len_utf16)
                        ..insertion_utf16 + selected.end.min(inserted_len_utf16)),
                )
            })
            .unwrap_or_else(|| range.start + new_text.len()..range.start + new_text.len());
        self.selection_reversed = false;
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        _bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let layout = self.layout.as_ref()?;
        let range = self.range_from_utf16(&range_utf16);
        let (line, col) = self.line_col(range.start);
        let shaped = layout.lines.get(line)?;
        let top = layout.text_origin.y + px(line as f32 * crate::settings::editor_line_height());
        let left = layout.text_origin.x + shaped.x_for_index(col);
        Some(Bounds::new(
            point(left, top),
            size(px(1.), px(crate::settings::editor_line_height())),
        ))
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        let index = self.index_for_position(point);
        Some(self.offset_to_utf16(index))
    }
}

impl Focusable for CodeEditor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for CodeEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.blur_subscription.is_none() {
            let focus = self.focus_handle.clone();
            self.blur_subscription = Some(cx.on_blur(&focus, window, |this, _, cx| {
                if this.completions.take().is_some() {
                    cx.notify();
                }
            }));
        }
        let editor = div()
            .key_context(CONTEXT)
            .track_focus(&self.focus_handle)
            .cursor(CursorStyle::IBeam)
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::left))
            .on_action(cx.listener(Self::right))
            .on_action(cx.listener(Self::up))
            .on_action(cx.listener(Self::down))
            .on_action(cx.listener(Self::select_left))
            .on_action(cx.listener(Self::select_right))
            .on_action(cx.listener(Self::select_up))
            .on_action(cx.listener(Self::select_down))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::home))
            .on_action(cx.listener(Self::end))
            .on_action(cx.listener(Self::select_home))
            .on_action(cx.listener(Self::select_end))
            .on_action(cx.listener(Self::newline))
            .on_action(cx.listener(Self::indent))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::run))
            .on_action(cx.listener(Self::undo))
            .on_action(cx.listener(Self::redo))
            .on_action(cx.listener(Self::close_completions))
            .on_action(cx.listener(Self::show_completions))
            .on_action(cx.listener(Self::word_left))
            .on_action(cx.listener(Self::word_right))
            .on_action(cx.listener(Self::select_word_left))
            .on_action(cx.listener(Self::select_word_right))
            .on_action(cx.listener(Self::delete_word_left))
            .on_action(cx.listener(Self::outdent))
            .on_action(cx.listener(Self::toggle_comment))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_scroll(cx.listener(Self::on_scroll_wheel))
            .flex_1()
            .min_h_0()
            .w_full()
            .bg(theme::bg_sunken())
            .font_family(theme::DATA_FONT)
            .text_size(px(crate::settings::editor_font_size()))
            .line_height(px(crate::settings::editor_line_height()))
            .child(
                div()
                    .id("code-editor-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    // Yatay hareket dikey kaydırmaya çevrilmesin; onu biz işliyoruz.
                    .restrict_scroll_to_axis()
                    .track_scroll(&self.scroll)
                    .child(CodeElement {
                        editor: cx.entity(),
                    }),
            )
            .children(self.render_completions(cx));
        // Arama çubuğu editörün bağlamının dışında: oradaki ok ve Enter metne gitmesin.
        div()
            .key_context(FRAME)
            .on_action(cx.listener(|this, _: &Find, window, cx| this.open_find(window, cx)))
            .on_action(cx.listener(|this, _: &FindNext, _, cx| this.find_step(true, cx)))
            .on_action(cx.listener(|this, _: &FindPrevious, _, cx| this.find_step(false, cx)))
            .on_action(cx.listener(Self::close_find))
            .size_full()
            .flex()
            .flex_col()
            .children(self.render_find_bar(cx))
            .child(editor)
    }
}

impl CodeEditor {
    /// Öneri listesi: yarım sözcüğün hemen altında, her şeyin üstünde.
    fn render_completions(&self, cx: &Context<Self>) -> Option<impl IntoElement> {
        let menu = self.completions.as_ref()?;
        let layout = self.layout.as_ref()?;
        let (line, col) = self.line_col(menu.list.range.start);
        let shaped = layout.lines.get(line)?;
        let position = point(
            layout.text_origin.x + shaped.x_for_index(col) - px(6.),
            layout.text_origin.y
                + px((line + 1) as f32 * crate::settings::editor_line_height() + 2.),
        );
        let rows = menu
            .list
            .items
            .iter()
            .enumerate()
            .skip(menu.top)
            .take(MENU_ROWS)
            .map(|(ix, item)| {
                let selected = ix == menu.selected;
                let color = match item.kind {
                    Kind::Column => theme::text(),
                    Kind::Table => theme::icon_table(),
                    Kind::Keyword => theme::syntax_keyword(),
                    Kind::Schema => theme::icon_schema(),
                    Kind::Function => theme::syntax_number(),
                };
                div()
                    .id(("completion", ix))
                    .h(px(24.))
                    .px_2()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .rounded_sm()
                    .when(selected, |row| row.bg(theme::selection()))
                    .hover(|row| row.bg(theme::hover()))
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, window, cx| {
                            this.accept_completion(ix, window, cx);
                            cx.stop_propagation();
                        }),
                    )
                    .child(
                        div()
                            .w(px(44.))
                            .flex_shrink_0()
                            .text_xs()
                            .text_color(theme::text_faint())
                            .child(item.kind.label()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .truncate()
                            .text_color(color)
                            .child(item.label.clone()),
                    )
                    .child(
                        div()
                            .max_w(px(140.))
                            .truncate()
                            .text_xs()
                            .text_color(theme::text_faint())
                            .child(item.detail.clone()),
                    )
            });
        let count = menu.list.items.len();
        Some(
            deferred(
                anchored().position(position).snap_to_window().child(
                    div()
                        .w(px(340.))
                        .p_1()
                        .flex()
                        .flex_col()
                        .rounded_md()
                        .border_1()
                        .border_color(theme::line_strong())
                        .bg(theme::bg_raised())
                        .shadow_lg()
                        .font_family(theme::DATA_FONT)
                        .text_size(px(12.))
                        .children(rows)
                        .when(count > MENU_ROWS, |menu_box| {
                            menu_box.child(
                                div()
                                    .px_2()
                                    .pt_1()
                                    .text_xs()
                                    .text_color(theme::text_faint())
                                    .child(format!("{count} öneri   ↑↓ seç   ↵ ekle   esc kapat")),
                            )
                        }),
                ),
            )
            .with_priority(1),
        )
    }
}

// ---- Çizim ----

struct CodeElement {
    editor: Entity<CodeEditor>,
}

struct Prepaint {
    lines: Vec<ShapedLine>,
    numbers: Vec<ShapedLine>,
    selections: Vec<PaintQuad>,
    cursor: Option<PaintQuad>,
    text_origin: Point<Pixels>,
}

impl Element for CodeElement {
    type RequestLayoutState = ();
    type PrepaintState = Prepaint;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    /// Yükseklik = satır sayısı × satır yüksekliği. Kaydırma kabı buna göre kayar.
    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let lines = self.editor.read(cx).line_count();
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height =
            px(lines as f32 * crate::settings::editor_line_height() + PADDING_Y * 2.).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Prepaint {
        let editor = self.editor.read(cx);
        let style = window.text_style();
        let font_size = px(crate::settings::editor_font_size());
        let (cursor_line, cursor_col) = editor.line_col(editor.cursor_offset());

        let mut lines = Vec::new();
        let mut numbers = Vec::new();
        let starts = editor.line_starts();
        // Önceki satırdan süren bir `/* ... */` yorumunun içinde miyiz?
        let mut in_block_comment = false;
        for (ix, start) in starts.iter().enumerate() {
            let end = starts
                .get(ix + 1)
                .map(|next| next - 1)
                .unwrap_or(editor.content.len());
            let text = &editor.content[*start..end];
            let runs = if editor.plain {
                vec![run(text.len(), &style.font(), theme::text())]
            } else {
                highlight_with_blocks(text, &style.font(), &mut in_block_comment)
            };
            lines.push(window.text_system().shape_line(
                SharedString::from(text.to_string()),
                font_size,
                &runs,
                None,
            ));

            let number = (ix + 1).to_string();
            let color = if ix == cursor_line {
                theme::text_muted()
            } else {
                theme::text_faint()
            };
            numbers.push(window.text_system().shape_line(
                SharedString::from(number.clone()),
                font_size,
                &[run(number.len(), &style.font(), color)],
                None,
            ));
        }

        // Boşken: soluk bir ipucu (gerçek içerik değil, yalnızca çizim).
        if editor.content.is_empty() {
            lines[0] = window.text_system().shape_line(
                editor.placeholder.clone(),
                font_size,
                &[run(
                    editor.placeholder.len(),
                    &style.font(),
                    theme::syntax_comment(),
                )],
                None,
            );
        }

        // Yatay kaydırma: en uzun satıra göre sınırla; imleç hareket ettiyse onu göster.
        let visible = f32::from(bounds.size.width) - GUTTER_WIDTH - 12.;
        let content_width = lines
            .iter()
            .map(|l| f32::from(l.width()))
            .fold(0., f32::max);
        editor.visible_width.set(visible);
        editor.content_width.set(content_width);
        let mut scroll_x = editor
            .scroll_x
            .get()
            .min((content_width - visible + 24.).max(0.));
        if editor.reveal_x.replace(false) && !editor.content.is_empty() {
            let x = f32::from(lines[cursor_line].x_for_index(cursor_col));
            if x < scroll_x {
                scroll_x = (x - 24.).max(0.);
            } else if x > scroll_x + visible {
                scroll_x = x - visible + 24.;
            }
        }
        editor.scroll_x.set(scroll_x);
        let text_origin = point(
            bounds.left() + px(GUTTER_WIDTH - scroll_x),
            bounds.top() + px(PADDING_Y),
        );

        // Seçim: başlangıç ile bitiş arasındaki her satır için bir dikdörtgen.
        let mut selections = Vec::new();
        // Arama sonuçları, seçimin altında. Aranan metin tek satırdır.
        for range in editor.find_matches() {
            let line = starts.partition_point(|start| *start <= range.start) - 1;
            let Some(shaped) = lines.get(line) else {
                continue;
            };
            let top = text_origin.y + px(line as f32 * crate::settings::editor_line_height());
            let x = |offset: usize| text_origin.x + shaped.x_for_index(offset - starts[line]);
            selections.push(fill(
                Bounds::from_corners(
                    point(x(range.start), top),
                    point(
                        x(range.end),
                        top + px(crate::settings::editor_line_height()),
                    ),
                ),
                theme::hover(),
            ));
        }
        if !editor.selected_range.is_empty() {
            let (start_line, start_col) = editor.line_col(editor.selected_range.start);
            let (end_line, end_col) = editor.line_col(editor.selected_range.end);
            for line in start_line..=end_line {
                let shaped = &lines[line];
                let from = if line == start_line {
                    shaped.x_for_index(start_col)
                } else {
                    px(0.)
                };
                let to = if line == end_line {
                    shaped.x_for_index(end_col)
                } else {
                    // Satır sonunu da seçili göster (yeni satır karakteri).
                    shaped.width() + px(6.)
                };
                let top = text_origin.y + px(line as f32 * crate::settings::editor_line_height());
                selections.push(fill(
                    Bounds::from_corners(
                        point(text_origin.x + from, top),
                        point(
                            text_origin.x + to,
                            top + px(crate::settings::editor_line_height()),
                        ),
                    ),
                    theme::text_selection(),
                ));
            }
        }

        let cursor = editor.selected_range.is_empty().then(|| {
            let x = if editor.content.is_empty() {
                px(0.)
            } else {
                lines[cursor_line].x_for_index(cursor_col)
            };
            fill(
                Bounds::new(
                    point(
                        text_origin.x + x,
                        text_origin.y
                            + px(cursor_line as f32 * crate::settings::editor_line_height() + 2.),
                    ),
                    size(px(2.), px(crate::settings::editor_line_height() - 4.)),
                ),
                theme::accent(),
            )
        });

        Prepaint {
            lines,
            numbers,
            selections,
            cursor,
            text_origin,
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        prepaint: &mut Prepaint,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus_handle = self.editor.read(cx).focus_handle.clone();

        // Sürükleyerek seçim: fare editörden çıksa da hareketleri al.
        let editor = self.editor.clone();
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble && event.pressed_button == Some(MouseButton::Left) {
                editor.update(cx, |editor, cx| {
                    if editor.is_selecting {
                        editor.drag_to(event.position, window, cx);
                    }
                });
            }
        });
        window.handle_input(
            &focus_handle,
            ElementInputHandler::new(bounds, self.editor.clone()),
            cx,
        );

        for selection in prepaint.selections.drain(..) {
            window.paint_quad(selection);
        }

        let line_height = px(crate::settings::editor_line_height());
        let origin = prepaint.text_origin;
        for (ix, line) in prepaint.lines.iter().enumerate() {
            let y = origin.y + px(ix as f32 * crate::settings::editor_line_height());
            line.paint(
                point(origin.x, y),
                line_height,
                gpui::TextAlign::Left,
                None,
                window,
                cx,
            )
            .ok();
        }

        if focus_handle.is_focused(window) {
            if let Some(cursor) = prepaint.cursor.take() {
                window.paint_quad(cursor);
            }
        }

        // Satır numarası şeridi metnin ÜSTÜNE çizilir: sola kaydırılan metin altında kalır.
        window.paint_quad(fill(
            Bounds::new(
                bounds.origin,
                size(px(GUTTER_WIDTH - 4.), bounds.size.height),
            ),
            theme::bg_sunken(),
        ));
        window.paint_quad(fill(
            Bounds::new(
                bounds.origin,
                size(px(GUTTER_WIDTH - 10.), bounds.size.height),
            ),
            theme::bg_app(),
        ));
        for (ix, number) in prepaint.numbers.iter().enumerate() {
            let y = origin.y + px(ix as f32 * crate::settings::editor_line_height());
            // Numaralar sağa yaslı: şeridin sağ kenarından 18 px içeride biter.
            let number_x = bounds.left() + px(GUTTER_WIDTH - 18.) - number.width();
            number
                .paint(
                    point(number_x, y),
                    line_height,
                    gpui::TextAlign::Left,
                    None,
                    window,
                    cx,
                )
                .ok();
        }

        // Uzun satırlar varsa altta ince bir yatay kaydırma göstergesi.
        {
            let editor = self.editor.read(cx);
            let visible = editor.visible_width.get();
            let content = editor.content_width.get() + 24.;
            let viewport = editor.scroll.bounds();
            if content > visible && visible > 0. && viewport.size.height > px(0.) {
                let track_left = f32::from(viewport.left()) + GUTTER_WIDTH;
                let thumb = (visible * visible / content).max(24.);
                let ratio = (editor.scroll_x.get() / (content - visible)).clamp(0., 1.);
                let x = track_left + ratio * (visible - thumb);
                window.paint_quad(
                    fill(
                        Bounds::new(
                            point(px(x), viewport.bottom() - px(6.)),
                            size(px(thumb), px(4.)),
                        ),
                        theme::scrollbar(),
                    )
                    .corner_radii(px(2.)),
                );
            }
        }

        let lines = std::mem::take(&mut prepaint.lines);
        self.editor.update(cx, |editor, _| {
            editor.layout = Some(EditorLayout {
                lines,
                text_origin: origin,
                scroll_y: editor.scroll.offset().y,
            });
        });
    }
}

fn run(len: usize, font: &gpui::Font, color: Rgba) -> TextRun {
    TextRun {
        len,
        font: font.clone(),
        color: color.into(),
        background_color: None,
        underline: None,
        strikethrough: None,
    }
}

// ---- SQL vurgulama ----

#[derive(Clone, Copy, PartialEq, Debug)]
enum Token {
    Plain,
    Keyword,
    String,
    Number,
    Comment,
}

pub const KEYWORDS: &[&str] = &[
    "ADD",
    "ALL",
    "ALTER",
    "AND",
    "AS",
    "ASC",
    "AVG",
    "BEGIN",
    "BETWEEN",
    "BLOB",
    "BY",
    "CASE",
    "CHECK",
    "COLUMN",
    "COMMIT",
    "COUNT",
    "CREATE",
    "CROSS",
    "DECLARE",
    "DEFAULT",
    "DELETE",
    "DESC",
    "DISTINCT",
    "DROP",
    "ELSE",
    "END",
    "EXEC",
    "EXISTS",
    "EXPLAIN",
    "FALSE",
    "FOREIGN",
    "FROM",
    "FULL",
    "GROUP",
    "HAVING",
    "IF",
    "IN",
    "INDEX",
    "INNER",
    "INSERT",
    "INTEGER",
    "INTO",
    "IS",
    "JOIN",
    "KEY",
    "LEFT",
    "LIKE",
    "LIMIT",
    "MAX",
    "MERGE",
    "MIN",
    "NOT",
    "NULL",
    "OFFSET",
    "ON",
    "OR",
    "ORDER",
    "OUTER",
    "PRAGMA",
    "PRIMARY",
    "PROCEDURE",
    "REAL",
    "RECURSIVE",
    "REFERENCES",
    "REPLACE",
    "RIGHT",
    "ROLLBACK",
    "SELECT",
    "SET",
    "SUM",
    "TABLE",
    "TEXT",
    "THEN",
    "TOP",
    "TRANSACTION",
    "TRIGGER",
    "TRUE",
    "TRUNCATE",
    "UNION",
    "UNIQUE",
    "UPDATE",
    "VALUES",
    "VIEW",
    "WHEN",
    "WHERE",
    "WITH",
];

/// Bir satırı (uzunluk, tür) parçalarına ayırır. Satır satır çalışır: çok satırlı
/// string ve /* */ yorumları şimdilik vurgulanmaz.
fn tokenize(line: &str) -> Vec<(usize, Token)> {
    let mut out: Vec<(usize, Token)> = Vec::new();
    let mut push = |len: usize, token: Token| {
        if let Some(last) = out.last_mut().filter(|last| last.1 == token) {
            last.0 += len;
        } else if len > 0 {
            out.push((len, token));
        }
    };
    let mut rest = line;
    while let Some(ch) = rest.chars().next() {
        let (len, token) = if rest.starts_with("--") {
            (rest.len(), Token::Comment)
        } else if ch == '\'' || ch == '"' {
            // Kapanan tırnağa kadar ('' kaçışı da dahil).
            let mut end = rest.len();
            let mut chars = rest.char_indices().skip(1).peekable();
            while let Some((ix, c)) = chars.next() {
                if c == ch {
                    if chars.peek().map(|(_, next)| *next) == Some(ch) {
                        chars.next();
                        continue;
                    }
                    end = ix + c.len_utf8();
                    break;
                }
            }
            (end, Token::String)
        } else if ch.is_ascii_digit() {
            let len = rest
                .find(|c: char| !(c.is_ascii_digit() || c == '.'))
                .unwrap_or(rest.len());
            (len, Token::Number)
        } else if ch.is_alphabetic() || ch == '_' {
            let len = rest
                .find(|c: char| !(c.is_alphanumeric() || c == '_'))
                .unwrap_or(rest.len());
            let word = rest[..len].to_ascii_uppercase();
            let token = if KEYWORDS.binary_search(&word.as_str()).is_ok() {
                Token::Keyword
            } else {
                Token::Plain
            };
            (len, token)
        } else {
            (ch.len_utf8(), Token::Plain)
        };
        push(len, token);
        rest = &rest[len..];
    }
    out
}

fn highlight_runs(line: &str, font: &gpui::Font) -> Vec<TextRun> {
    if line.is_empty() {
        return vec![run(0, font, theme::text())];
    }
    tokenize(line)
        .into_iter()
        .map(|(len, token)| {
            let mut font = font.clone();
            let color = match token {
                Token::Plain => theme::text(),
                Token::Keyword => theme::syntax_keyword(),
                Token::String => theme::syntax_string(),
                Token::Number => theme::syntax_number(),
                Token::Comment => {
                    font.style = FontStyle::Italic;
                    theme::syntax_comment()
                }
            };
            run(len, &font, color)
        })
        .collect()
}

/// `line`'da (metin sabiti ve `--` yorumu dışında) bir `/*` başlangıcının yeri.
fn block_comment_start(line: &str) -> Option<usize> {
    let bytes = line.as_bytes();
    let mut quote: Option<u8> = None;
    let mut ix = 0;
    while ix < bytes.len() {
        let byte = bytes[ix];
        match quote {
            Some(q) if byte == q => quote = None,
            Some(_) => {}
            None => match byte {
                b'\'' | b'"' => quote = Some(byte),
                b'-' if bytes.get(ix + 1) == Some(&b'-') => return None,
                b'/' if bytes.get(ix + 1) == Some(&b'*') => return Some(ix),
                _ => {}
            },
        }
        ix += 1;
    }
    None
}

/// Satırı renklendirir; `/* ... */` yorumları birden çok satıra yayılabilir:
/// `in_block` önceki satırdan gelen durumu taşır ve bu satırın sonundaki durumla güncellenir.
fn highlight_with_blocks(line: &str, font: &gpui::Font, in_block: &mut bool) -> Vec<TextRun> {
    let mut comment_font = font.clone();
    comment_font.style = FontStyle::Italic;
    let mut runs = Vec::new();
    let mut pos = 0;
    while pos < line.len() {
        if *in_block {
            match line[pos..].find("*/") {
                Some(close) => {
                    let end = pos + close + 2;
                    runs.push(run(end - pos, &comment_font, theme::syntax_comment()));
                    pos = end;
                    *in_block = false;
                }
                None => {
                    runs.push(run(
                        line.len() - pos,
                        &comment_font,
                        theme::syntax_comment(),
                    ));
                    pos = line.len();
                }
            }
        } else {
            match block_comment_start(&line[pos..]) {
                Some(open) => {
                    if open > 0 {
                        runs.extend(highlight_runs(&line[pos..pos + open], font));
                    }
                    pos += open;
                    *in_block = true;
                    // `/*` iki karakterini yorumun parçası say (aynı satırda kapanabilir).
                    let after = pos + 2;
                    match line[after.min(line.len())..].find("*/") {
                        Some(close) => {
                            let end = after + close + 2;
                            runs.push(run(end - pos, &comment_font, theme::syntax_comment()));
                            pos = end;
                            *in_block = false;
                        }
                        None => {
                            runs.push(run(
                                line.len() - pos,
                                &comment_font,
                                theme::syntax_comment(),
                            ));
                            pos = line.len();
                        }
                    }
                }
                None => {
                    runs.extend(highlight_runs(&line[pos..], font));
                    pos = line.len();
                }
            }
        }
    }
    if runs.is_empty() {
        runs.push(run(0, font, theme::text()));
    }
    runs
}

// ---- Hangi ifade çalıştırılacak? ----

/// `cursor`'un içinde bulunduğu SQL ifadesinin aralığı. İfadeler `;` ile ayrılır;
/// tırnak içindeki ve `--` yorumlarındaki `;` sayılmaz. İmleç iki ifade arasındaki
/// boşluktaysa bir öncekini seçer.
/// Metni `;` ile ifadelere böler (ham parçalar, boşlar dahil). Metin sabitleri ('...'),
/// tırnaklı adlar ("..." / `...`), `--` ve `/* */` yorumları, Postgres'in `$$...$$`
/// gövdeleri içindeki `;` bölmez.
fn raw_statements(text: &str) -> Vec<Range<usize>> {
    let bytes = text.as_bytes();
    let mut statements = Vec::new();
    let mut start = 0;
    let mut ix = 0;
    while ix < bytes.len() {
        match bytes[ix] {
            q @ (b'\'' | b'"' | b'`') => {
                ix += 1;
                while ix < bytes.len() && bytes[ix] != q {
                    ix += 1;
                }
            }
            b'-' if bytes.get(ix + 1) == Some(&b'-') => {
                while ix < bytes.len() && bytes[ix] != b'\n' {
                    ix += 1;
                }
            }
            b'/' if bytes.get(ix + 1) == Some(&b'*') => {
                ix += 2;
                while ix + 1 < bytes.len() && !(bytes[ix] == b'*' && bytes[ix + 1] == b'/') {
                    ix += 1;
                }
                ix += 1;
            }
            b'$' => {
                // $etiket$ ... $etiket$ (etiket boş olabilir: $$).
                let tag_end = text[ix + 1..]
                    .find(|ch: char| !(ch.is_alphanumeric() || ch == '_'))
                    .map(|n| ix + 1 + n);
                if let Some(end) = tag_end.filter(|end| bytes.get(*end) == Some(&b'$')) {
                    let tag = &text[ix..=end];
                    if let Some(close) = text[end + 1..].find(tag) {
                        ix = end + 1 + close + tag.len() - 1;
                    } else {
                        ix = bytes.len();
                    }
                }
            }
            b';' => {
                statements.push(start..ix + 1);
                start = ix + 1;
            }
            _ => {}
        }
        ix += 1;
    }
    statements.push(start..text.len().max(start));
    statements
}

/// Yalnızca yorum ve boşluktan oluşan parça mı?
fn is_blank_statement(text: &str) -> bool {
    let mut rest = text.trim();
    loop {
        rest = rest.trim_start();
        if let Some(after) = rest.strip_prefix("--") {
            rest = after.split_once('\n').map(|(_, tail)| tail).unwrap_or("");
        } else if let Some(after) = rest.strip_prefix("/*") {
            rest = after.split_once("*/").map(|(_, tail)| tail).unwrap_or("");
        } else {
            break;
        }
    }
    rest.trim_end_matches(';').trim().is_empty()
}

/// T-SQL metnini çalıştırılacak parçalara böler. `GO` satırları (SSMS'in batch ayırıcısı,
/// sunucuya gönderilmez) her zaman böler. Aradaki batch `;` ile bölünür; ama değişken
/// (`DECLARE`), `BEGIN ... END` bloğu ya da prosedür/fonksiyon/tetikleyici tanımı içeriyorsa
/// bütün olarak çalışmalıdır: parçaları tek başına anlamsızdır.
fn tsql_statements(text: &str) -> Vec<Range<usize>> {
    let mut statements = Vec::new();
    let mut batch_start = 0;
    let mut line_start = 0;
    let mut push_batch = |batch: Range<usize>| {
        let body = &text[batch.clone()];
        let words = crate::db::sql_words(body, false);
        let defines_module = words.iter().enumerate().any(|(ix, word)| {
            matches!(word.as_str(), "CREATE" | "ALTER")
                && words[ix + 1..].iter().take(3).any(|next| {
                    matches!(next.as_str(), "PROC" | "PROCEDURE" | "FUNCTION" | "TRIGGER")
                })
        });
        let has_block = words.iter().enumerate().any(|(ix, word)| {
            word == "BEGIN"
                && !matches!(
                    words.get(ix + 1).map(String::as_str),
                    None | Some("TRAN" | "TRANSACTION")
                )
        });
        if defines_module || has_block || words.iter().any(|word| word == "DECLARE") {
            statements.push(batch);
        } else {
            statements.extend(
                raw_statements(body)
                    .into_iter()
                    .map(|range| batch.start + range.start..batch.start + range.end),
            );
        }
    };
    for line in text.split_inclusive('\n') {
        let mut words = line.trim().trim_end_matches(';').split_whitespace();
        let is_go = words
            .next()
            .is_some_and(|word| word.eq_ignore_ascii_case("go"))
            && words.next().is_none();
        if is_go {
            push_batch(batch_start..line_start);
            batch_start = line_start + line.len();
        }
        line_start += line.len();
    }
    push_batch(batch_start..text.len());
    statements
}

/// Metindeki boş olmayan ifadeler ("Tümünü çalıştır" için).
pub fn split_statements(text: &str, tsql: bool) -> Vec<Range<usize>> {
    let statements = if tsql {
        tsql_statements(text)
    } else {
        raw_statements(text)
    };
    statements
        .into_iter()
        .filter(|range| !is_blank_statement(&text[range.clone()]))
        .collect()
}

pub fn statement_at(text: &str, cursor: usize, tsql: bool) -> Range<usize> {
    let statements = if tsql {
        tsql_statements(text)
    } else {
        raw_statements(text)
    };
    // İmleç bir `GO` satırındaysa hiçbir parçanın içinde değildir: öncekini seç.
    let ix = statements
        .iter()
        .position(|range| cursor <= range.end && cursor >= range.start)
        .or_else(|| statements.iter().rposition(|range| range.end <= cursor))
        .unwrap_or(statements.len() - 1);
    // İmleç boş bir parçadaysa (örn. son `;`'den sonra) öncekine dön.
    let ix = (0..=ix)
        .rev()
        .find(|ix| !is_blank_statement(&text[statements[*ix].clone()]))
        .unwrap_or(ix);
    statements[ix].clone()
}

#[cfg(test)]
mod pure_tests {
    use super::*;

    #[test]
    fn keywords_are_sorted() {
        let mut sorted = KEYWORDS.to_vec();
        sorted.sort();
        assert_eq!(sorted, KEYWORDS);
    }

    #[test]
    fn picks_statement_under_cursor() {
        let text = "SELECT 1;\nSELECT 'a;b' -- x;y\n  FROM t;\n\n";
        let first = statement_at(text, 3, false);
        assert_eq!(text[first].trim(), "SELECT 1;");
        let second = statement_at(text, 15, false);
        assert_eq!(text[second].trim(), "SELECT 'a;b' -- x;y\n  FROM t;");
        // Sondaki boşlukta: son ifade.
        let last = statement_at(text, text.len(), false);
        assert_eq!(text[last].trim(), "SELECT 'a;b' -- x;y\n  FROM t;");
    }

    #[test]
    fn block_comments_span_lines() {
        let font = gpui::font("Menlo");
        let mut in_block = false;
        let lens = |runs: Vec<TextRun>| runs.iter().map(|r| r.len).sum::<usize>();
        let line1 = "SELECT 1 /* başla";
        assert_eq!(
            lens(highlight_with_blocks(line1, &font, &mut in_block)),
            line1.len()
        );
        assert!(in_block);
        let line2 = "hâlâ yorum */ FROM t";
        let runs = highlight_with_blocks(line2, &font, &mut in_block);
        assert_eq!(lens(runs.clone()), line2.len());
        assert!(!in_block);
        assert_eq!(runs[0].len, "hâlâ yorum */".len());
        // Metin içindeki /* yorum başlatmaz.
        let mut in_block = false;
        highlight_with_blocks("SELECT '/*' FROM t", &font, &mut in_block);
        assert!(!in_block);
    }

    #[test]
    fn splits_scripts() {
        let text = "SELECT 1; /* a;b */ SELECT 2;\n-- c;d\nCREATE FUNCTION f() RETURNS int AS $$ BEGIN RETURN 1; END; $$ LANGUAGE plpgsql;\nSELECT $tag$x;y$tag$;\n  -- son\n";
        let parts: Vec<&str> = split_statements(text, false)
            .into_iter()
            .map(|r| text[r].trim())
            .collect();
        assert_eq!(parts.len(), 4, "{parts:?}");
        assert!(parts[2].contains("RETURN 1; END;"));
        assert!(parts[3].ends_with("$tag$x;y$tag$;"));
    }

    #[test]
    fn splits_tsql() {
        let parts = |text: &str| -> Vec<String> {
            split_statements(text, true)
                .into_iter()
                .map(|range| text[range].trim().to_string())
                .collect()
        };
        assert_eq!(
            parts("SELECT 1; SELECT 2\nGO\nSELECT 3\ngo\n"),
            ["SELECT 1;", "SELECT 2", "SELECT 3"]
        );
        // Değişken, blok ve prosedür içeren batch bölünmez.
        for batch in [
            "DECLARE @x int = 1; SELECT @x;",
            "BEGIN TRY SELECT 1; END TRY BEGIN CATCH PRINT 'x'; END CATCH",
            "CREATE OR ALTER PROCEDURE p AS SELECT 1; SELECT 2;",
        ] {
            assert_eq!(
                parts(&format!("{batch}\nGO\nSELECT 9")),
                [batch, "SELECT 9"]
            );
        }
        assert_eq!(parts("BEGIN TRAN; SELECT 1; COMMIT;").len(), 3);
        // İmleç GO satırındayken üstteki batch.
        let text = "SELECT 1\nGO\nSELECT 2";
        assert_eq!(text[statement_at(text, 10, true)].trim(), "SELECT 1");
    }

    #[test]
    fn tokenizes_sql() {
        let line = "select name, 'it''s' from t -- note";
        let tokens = tokenize(line);
        let kinds: Vec<Token> = tokens.iter().map(|(_, t)| *t).collect();
        assert_eq!(
            kinds,
            [
                Token::Keyword,
                Token::Plain,
                Token::String,
                Token::Plain,
                Token::Keyword,
                Token::Plain,
                Token::Comment
            ]
        );
        // Parçalar satırın tamamını, eksiksiz kaplamalı.
        assert_eq!(tokens.iter().map(|(len, _)| len).sum::<usize>(), line.len());
    }
}
