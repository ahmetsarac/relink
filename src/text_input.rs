//! Tek satırlık metin kutusu. gpui'nin `examples/input.rs` örneğinden uyarlandı.
//!
//! Üç parçadan oluşur:
//! 1. `TextInput`: durum (metin, imleç/seçim) ve tuş eylemleri (actions).
//! 2. `EntityInputHandler`: işletim sistemi klavye girişini (Türkçe karakterler, IME,
//!    "~ + n" gibi birleşik tuşlar) bu arayüz üzerinden gönderir.
//! 3. `TextElement`: metni, seçimi ve imleci kendisi çizen özel bir eleman.

use std::ops::Range;

use crate::theme;
use gpui::DispatchPhase;
use gpui::{
    App, Bounds, ClipboardItem, ContentMask, Context, CursorStyle, ElementId, ElementInputHandler,
    Entity, EntityInputHandler, FocusHandle, Focusable, GlobalElementId, KeyBinding, LayoutId,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PaintQuad, Pixels, Point,
    ShapedLine, SharedString, Style, Task, TextRun, UTF16Selection, UnderlineStyle, Window,
    actions, div, fill, point, prelude::*, px, relative, size,
};
use std::time::Duration;

actions!(
    text_input,
    [
        Backspace,
        Delete,
        Left,
        Right,
        SelectLeft,
        SelectRight,
        SelectAll,
        Home,
        End,
        ShowCharacterPalette,
        Paste,
        Cut,
        Copy,
        Submit,
        Cancel,
        FocusNext,
        FocusPrevious,
        Undo,
        Redo,
    ]
);

/// Metin kutusunun dışarıya bildirdiği olaylar.
pub enum TextInputEvent {
    /// Kullanıcı Enter'a bastı (örn. filtreyi uygula).
    Submit,
    /// Kullanıcı Esc'ye bastı (örn. hücre düzenlemeden vazgeç).
    Cancel,
}

/// Tuş bağlamaları yalnızca "TextInput" bağlamında (odak bir metin kutusundayken) geçerli.
const CONTEXT: &str = "TextInput";

/// Şifre alanında her karakterin yerine çizilen işaret.
const MASK: char = '•';

/// Uygulama açılırken bir kez çağrılır.
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("backspace", Backspace, Some(CONTEXT)),
        KeyBinding::new("delete", Delete, Some(CONTEXT)),
        KeyBinding::new("left", Left, Some(CONTEXT)),
        KeyBinding::new("right", Right, Some(CONTEXT)),
        KeyBinding::new("shift-left", SelectLeft, Some(CONTEXT)),
        KeyBinding::new("shift-right", SelectRight, Some(CONTEXT)),
        KeyBinding::new("cmd-a", SelectAll, Some(CONTEXT)),
        KeyBinding::new("cmd-v", Paste, Some(CONTEXT)),
        KeyBinding::new("cmd-c", Copy, Some(CONTEXT)),
        KeyBinding::new("cmd-x", Cut, Some(CONTEXT)),
        KeyBinding::new("home", Home, Some(CONTEXT)),
        KeyBinding::new("end", End, Some(CONTEXT)),
        KeyBinding::new("cmd-left", Home, Some(CONTEXT)),
        KeyBinding::new("cmd-right", End, Some(CONTEXT)),
        KeyBinding::new("ctrl-cmd-space", ShowCharacterPalette, Some(CONTEXT)),
        KeyBinding::new("enter", Submit, Some(CONTEXT)),
        KeyBinding::new("escape", Cancel, Some(CONTEXT)),
        // Tab / ⇧Tab: formda sonraki / önceki alana.
        KeyBinding::new("cmd-z", Undo, Some(CONTEXT)),
        KeyBinding::new("cmd-shift-z", Redo, Some(CONTEXT)),
        KeyBinding::new("tab", FocusNext, Some(CONTEXT)),
        KeyBinding::new("shift-tab", FocusPrevious, Some(CONTEXT)),
    ]);
}

pub struct TextInput {
    focus_handle: FocusHandle,
    content: SharedString,
    /// Geri al / yinele: her biri bir düzenlemeden önceki (metin, seçim). Art arda ve
    /// kısa aralıkla yazılan harfler tek adım sayılır.
    undo_stack: Vec<(SharedString, Range<usize>)>,
    redo_stack: Vec<(SharedString, Range<usize>)>,
    last_edit: Option<std::time::Instant>,
    placeholder: SharedString,
    /// Seçili aralık (bayt olarak). Boşsa (`start == end`) bu sadece imleçtir.
    selected_range: Range<usize>,
    /// Seçim sağdan sola mı yapıldı? İmlecin hangi uçta olduğunu belirler.
    selection_reversed: bool,
    /// IME ile henüz tamamlanmamış (altı çizili) metin.
    marked_range: Option<Range<usize>>,
    /// Son çizimden kalan bilgiler: fareyle tıklanan yeri harfe çevirmek için.
    last_layout: Option<ShapedLine>,
    last_bounds: Option<Bounds<Pixels>>,
    /// Yatay kaydırma: metin kutudan uzunsa, imleç görünür kalsın diye metin bu kadar
    /// sola kaydırılarak çizilir. Her çizimde imlece göre yeniden hesaplanır.
    scroll_x: Pixels,
    /// Sürükleyerek seçerken fare kutunun dışındaysa son konumu ve metni o yöne kaydırmaya
    /// devam eden zamanlayıcı (fare kıpırdamasa da seçim büyüsün diye).
    drag_position: Option<Point<Pixels>>,
    drag_task: Option<Task<()>>,
    is_selecting: bool,
    /// Şifre alanı: her karakter `•` olarak çizilir, kopyalama kapalı.
    masked: bool,
    /// Grid hücresi içinde kullanılan küçük boy.
    compact: bool,
}

impl TextInput {
    pub fn new(placeholder: impl Into<SharedString>, cx: &mut Context<Self>) -> Self {
        Self {
            // Tab sırasına girsin.
            focus_handle: cx.focus_handle().tab_stop(true),
            content: SharedString::default(),
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            last_edit: None,
            placeholder: placeholder.into(),
            selected_range: 0..0,
            selection_reversed: false,
            marked_range: None,
            last_layout: None,
            last_bounds: None,
            scroll_x: px(0.),
            drag_position: None,
            drag_task: None,
            is_selecting: false,
            masked: false,
            compact: false,
        }
    }

    /// Grid hücresine sığan küçük boy: `TextInput::new(...).compact()`.
    pub fn compact(mut self) -> Self {
        self.compact = true;
        self
    }

    /// Şifre alanı yapar: `TextInput::new(...).masked()`.
    pub fn masked(mut self) -> Self {
        self.masked = true;
        self
    }

    /// Ekranda çizilen metin: maskeliyse her karakter için bir `•`.
    fn display_text(&self) -> SharedString {
        if self.masked {
            MASK.to_string().repeat(self.content.chars().count()).into()
        } else {
            self.content.clone()
        }
    }

    /// Metindeki bayt konumu → çizilen metindeki bayt konumu (maske `•` 3 bayttır).
    fn to_display(&self, offset: usize) -> usize {
        if self.masked {
            self.content[..offset].chars().count() * MASK.len_utf8()
        } else {
            offset
        }
    }

    /// Çizilen metindeki bayt konumu → metindeki bayt konumu.
    fn from_display(&self, offset: usize) -> usize {
        if self.masked {
            self.content
                .char_indices()
                .nth(offset / MASK.len_utf8())
                .map(|(ix, _)| ix)
                .unwrap_or(self.content.len())
        } else {
            offset
        }
    }

    /// Kutudaki metin.
    pub fn text(&self) -> &str {
        &self.content
    }

    /// Oluştururken başlangıç metni vermek için: `TextInput::new(...).with_text(...)`.
    pub fn with_text(mut self, text: impl Into<SharedString>) -> Self {
        self.content = text.into();
        self.selected_range = self.content.len()..self.content.len();
        self
    }

    /// Kutu boşken görünen soluk ipucunu değiştirir.
    pub fn set_placeholder(
        &mut self,
        placeholder: impl Into<SharedString>,
        cx: &mut Context<Self>,
    ) {
        self.placeholder = placeholder.into();
        cx.notify();
    }

    /// Metni dışarıdan değiştirir (örn. dosya seçiciden gelen yol). İmleç sona gider.
    pub fn set_text(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.content = text.into();
        self.selected_range = self.content.len()..self.content.len();
        self.selection_reversed = false;
        self.marked_range = None;
        cx.notify();
    }

    /// Metnin tamamını seçer: kutu dolu açılınca yazılan ilk harf eskisinin yerine geçsin.
    pub fn select_all_text(&mut self, cx: &mut Context<Self>) {
        self.selected_range = 0..self.content.len();
        self.selection_reversed = false;
        cx.notify();
    }

    // ---- Eylemler (tuş bağlamalarından gelir) ----

    fn left(&mut self, _: &Left, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.move_to(self.previous_boundary(self.cursor_offset()), window, cx);
        } else {
            self.move_to(self.selected_range.start, window, cx)
        }
    }

    fn right(&mut self, _: &Right, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.move_to(self.next_boundary(self.selected_range.end), window, cx);
        } else {
            self.move_to(self.selected_range.end, window, cx)
        }
    }

    fn select_left(&mut self, _: &SelectLeft, window: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.previous_boundary(self.cursor_offset()), window, cx);
    }

    fn select_right(&mut self, _: &SelectRight, window: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.next_boundary(self.cursor_offset()), window, cx);
    }

    fn select_all(&mut self, _: &SelectAll, window: &mut Window, cx: &mut Context<Self>) {
        self.move_to(0, window, cx);
        self.select_to(self.content.len(), window, cx)
    }

    fn home(&mut self, _: &Home, window: &mut Window, cx: &mut Context<Self>) {
        self.move_to(0, window, cx);
    }

    fn end(&mut self, _: &End, window: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.content.len(), window, cx);
    }

    fn backspace(&mut self, _: &Backspace, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            let prev = self.previous_boundary(self.cursor_offset());
            if self.cursor_offset() == prev {
                return;
            }
            self.select_to(prev, window, cx)
        }
        self.replace_text_in_range(None, "", window, cx)
    }

    fn delete(&mut self, _: &Delete, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            let next = self.next_boundary(self.cursor_offset());
            if self.cursor_offset() == next {
                return;
            }
            self.select_to(next, window, cx)
        }
        self.replace_text_in_range(None, "", window, cx)
    }

    fn show_character_palette(
        &mut self,
        _: &ShowCharacterPalette,
        window: &mut Window,
        _: &mut Context<Self>,
    ) {
        window.show_character_palette();
    }

    fn paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            // Tek satırlık kutu: satır sonlarını boşluğa çevir.
            self.replace_text_in_range(None, &text.replace('\n', " "), window, cx);
        }
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        // Şifre panoya kopyalanmaz.
        if !self.selected_range.is_empty() && !self.masked {
            cx.write_to_clipboard(ClipboardItem::new_string(
                self.content[self.selected_range.clone()].to_string(),
            ));
        }
    }

    fn cut(&mut self, _: &Cut, window: &mut Window, cx: &mut Context<Self>) {
        if !self.selected_range.is_empty() && !self.masked {
            cx.write_to_clipboard(ClipboardItem::new_string(
                self.content[self.selected_range.clone()].to_string(),
            ));
            self.replace_text_in_range(None, "", window, cx)
        }
    }

    // ---- Fare ----

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.is_selecting = true;
        if event.modifiers.shift {
            self.select_to(self.index_for_mouse_position(event.position), window, cx);
        } else {
            self.move_to(self.index_for_mouse_position(event.position), window, cx)
        }
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _window: &mut Window, _: &mut Context<Self>) {
        self.is_selecting = false;
        self.drag_position = None;
        self.drag_task = None;
    }

    /// Sürükleyerek seçim. Pencere düzeyinde dinlenir (bkz. `TextElement::paint`): gpui'nin
    /// `on_mouse_move`'u yalnızca fare kutunun üstündeyken çalışır, kenarı geçince seçim
    /// dururdu.
    fn drag_to(&mut self, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.index_for_mouse_position(position), window, cx);
        let outside = self
            .last_bounds
            .is_some_and(|bounds| position.x < bounds.left() || position.x > bounds.right());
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
                        .update_in(cx, |this, window, cx| this.drag_tick(window, cx))
                        .unwrap_or(false);
                    if !more {
                        break;
                    }
                }
            }));
        }
    }

    /// Fare kenarın dışında beklerken: seçimi görünen alanın bir adım ötesine uzatır;
    /// çizim imleci göstermek için metni o kadar kaydırır. Uzaklaştıkça hızlanır.
    fn drag_tick(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let (Some(position), Some(bounds), Some(line)) = (
            self.drag_position,
            self.last_bounds,
            self.last_layout.as_ref(),
        ) else {
            return false;
        };
        if !self.is_selecting {
            return false;
        }
        let right = position.x > bounds.right();
        let beyond = if right {
            position.x - bounds.right()
        } else {
            bounds.left() - position.x
        };
        let step = (beyond / 3.).clamp(px(4.), px(40.));
        let target = if right {
            self.scroll_x + bounds.size.width + step
        } else {
            self.scroll_x - step
        };
        let index = self.from_display(line.closest_index_for_x(target.max(px(0.))));
        self.select_to(index, window, cx);
        true
    }

    // ---- Yardımcılar ----

    fn undo(&mut self, _: &Undo, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((content, selection)) = self.undo_stack.pop() {
            self.redo_stack.push((
                std::mem::replace(&mut self.content, content),
                self.selected_range.clone(),
            ));
            self.selected_range = selection;
            self.last_edit = None;
            window.notify_text_input_changed(&self.focus_handle);
            cx.notify();
        }
    }

    fn redo(&mut self, _: &Redo, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((content, selection)) = self.redo_stack.pop() {
            self.undo_stack.push((
                std::mem::replace(&mut self.content, content),
                self.selected_range.clone(),
            ));
            self.selected_range = selection;
            self.last_edit = None;
            window.notify_text_input_changed(&self.focus_handle);
            cx.notify();
        }
    }

    fn move_to(&mut self, offset: usize, window: &Window, cx: &mut Context<Self>) {
        self.selected_range = offset..offset;
        self.selection_reversed = false;
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify()
    }

    fn cursor_offset(&self) -> usize {
        if self.selection_reversed {
            self.selected_range.start
        } else {
            self.selected_range.end
        }
    }

    fn index_for_mouse_position(&self, position: Point<Pixels>) -> usize {
        if self.content.is_empty() {
            return 0;
        }
        let (Some(bounds), Some(line)) = (self.last_bounds.as_ref(), self.last_layout.as_ref())
        else {
            return 0;
        };
        if position.y < bounds.top() {
            return 0;
        }
        if position.y > bounds.bottom() {
            return self.content.len();
        }
        self.from_display(line.closest_index_for_x(position.x - bounds.left() + self.scroll_x))
    }

    fn select_to(&mut self, offset: usize, window: &Window, cx: &mut Context<Self>) {
        if self.selection_reversed {
            self.selected_range.start = offset
        } else {
            self.selected_range.end = offset
        };
        if self.selected_range.end < self.selected_range.start {
            self.selection_reversed = !self.selection_reversed;
            self.selected_range = self.selected_range.end..self.selected_range.start;
        }
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify()
    }

    // İşletim sistemi konumları UTF-16 birimiyle verir; Rust `String`'i ise UTF-8 bayt
    // kullanır. Bu dört fonksiyon ikisi arasında çeviri yapar.

    fn offset_from_utf16(&self, offset: usize) -> usize {
        let mut utf8_offset = 0;
        let mut utf16_count = 0;
        for ch in self.content.chars() {
            if utf16_count >= offset {
                break;
            }
            utf16_count += ch.len_utf16();
            utf8_offset += ch.len_utf8();
        }
        utf8_offset
    }

    fn offset_to_utf16(&self, offset: usize) -> usize {
        let mut utf16_offset = 0;
        let mut utf8_count = 0;
        for ch in self.content.chars() {
            if utf8_count >= offset {
                break;
            }
            utf8_count += ch.len_utf8();
            utf16_offset += ch.len_utf16();
        }
        utf16_offset
    }

    fn range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.offset_to_utf16(range.start)..self.offset_to_utf16(range.end)
    }

    fn range_from_utf16(&self, range_utf16: &Range<usize>) -> Range<usize> {
        self.offset_from_utf16(range_utf16.start)..self.offset_from_utf16(range_utf16.end)
    }

    // Örnek burada `unicode-segmentation` crate'i ile "grapheme" sınırı kullanıyor.
    // Biz ek bağımlılık eklememek için karakter (char) sınırı kullanıyoruz; tek fark,
    // birden çok karakterden oluşan bazı emojilerde imlecin birkaç adımda geçmesi.

    fn previous_boundary(&self, offset: usize) -> usize {
        self.content[..offset]
            .char_indices()
            .next_back()
            .map(|(index, _)| index)
            .unwrap_or(0)
    }

    fn next_boundary(&self, offset: usize) -> usize {
        self.content[offset..]
            .chars()
            .next()
            .map(|ch| offset + ch.len_utf8())
            .unwrap_or(self.content.len())
    }
}

impl EntityInputHandler for TextInput {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.range_from_utf16(&range_utf16);
        actual_range.replace(self.range_to_utf16(&range));
        Some(self.content[range].to_string())
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.range_to_utf16(&self.selected_range),
            reversed: self.selection_reversed,
        })
    }

    fn set_selected_text_range(
        &mut self,
        range_utf16: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.selected_range = self.range_from_utf16(&range_utf16);
        self.selection_reversed = false;
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    fn text_length_utf16(
        &mut self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        Some(self.content.encode_utf16().count())
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        self.marked_range
            .as_ref()
            .map(|range| self.range_to_utf16(range))
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.marked_range = None;
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16
            .as_ref()
            .map(|range_utf16| self.range_from_utf16(range_utf16))
            .or(self.marked_range.clone())
            .unwrap_or(self.selected_range.clone());

        // Geri alma noktası: tek harf yazmaya devam ediliyorsa (1 sn içinde) yenisini açma.
        let typing = new_text.chars().count() == 1 && range.is_empty();
        let recent = self
            .last_edit
            .is_some_and(|at| at.elapsed() < std::time::Duration::from_secs(1));
        if self.marked_range.is_none() && !(typing && recent) {
            self.undo_stack
                .push((self.content.clone(), self.selected_range.clone()));
            if self.undo_stack.len() > 200 {
                self.undo_stack.remove(0);
            }
        }
        self.redo_stack.clear();
        self.last_edit = typing.then(std::time::Instant::now);

        self.content =
            (self.content[0..range.start].to_owned() + new_text + &self.content[range.end..])
                .into();
        self.selected_range = range.start + new_text.len()..range.start + new_text.len();
        self.selection_reversed = false;
        self.marked_range.take();
        window.notify_text_input_changed(&self.focus_handle);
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
        let range = range_utf16
            .as_ref()
            .map(|range_utf16| self.range_from_utf16(range_utf16))
            .or(self.marked_range.clone())
            .unwrap_or(self.selected_range.clone());

        self.content =
            (self.content[0..range.start].to_owned() + new_text + &self.content[range.end..])
                .into();
        if !new_text.is_empty() {
            self.marked_range = Some(range.start..range.start + new_text.len());
        } else {
            self.marked_range = None;
        }
        let insertion_start_utf16 = self.offset_to_utf16(range.start);
        let inserted_length_utf16 = new_text.encode_utf16().count();
        self.selected_range = new_selected_range_utf16
            .map(|selected| {
                self.range_from_utf16(
                    &(insertion_start_utf16 + selected.start.min(inserted_length_utf16)
                        ..insertion_start_utf16 + selected.end.min(inserted_length_utf16)),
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
        bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let last_layout = self.last_layout.as_ref()?;
        if last_layout.text != self.display_text() {
            return None;
        }
        let range = self.range_from_utf16(&range_utf16);
        Some(Bounds::from_corners(
            point(
                bounds.left() + last_layout.x_for_index(self.to_display(range.start))
                    - self.scroll_x,
                bounds.top(),
            ),
            point(
                bounds.left() + last_layout.x_for_index(self.to_display(range.end)) - self.scroll_x,
                bounds.bottom(),
            ),
        ))
    }

    fn selection_bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Bounds<Pixels>> {
        self.bounds_for_range(range_utf16, bounds, window, cx)
            .into_iter()
            .collect()
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        let line_point = self.last_bounds?.localize(&point)?;
        let last_layout = self.last_layout.as_ref()?;
        if last_layout.text != self.display_text() {
            return None;
        }
        let utf8_index =
            self.from_display(last_layout.closest_index_for_x(line_point.x + self.scroll_x));
        Some(self.offset_to_utf16(utf8_index))
    }
}

/// Metni, seçimi ve imleci çizen özel eleman. `div()` bunları yapamadığı için
/// gpui'nin alt seviye `Element` trait'ini kendimiz uyguluyoruz.
struct TextElement {
    input: Entity<TextInput>,
}

struct PrepaintState {
    line: Option<ShapedLine>,
    /// Bu çizimde kullanılan yatay kaydırma.
    scroll_x: Pixels,
    cursor: Option<PaintQuad>,
    selection: Option<PaintQuad>,
}

impl Element for TextElement {
    type RequestLayoutState = ();
    type PrepaintState = PrepaintState;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    /// 1) Yer iste: tam genişlik, bir satır yükseklik.
    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = window.line_height().into();
        (window.request_layout(style, [], cx), ())
    }

    /// 2) Çizime hazırlan: metni şekillendir, imleç ve seçim dikdörtgenlerini hesapla.
    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let input = self.input.read(cx);
        let content = input.display_text();
        let selected_range = input.to_display(input.selected_range.start)
            ..input.to_display(input.selected_range.end);
        let cursor = input.to_display(input.cursor_offset());
        let style = window.text_style();

        let (display_text, text_color) = if content.is_empty() {
            (input.placeholder.clone(), theme::text_faint().into())
        } else {
            (content, style.color)
        };

        let run = TextRun {
            len: display_text.len(),
            font: style.font(),
            color: text_color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let runs = if let Some(marked_range) = input.marked_range.as_ref().filter(|_| !input.masked)
        {
            vec![
                TextRun {
                    len: marked_range.start,
                    ..run.clone()
                },
                TextRun {
                    len: marked_range.end - marked_range.start,
                    underline: Some(UnderlineStyle {
                        color: Some(run.color),
                        thickness: px(1.0),
                        wavy: false,
                    }),
                    ..run.clone()
                },
                TextRun {
                    len: display_text.len() - marked_range.end,
                    ..run
                },
            ]
            .into_iter()
            .filter(|run| run.len > 0)
            .collect()
        } else {
            vec![run]
        };

        let font_size = style.font_size.to_pixels(window.rem_size());
        let line = window
            .text_system()
            .shape_line(display_text, font_size, &runs, None);

        // Yatay kaydırma: imleç kutunun içinde kalsın. Metin kısalınca (silince) boşluk
        // kalmasın diye en fazla "metin genişliği - kutu genişliği" kadar kaydırılır.
        let width = bounds.size.width;
        let cursor_pos = line.x_for_index(cursor);
        let caret = px(2.);
        let mut scroll_x = input.scroll_x;
        if cursor_pos - scroll_x > width - caret {
            scroll_x = cursor_pos - width + caret;
        }
        if cursor_pos < scroll_x {
            scroll_x = cursor_pos;
        }
        scroll_x = scroll_x
            .min((line.width() - width + caret).max(px(0.)))
            .max(px(0.));
        // Bundan sonraki her x, kaydırılmış başlangıca göre.
        let bounds = Bounds::new(point(bounds.left() - scroll_x, bounds.top()), bounds.size);

        let (selection, cursor) = if selected_range.is_empty() {
            (
                None,
                Some(fill(
                    Bounds::new(
                        point(bounds.left() + cursor_pos, bounds.top()),
                        size(px(1.5), bounds.bottom() - bounds.top()),
                    ),
                    theme::accent(),
                )),
            )
        } else {
            (
                Some(fill(
                    Bounds::from_corners(
                        point(
                            bounds.left() + line.x_for_index(selected_range.start),
                            bounds.top(),
                        ),
                        point(
                            bounds.left() + line.x_for_index(selected_range.end),
                            bounds.bottom(),
                        ),
                    ),
                    theme::text_selection(),
                )),
                None,
            )
        };
        PrepaintState {
            line: Some(line),
            scroll_x,
            cursor,
            selection,
        }
    }

    /// 3) Çiz: önce seçim, sonra metin, en üste imleç. Ayrıca işletim sistemine
    /// "klavye girişi bu kutuya gelsin" der (`handle_input`).
    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus_handle = self.input.read(cx).focus_handle.clone();
        window.handle_input(
            &focus_handle,
            ElementInputHandler::new(bounds, self.input.clone()),
            cx,
        );
        // Sürükleyerek seçim: fare kutudan çıksa da hareketleri al.
        let input = self.input.clone();
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble && event.pressed_button == Some(MouseButton::Left) {
                input.update(cx, |input, cx| {
                    if input.is_selecting {
                        input.drag_to(event.position, window, cx);
                    }
                });
            }
        });

        let scroll_x = prepaint.scroll_x;
        let line = prepaint.line.take().unwrap();
        // Kutunun dışına taşan (kaydırılmış) metin çizilmesin.
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            if let Some(selection) = prepaint.selection.take() {
                window.paint_quad(selection)
            }
            line.paint(
                point(bounds.left() - scroll_x, bounds.top()),
                window.line_height(),
                gpui::TextAlign::Left,
                None,
                window,
                cx,
            )
            .unwrap();

            if focus_handle.is_focused(window) {
                if let Some(cursor) = prepaint.cursor.take() {
                    window.paint_quad(cursor);
                }
            }
        });

        self.input.update(cx, |input, _cx| {
            input.last_layout = Some(line);
            input.last_bounds = Some(bounds);
            input.scroll_x = scroll_x;
        });
    }
}

impl Render for TextInput {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.focus_handle.is_focused(window);

        div()
            .key_context(CONTEXT)
            .track_focus(&self.focus_handle)
            .cursor(CursorStyle::IBeam)
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::left))
            .on_action(cx.listener(Self::right))
            .on_action(cx.listener(Self::select_left))
            .on_action(cx.listener(Self::select_right))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::home))
            .on_action(cx.listener(Self::end))
            .on_action(cx.listener(Self::show_character_palette))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::copy))
            .on_action(
                cx.listener(|_this, _: &Submit, _window, cx| cx.emit(TextInputEvent::Submit)),
            )
            .on_action(
                cx.listener(|_this, _: &Cancel, _window, cx| cx.emit(TextInputEvent::Cancel)),
            )
            .on_action(cx.listener(Self::undo))
            .on_action(cx.listener(Self::redo))
            .on_action(|_: &FocusNext, window, cx| window.focus_next(cx))
            .on_action(|_: &FocusPrevious, window, cx| window.focus_prev(cx))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .h(px(if self.compact { 22. } else { 30. }))
            .px(px(if self.compact { 4. } else { 8. }))
            .flex()
            .items_center()
            .overflow_hidden()
            .rounded_md()
            .bg(theme::bg_sunken())
            .border_1()
            .border_color(if focused {
                theme::accent()
            } else {
                theme::line()
            })
            .child(TextElement { input: cx.entity() })
    }
}

impl gpui::EventEmitter<TextInputEvent> for TextInput {}

impl Focusable for TextInput {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}
