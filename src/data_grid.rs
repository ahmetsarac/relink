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

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ops::{Range, RangeInclusive};
use std::path::PathBuf;

use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, AppContext, Bounds, ClipboardItem, Context, CursorStyle, Entity, FocusHandle,
    Focusable, FontWeight, InteractiveElement, IntoElement, KeyBinding, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Point, Render,
    ScrollHandle, ScrollStrategy, SharedString, StatefulInteractiveElement, Styled, Subscription,
    Task, UniformListScrollHandle, Window, actions, anchored, canvas, deferred, div, point, px,
    uniform_list,
};

use crate::db::{QueryResult, RowChange, Value};
use crate::export::{self, Cell, Format};
use crate::text_input::{TextInput, TextInputEvent};
use crate::theme;

actions!(
    data_grid,
    [
        CopyCell,
        CopyWithHeaders,
        EditCell,
        OpenValueEditor,
        FollowLink,
        MoveUp,
        MoveDown,
        MoveLeft,
        MoveRight,
        ExtendUp,
        ExtendDown,
        ExtendLeft,
        ExtendRight,
        FirstRow,
        LastRow,
        SelectAllCells,
        CloseMenu,
    ]
);

const CONTEXT: &str = "DataGrid";

/// Uygulama açılırken bir kez çağrılır.
pub fn bind_keys(cx: &mut App) {
    let c = Some(CONTEXT);
    cx.bind_keys([
        KeyBinding::new("cmd-c", CopyCell, c),
        KeyBinding::new("cmd-shift-c", CopyWithHeaders, c),
        KeyBinding::new("enter", EditCell, c),
        KeyBinding::new("shift-enter", OpenValueEditor, c),
        KeyBinding::new("cmd-enter", FollowLink, c),
        KeyBinding::new("up", MoveUp, c),
        KeyBinding::new("down", MoveDown, c),
        KeyBinding::new("left", MoveLeft, c),
        KeyBinding::new("right", MoveRight, c),
        KeyBinding::new("shift-up", ExtendUp, c),
        KeyBinding::new("shift-down", ExtendDown, c),
        KeyBinding::new("shift-left", ExtendLeft, c),
        KeyBinding::new("shift-right", ExtendRight, c),
        KeyBinding::new("cmd-up", FirstRow, c),
        KeyBinding::new("cmd-down", LastRow, c),
        KeyBinding::new("cmd-a", SelectAllCells, c),
        KeyBinding::new("escape", CloseMenu, c),
    ]);
}

const ROW_HEIGHT: f32 = 24.;
/// Bundan uzun değerler çift tıklanınca hücrede değil büyük düzenleyicide açılır.
const LONG_VALUE: usize = 120;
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

/// Grid'in dışarıya bildirdiği olaylar.
pub enum DataGridEvent {
    /// Başlığına tıklanan sütun (sıra numarası). Sıralamayı grid'in sahibi yapar
    /// (tablo sekmesi sorguyu `ORDER BY` ile yeniden çalıştırır).
    SortRequested(usize),
    /// Hücre büyük düzenleyicide açılmak isteniyor (çift tık uzun/çok satırlı değerde,
    /// ya da ⇧↵). Pencereyi grid'in sahibi açar.
    ValueEditorRequested { row: usize, column: usize },
    /// Sona yaklaşıldı ve sonuç kesilmişti: grid'in sahibi sonraki partiyi getirsin
    /// (`offset` = şu anki satır sayısı) ve `append_rows` ile eklesin.
    LoadMore { offset: usize },
    /// Yabancı anahtar sütunundaki hücrenin gösterdiği satır açılsın (⌘↵ ya da menü).
    FollowLink { row: usize, column: usize },
}

/// Sona bu kadar satır kala sonraki parti istenir.
const LOAD_MORE_MARGIN: usize = 200;

pub struct DataGrid {
    result: QueryResult,
    /// Sonuç bir sınırda kesildi mi (alt bilgide gösterilir).
    truncated: bool,
    column_widths: Vec<f32>,
    /// Etkin (imleçteki) hücre: (satır, sütun).
    selected: Option<(usize, usize)>,
    /// Seçimin öbür köşesi: seçim, `anchor` ile `selected` arasındaki dikdörtgendir.
    /// ⇧ ile tıklayınca / oklarla genişletince sabit kalır.
    anchor: Option<(usize, usize)>,
    /// Sağ tık menüsü (açıksa konumu).
    context_menu: Option<Point<Pixels>>,
    /// Alt bilgide kısa bir mesaj ("3 satır kopyalandı").
    notice: Option<String>,
    /// INSERT ve dosya adı için tablo adı ve sütun adlarının tırnak karakteri.
    export_table: String,
    export_quote: char,
    export_task: Option<Task<()>>,
    /// Sonraki parti yükleniyor; yükleme hatası.
    loading_more: bool,
    temporal: Vec<bool>,
    /// Sütun bir yabancı anahtarsa bağlandığı tablonun adı.
    links: Vec<Option<String>>,
    load_more_error: Option<String>,
    focus_handle: FocusHandle,
    /// Dikey kaydırma: uniform_list'in kendi tutamacı.
    rows_scroll: UniformListScrollHandle,
    /// Yatay kaydırma: dıştaki kabın tutamacı.
    columns_scroll: ScrollHandle,
    drag: Option<Drag>,
    /// `Some`: başlıklar tıklanabilir; içindeki değer şu anki sıralama (sütun, artan mı).
    sorting: Option<Option<(usize, bool)>>,

    // ---- Düzenleme (yalnızca birincil anahtarı olan tablolarda açılır) ----
    editable: bool,
    /// Var olan satırlarda değiştirilen hücreler: (satır, sütun) → yeni değer (`None` = NULL).
    edits: HashMap<(usize, usize), Option<String>>,
    /// Silinmek üzere işaretlenen var olan satırlar.
    deleted: BTreeSet<usize>,
    /// Eklenen satırlar, sonuç satırlarının ARKASINDA gösterilir. Her hücre:
    /// `None` = hiç yazılmadı (veritabanının varsayılanı), `Some(None)` = NULL, `Some(Some(v))`.
    inserted: Vec<Vec<Option<Option<String>>>>,
    /// Şu an düzenlenen hücre ve içindeki metin kutusu.
    editing: Option<CellEditor>,
}

struct CellEditor {
    row: usize,
    column: usize,
    input: Entity<TextInput>,
    _subscription: Subscription,
}

/// Bir hücrede gösterilecek değer: bekleyen bir değişiklik varsa o.
enum Shown<'a> {
    Original(&'a Value),
    /// Değiştirilmiş ya da yeni satıra yazılmış değer (`None` = NULL).
    Changed(Option<&'a str>),
    /// Yeni satırda hiç yazılmamış hücre: veritabanının varsayılanı kullanılacak.
    Default,
}

impl gpui::EventEmitter<DataGridEvent> for DataGrid {}

impl DataGrid {
    pub fn new(result: QueryResult, truncated: bool, cx: &mut Context<Self>) -> Self {
        let column_widths = estimate_column_widths(&result);
        Self {
            result,
            truncated,
            column_widths,
            selected: None,
            anchor: None,
            context_menu: None,
            notice: None,
            export_table: "sonuc".into(),
            export_quote: '"',
            export_task: None,
            loading_more: false,
            temporal: Vec::new(),
            links: Vec::new(),
            load_more_error: None,
            focus_handle: cx.focus_handle(),
            rows_scroll: UniformListScrollHandle::new(),
            columns_scroll: ScrollHandle::new(),
            drag: None,
            sorting: None,
            editable: false,
            edits: HashMap::new(),
            deleted: BTreeSet::new(),
            inserted: Vec::new(),
            editing: None,
        }
    }

    /// Başlıkları tıklanabilir yapar ve şu anki sıralamayı (sütun, artan mı) gösterir.
    pub fn sortable(mut self, current: Option<(usize, bool)>) -> Self {
        self.sorting = Some(current);
        self
    }

    pub fn column_names(&self) -> &[String] {
        &self.result.columns
    }

    pub fn column_widths(&self) -> &[f32] {
        &self.column_widths
    }

    /// Yeniden yüklenen bir tabloda, kullanıcının ayarladığı sütun genişliklerini korur.
    pub fn with_column_widths(mut self, widths: Vec<f32>) -> Self {
        if widths.len() == self.column_widths.len() {
            self.column_widths = widths;
        }
        self
    }

    /// Hücre düzenlemeyi açar (tablo sekmesi, birincil anahtar varsa).
    pub fn editable(mut self, editable: bool) -> Self {
        self.editable = editable;
        self
    }

    /// Dışa aktarırken kullanılacak tablo adı (`INSERT INTO ...`, dosya adı) ve tırnak.
    pub fn with_export_target(mut self, table: impl Into<String>, quote: char) -> Self {
        self.export_table = table.into();
        self.export_quote = quote;
        self
    }

    /// Sonraki partiyi ekler ("devamını yükle"). `truncated`: hâlâ devamı var mı.
    pub fn append_rows(&mut self, rows: Vec<Vec<Value>>, truncated: bool, cx: &mut Context<Self>) {
        self.result.rows.extend(rows);
        self.truncated = truncated;
        self.loading_more = false;
        self.load_more_error = None;
        cx.notify();
    }

    pub fn load_more_failed(&mut self, error: String, cx: &mut Context<Self>) {
        self.loading_more = false;
        self.load_more_error = Some(error);
        cx.notify();
    }

    /// Görünen satırlar sona yaklaştıysa sonraki partiyi iste (bir seferde bir istek).
    fn maybe_load_more(&mut self, visible_end: usize, cx: &mut Context<Self>) {
        if self.truncated
            && !self.loading_more
            && self.load_more_error.is_none()
            && visible_end + LOAD_MORE_MARGIN >= self.base_rows()
        {
            self.loading_more = true;
            let offset = self.base_rows();
            cx.emit(DataGridEvent::LoadMore { offset });
        }
    }

    /// Sonuçtaki satır sayısı (yeni eklenenler hariç).
    pub fn row_count(&self) -> usize {
        self.result.rows.len()
    }

    /// Satırlar bu yönde (`down`: aşağı) daha kayabilir mi? Izgarayı içeren bir kaydırma
    /// alanı (alt alta sonuçlar) tekerleği ızgara kenara dayanınca devralır.
    pub fn can_scroll_rows(&self, down: bool) -> bool {
        let state = self.rows_scroll.0.borrow();
        let (offset, max) = (
            state.base_handle.offset().y,
            state.base_handle.max_offset().y,
        );
        // gpui'de kaydırma payı negatiftir: en üstte 0, en altta -max.
        if down {
            offset > -max + px(0.5)
        } else {
            offset < px(-0.5)
        }
    }

    fn base_rows(&self) -> usize {
        self.result.rows.len()
    }

    fn total_rows(&self) -> usize {
        self.base_rows() + self.inserted.len()
    }

    fn shown(&self, row: usize, column: usize) -> Shown<'_> {
        if row < self.base_rows() {
            match self.edits.get(&(row, column)) {
                Some(value) => Shown::Changed(value.as_deref()),
                None => Shown::Original(&self.result.rows[row][column]),
            }
        } else {
            match self
                .inserted
                .get(row - self.base_rows())
                .and_then(|r| r.get(column))
            {
                Some(Some(value)) => Shown::Changed(value.as_deref()),
                _ => Shown::Default,
            }
        }
    }

    // ---- Düzenleme ----

    /// Kaydedilmeyi bekleyen değişiklik sayısı (değişen, silinen ve eklenen satırlar).
    pub fn change_count(&self) -> usize {
        let edited_rows: BTreeSet<usize> = self
            .edits
            .keys()
            .map(|(row, _)| *row)
            .filter(|row| !self.deleted.contains(row))
            .collect();
        edited_rows.len() + self.deleted.len() + self.inserted.len()
    }

    pub fn is_editable(&self) -> bool {
        self.editable
    }

    pub fn has_selection(&self) -> bool {
        self.selected.is_some()
    }

    /// Hücrenin içine bir metin kutusu koyar. Enter kaydeder (henüz veritabanına değil,
    /// bekleyen değişikliklere), Esc vazgeçer.
    fn start_edit(
        &mut self,
        row: usize,
        column: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.editable || self.deleted.contains(&row) {
            return;
        }
        let text = match self.shown(row, column) {
            // İkili veriyi metin olarak düzenlemek anlamsız.
            Shown::Original(Value::Blob(_)) => return,
            Shown::Original(Value::Null) | Shown::Changed(None) | Shown::Default => String::new(),
            Shown::Original(value) => value.to_string(),
            Shown::Changed(Some(text)) => text.to_string(),
        };
        self.commit_edit(cx);
        // Satır ekranın dışındaysa (örn. seçip kaydırdıktan sonra Enter) oraya kay: grid
        // yalnızca görünen satırları çizer. `Nearest` görünen satırda hiç kaydırmaz;
        // `Center` her seferinde ortalar ve tıklanan satır imlecin altından kayardı.
        self.rows_scroll
            .scroll_to_item(row, ScrollStrategy::Nearest);
        let input = cx.new(|cx| TextInput::new("", cx).compact().with_text(text));
        let subscription = cx.subscribe_in(&input, window, |this, _input, event, window, cx| {
            match event {
                TextInputEvent::Submit => this.commit_edit(cx),
                TextInputEvent::Cancel => {
                    this.editing = None;
                    cx.notify();
                }
            }
            // Düzenleme bitti: klavye yeniden grid'e (ok tuşları, Enter, ⌘C).
            this.focus_handle.focus(window, cx);
        });
        // Odağı olay bittikten sonra ver: fare olayı hâlâ dağıtılırken grid'in kendi
        // "tıklanınca odaklan" davranışı odağı geri alabiliyor.
        let focus = input.focus_handle(cx);
        window.defer(cx, move |window, cx| focus.focus(window, cx));
        self.selected = Some((row, column));
        self.editing = Some(CellEditor {
            row,
            column,
            input,
            _subscription: subscription,
        });
        cx.notify();
    }

    /// Açık bir hücre düzenlemesi varsa yazılanı bekleyen değişikliklere alır.
    pub fn commit_edit(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self.editing.take() else {
            return;
        };
        let text = editor.input.read(cx).text().to_string();
        self.set_cell(editor.row, editor.column, Some(text), cx);
    }

    fn set_cell(
        &mut self,
        row: usize,
        column: usize,
        value: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let base = self.base_rows();
        if row < base {
            // Asıl değere geri dönüldüyse değişiklik değildir.
            let unchanged = match (&value, &self.result.rows[row][column]) {
                (None, Value::Null) => true,
                (Some(text), original) if !matches!(original, Value::Null) => {
                    *text == original.to_string()
                }
                _ => false,
            };
            if unchanged {
                self.edits.remove(&(row, column));
            } else {
                self.edits.insert((row, column), value);
            }
        } else if let Some(new_row) = self.inserted.get_mut(row - base) {
            new_row[column] = Some(value);
        }
        cx.notify();
    }

    /// Seçili hücreleri NULL yapar.
    pub fn set_selected_null(&mut self, cx: &mut Context<Self>) {
        self.commit_edit(cx);
        let Some((rows, columns)) = self.selection() else {
            return;
        };
        for row in rows {
            if self.editable && !self.deleted.contains(&row) {
                for column in columns.clone() {
                    self.set_cell(row, column, None, cx);
                }
            }
        }
    }

    /// Sona boş bir satır ekler; hücreleri yazılana kadar "DEFAULT" kalır.
    pub fn add_row(&mut self, cx: &mut Context<Self>) {
        if !self.editable {
            return;
        }
        self.commit_edit(cx);
        self.inserted.push(vec![None; self.result.columns.len()]);
        let row = self.total_rows() - 1;
        self.selected = Some((row, 0));
        self.rows_scroll.scroll_to_item(row, ScrollStrategy::Bottom);
        cx.notify();
    }

    /// Seçili satırları silinecek olarak işaretler (hepsi işaretliyse işareti kaldırır).
    /// Henüz kaydedilmemiş yeni satırlar doğrudan çıkarılır.
    pub fn toggle_delete_selected(&mut self, cx: &mut Context<Self>) {
        self.commit_edit(cx);
        let Some((rows, _)) = self.selection() else {
            return;
        };
        if !self.editable {
            return;
        }
        let base = self.base_rows();
        let existing: Vec<usize> = rows.clone().filter(|row| *row < base).collect();
        let all_marked =
            !existing.is_empty() && existing.iter().all(|row| self.deleted.contains(row));
        for row in existing {
            if all_marked {
                self.deleted.remove(&row);
            } else {
                self.deleted.insert(row);
            }
        }
        // Yeni satırlar: sondan başa çıkar ki sıralar kaymasın.
        let new_rows: Vec<usize> = rows.filter(|row| *row >= base).collect();
        for row in new_rows.iter().rev() {
            if row - base < self.inserted.len() {
                self.inserted.remove(row - base);
            }
        }
        if !new_rows.is_empty() {
            self.selected = None;
            self.anchor = None;
        }
        cx.notify();
    }

    pub fn discard_changes(&mut self, cx: &mut Context<Self>) {
        self.editing = None;
        self.edits.clear();
        self.deleted.clear();
        self.inserted.clear();
        if self
            .selected
            .is_some_and(|(row, _)| row >= self.base_rows())
        {
            self.selected = None;
        }
        cx.notify();
    }

    /// Bekleyen değişiklikleri veritabanına gönderilecek biçime çevirir. Satırlar, birincil
    /// anahtar sütunlarının (`key_columns`) ASIL değerleriyle bulunur.
    pub fn pending_changes(&self, key_columns: &[usize]) -> Result<Vec<RowChange>, String> {
        let names = &self.result.columns;
        let key_of = |row: usize| -> Result<Vec<(String, Option<String>)>, String> {
            key_columns
                .iter()
                .map(|&column| {
                    Ok((
                        names[column].clone(),
                        param(&self.result.rows[row][column])?,
                    ))
                })
                .collect()
        };

        let mut changes = Vec::new();
        for &row in &self.deleted {
            changes.push(RowChange::Delete { key: key_of(row)? });
        }
        let mut updates: BTreeMap<usize, Vec<(String, Option<String>)>> = BTreeMap::new();
        for ((row, column), value) in &self.edits {
            if !self.deleted.contains(row) {
                updates
                    .entry(*row)
                    .or_default()
                    .push((names[*column].clone(), value.clone()));
            }
        }
        for (row, mut set) in updates {
            set.sort();
            changes.push(RowChange::Update {
                key: key_of(row)?,
                set,
            });
        }
        for new_row in &self.inserted {
            let values = new_row
                .iter()
                .enumerate()
                .filter_map(|(column, cell)| {
                    cell.clone().map(|value| (names[column].clone(), value))
                })
                .collect();
            changes.push(RowChange::Insert { values });
        }
        Ok(changes)
    }

    /// Hücrenin şu an gösterilen değeri: `Some(None)` = NULL. İkili veride `None`.
    pub fn cell_value(&self, row: usize, column: usize) -> Option<Option<String>> {
        if row >= self.total_rows() || column >= self.result.columns.len() {
            return None;
        }
        match self.shown(row, column) {
            Shown::Original(Value::Blob(_)) => None,
            Shown::Original(Value::Null) | Shown::Changed(None) => Some(None),
            Shown::Original(value) => Some(Some(value.to_string())),
            Shown::Changed(Some(text)) => Some(Some(text.to_string())),
            Shown::Default => Some(Some(String::new())),
        }
    }

    /// İkili (BLOB) hücrenin baytları (bekleyen değişiklik yoksa).
    pub fn cell_bytes(&self, row: usize, column: usize) -> Option<Vec<u8>> {
        match self.result.rows.get(row)?.get(column)? {
            Value::Blob(bytes) if !self.edits.contains_key(&(row, column)) => Some(bytes.clone()),
            _ => None,
        }
    }

    /// Tarih/zaman sütunları: çift tık takvimli büyük düzenleyiciyi açar.
    pub fn with_temporal_columns(mut self, temporal: Vec<bool>) -> Self {
        self.temporal = temporal;
        self
    }

    /// Yabancı anahtar sütunları: hedef tablonun adı (menüde ve düğmede görünür).
    pub fn with_links(mut self, links: Vec<Option<String>>) -> Self {
        self.links = links;
        self
    }

    /// Seçili hücre bir yabancı anahtardaysa hedef tablonun adı.
    pub fn selected_link(&self) -> Option<&str> {
        let (_, column) = self.selected?;
        self.links.get(column)?.as_deref()
    }

    pub fn follow_link(&mut self, _: &FollowLink, _: &mut Window, cx: &mut Context<Self>) {
        self.commit_edit(cx);
        if let (Some((row, column)), true) = (self.selected, self.selected_link().is_some()) {
            cx.emit(DataGridEvent::FollowLink { row, column });
        }
    }

    /// Hücredeki değer sayı mı (SQL'e tırnaksız yazılır)?
    pub fn is_number(&self, row: usize, column: usize) -> bool {
        row < self.total_rows()
            && matches!(
                self.shown(row, column),
                Shown::Original(Value::Integer(_) | Value::Real(_) | Value::Numeric(_))
            )
    }

    /// Bu hücre düzenlenebilir mi (tablo düzenlenebilir, satır silinmek üzere değil)?
    pub fn can_edit(&self, row: usize) -> bool {
        self.editable && row < self.total_rows() && !self.deleted.contains(&row)
    }

    /// Dışarıdan (büyük düzenleyiciden) gelen değeri bekleyen değişikliklere yazar.
    pub fn set_cell_value(
        &mut self,
        row: usize,
        column: usize,
        value: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if self.can_edit(row) && column < self.result.columns.len() {
            self.set_cell(row, column, value, cx);
        }
    }

    pub fn selected(&self) -> Option<(usize, usize)> {
        self.selected
    }

    fn open_value_editor(&mut self, _: &OpenValueEditor, _: &mut Window, cx: &mut Context<Self>) {
        self.commit_edit(cx);
        if let Some((row, column)) = self.selected {
            if self.cell_value(row, column).is_some() || self.cell_bytes(row, column).is_some() {
                cx.emit(DataGridEvent::ValueEditorRequested { row, column });
            }
        }
    }

    /// Çift tık: kısa değer hücrenin içinde, uzun ya da çok satırlı değer büyük
    /// düzenleyicide açılır. Düzenlenemeyen grid'de büyük düzenleyici yalnızca okumak için.
    fn double_click(
        &mut self,
        row: usize,
        column: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(value) = self.cell_value(row, column) else {
            // İkili değer: görüntüleyicide aç.
            if self.cell_bytes(row, column).is_some() {
                self.commit_edit(cx);
                self.selected = Some((row, column));
                cx.emit(DataGridEvent::ValueEditorRequested { row, column });
            }
            return;
        };
        let temporal = self.temporal.get(column).copied().unwrap_or(false);
        let long = temporal
            || value
                .as_deref()
                .is_some_and(|text| text.contains('\n') || text.chars().count() > LONG_VALUE);
        if long || !self.can_edit(row) {
            self.commit_edit(cx);
            self.selected = Some((row, column));
            cx.emit(DataGridEvent::ValueEditorRequested { row, column });
            cx.notify();
        } else {
            self.start_edit(row, column, window, cx);
        }
    }

    fn edit_cell(&mut self, _: &EditCell, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((row, column)) = self.selected {
            self.double_click(row, column, window, cx);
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

    // ---- Seçim ----

    /// Seçili dikdörtgen: (satırlar, sütunlar).
    pub fn selection(&self) -> Option<(RangeInclusive<usize>, RangeInclusive<usize>)> {
        let (row, column) = self.selected?;
        let (anchor_row, anchor_column) = self.anchor.unwrap_or((row, column));
        Some((
            row.min(anchor_row)..=row.max(anchor_row),
            column.min(anchor_column)..=column.max(anchor_column),
        ))
    }

    fn in_selection(&self, row: usize, column: usize) -> bool {
        self.selection()
            .is_some_and(|(rows, columns)| rows.contains(&row) && columns.contains(&column))
    }

    /// Hücreyi etkin yapar; `extend`: seçimi oraya kadar genişlet (⇧).
    fn select(&mut self, row: usize, column: usize, extend: bool, cx: &mut Context<Self>) {
        let rows = self.total_rows();
        let columns = self.result.columns.len();
        if rows == 0 || columns == 0 {
            return;
        }
        let cell = (row.min(rows - 1), column.min(columns - 1));
        if !extend || self.selected.is_none() {
            self.anchor = Some(cell);
        } else if self.anchor.is_none() {
            self.anchor = self.selected;
        }
        self.selected = Some(cell);
        self.notice = None;
        self.rows_scroll
            .scroll_to_item(cell.0, ScrollStrategy::Nearest);
        self.reveal_column(cell.1);
        cx.notify();
    }

    /// Sütun görünen alanın dışındaysa yatayda kaydırır.
    fn reveal_column(&self, column: usize) {
        let viewport = self.columns_scroll.bounds().size.width - px(SCROLLBAR_SIZE);
        if viewport <= px(0.) {
            return;
        }
        let left = px(ROW_NUMBER_WIDTH + self.column_widths[..column].iter().sum::<f32>());
        let right = left + px(self.column_widths[column]);
        let mut offset = self.columns_scroll.offset();
        let start = -offset.x;
        if right > start + viewport {
            offset.x = -(right - viewport);
        } else if left - px(ROW_NUMBER_WIDTH) < start {
            offset.x = -(left - px(ROW_NUMBER_WIDTH)).max(px(0.));
        } else {
            return;
        }
        self.columns_scroll.set_offset(offset);
    }

    fn step(
        &mut self,
        rows: isize,
        columns: isize,
        extend: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.editing.is_some() {
            self.commit_edit(cx);
            self.focus_handle.focus(window, cx);
        }
        let (row, column) = self.selected.unwrap_or((0, 0));
        let row = (row as isize + rows).max(0) as usize;
        let column = (column as isize + columns).max(0) as usize;
        self.select(row, column, extend, cx);
    }

    fn move_up(&mut self, _: &MoveUp, w: &mut Window, cx: &mut Context<Self>) {
        self.step(-1, 0, false, w, cx)
    }
    fn move_down(&mut self, _: &MoveDown, w: &mut Window, cx: &mut Context<Self>) {
        self.step(1, 0, false, w, cx)
    }
    fn move_left(&mut self, _: &MoveLeft, w: &mut Window, cx: &mut Context<Self>) {
        self.step(0, -1, false, w, cx)
    }
    fn move_right(&mut self, _: &MoveRight, w: &mut Window, cx: &mut Context<Self>) {
        self.step(0, 1, false, w, cx)
    }
    fn extend_up(&mut self, _: &ExtendUp, w: &mut Window, cx: &mut Context<Self>) {
        self.step(-1, 0, true, w, cx)
    }
    fn extend_down(&mut self, _: &ExtendDown, w: &mut Window, cx: &mut Context<Self>) {
        self.step(1, 0, true, w, cx)
    }
    fn extend_left(&mut self, _: &ExtendLeft, w: &mut Window, cx: &mut Context<Self>) {
        self.step(0, -1, true, w, cx)
    }
    fn extend_right(&mut self, _: &ExtendRight, w: &mut Window, cx: &mut Context<Self>) {
        self.step(0, 1, true, w, cx)
    }
    fn first_row(&mut self, _: &FirstRow, _: &mut Window, cx: &mut Context<Self>) {
        let column = self.selected.map(|(_, c)| c).unwrap_or(0);
        self.select(0, column, false, cx);
    }
    fn last_row(&mut self, _: &LastRow, _: &mut Window, cx: &mut Context<Self>) {
        let column = self.selected.map(|(_, c)| c).unwrap_or(0);
        self.select(usize::MAX, column, false, cx);
    }
    fn select_all_cells(&mut self, _: &SelectAllCells, _: &mut Window, cx: &mut Context<Self>) {
        if self.total_rows() == 0 {
            return;
        }
        self.anchor = Some((0, 0));
        self.selected = Some((
            self.total_rows() - 1,
            self.result.columns.len().saturating_sub(1),
        ));
        self.notice = None;
        cx.notify();
    }

    // ---- Kopyalama ve dışa aktarma ----

    /// Hücrenin dışa aktarılacak hali (bekleyen değişiklik varsa o).
    fn export_cell(&self, row: usize, column: usize) -> Cell {
        match self.shown(row, column) {
            Shown::Original(Value::Null) | Shown::Changed(None) | Shown::Default => Cell::Null,
            Shown::Original(Value::Integer(n)) => Cell::Number(n.to_string()),
            Shown::Original(Value::Real(n)) => Cell::Number(n.to_string()),
            Shown::Original(Value::Numeric(n)) => Cell::Number(n.clone()),
            Shown::Original(Value::Text(text)) => Cell::Text(text.clone()),
            Shown::Original(Value::Blob(bytes)) => Cell::Bytes(bytes.clone()),
            Shown::Changed(Some(text)) => Cell::Text(text.to_string()),
        }
    }

    /// Seçimdeki (ya da `all` ise tüm) satırlar ve sütunlar.
    fn export_data(&self, all: bool) -> (Vec<String>, Vec<Vec<Cell>>) {
        let full = (
            0..=self.total_rows().saturating_sub(1),
            0..=self.result.columns.len().saturating_sub(1),
        );
        let (rows, columns) = if all {
            full
        } else {
            self.selection().unwrap_or(full)
        };
        if self.total_rows() == 0 {
            return (self.result.columns.clone(), Vec::new());
        }
        let names = columns
            .clone()
            .map(|c| self.result.columns[c].clone())
            .collect();
        let data = rows
            .map(|row| {
                columns
                    .clone()
                    .map(|column| self.export_cell(row, column))
                    .collect()
            })
            .collect();
        (names, data)
    }

    fn table_ref(&self) -> String {
        let q = self.export_quote;
        self.export_table
            .split('.')
            .map(|part| format!("{q}{}{q}", part.replace(q, &format!("{q}{q}"))))
            .collect::<Vec<_>>()
            .join(".")
    }

    /// Seçimi panoya yazar.
    pub fn copy_selection(&mut self, format: Format, headers: bool, cx: &mut Context<Self>) {
        self.commit_edit(cx);
        let (columns, rows) = self.export_data(false);
        if rows.is_empty() {
            return;
        }
        let text = export::render(
            format,
            &columns,
            &rows,
            &self.table_ref(),
            self.export_quote,
            headers,
        );
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        let cells = rows.len() * columns.len();
        self.notice = Some(if cells == 1 {
            "Kopyalandı".to_string()
        } else {
            format!("{} satır kopyalandı ({})", rows.len(), format.label())
        });
        cx.notify();
    }

    fn copy_cell(&mut self, _: &CopyCell, _window: &mut Window, cx: &mut Context<Self>) {
        self.copy_selection(Format::Tsv, false, cx);
    }

    fn copy_with_headers(&mut self, _: &CopyWithHeaders, _: &mut Window, cx: &mut Context<Self>) {
        self.copy_selection(Format::Tsv, true, cx);
    }

    /// Tüm sonucu dosyaya yazar: önce macOS'un "Kaydet" penceresi açılır.
    pub fn export_to_file(&mut self, format: Format, cx: &mut Context<Self>) {
        self.commit_edit(cx);
        let (columns, rows) = self.export_data(true);
        let text = export::render(
            format,
            &columns,
            &rows,
            &self.table_ref(),
            self.export_quote,
            true,
        );
        let count = rows.len();
        let directory = std::env::var_os("HOME")
            .map(|home| PathBuf::from(home).join("Downloads"))
            .filter(|dir| dir.is_dir())
            .unwrap_or_else(|| PathBuf::from("/"));
        let name = format!(
            "{}.{}",
            self.export_table.rsplit('.').next().unwrap_or("sonuc"),
            format.extension()
        );
        let receiver = cx.prompt_for_new_path(&directory, Some(&name));
        self.export_task = Some(cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(path))) = receiver.await else {
                return;
            };
            let written = cx
                .background_spawn(async move { std::fs::write(&path, text).map(|_| path) })
                .await;
            this.update(cx, |this, cx| {
                this.notice = Some(match written {
                    Ok(path) => format!("{count} satır kaydedildi: {}", path.display()),
                    Err(error) => format!("Kaydedilemedi: {error}"),
                });
                cx.notify();
            })
            .ok();
        }));
    }

    fn close_menu(&mut self, _: &CloseMenu, _: &mut Window, cx: &mut Context<Self>) {
        if self.context_menu.take().is_some() {
            cx.notify();
        } else {
            cx.propagate();
        }
    }

    fn render_context_menu(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let position = self.context_menu?;
        let editable = self.editable;
        type Handler = Box<dyn Fn(&mut DataGrid, &mut Window, &mut Context<DataGrid>)>;
        let mut entries: Vec<Option<(SharedString, &'static str, Handler)>> = vec![
            Some((
                "Kopyala".into(),
                "⌘C",
                Box::new(|g, _, cx| g.copy_selection(Format::Tsv, false, cx)),
            )),
            Some((
                "Başlıklarla kopyala".into(),
                "⇧⌘C",
                Box::new(|g, _, cx| g.copy_selection(Format::Tsv, true, cx)),
            )),
            Some((
                "CSV olarak kopyala".into(),
                "",
                Box::new(|g, _, cx| g.copy_selection(Format::Csv, true, cx)),
            )),
            Some((
                "JSON olarak kopyala".into(),
                "",
                Box::new(|g, _, cx| g.copy_selection(Format::Json, true, cx)),
            )),
            Some((
                "Markdown olarak kopyala".into(),
                "",
                Box::new(|g, _, cx| g.copy_selection(Format::Markdown, true, cx)),
            )),
            Some((
                "INSERT olarak kopyala".into(),
                "",
                Box::new(|g, _, cx| g.copy_selection(Format::Insert, true, cx)),
            )),
            None,
            Some((
                "Tümünü CSV dosyasına kaydet…".into(),
                "",
                Box::new(|g, _, cx| g.export_to_file(Format::Csv, cx)),
            )),
            Some((
                "Tümünü JSON dosyasına kaydet…".into(),
                "",
                Box::new(|g, _, cx| g.export_to_file(Format::Json, cx)),
            )),
            Some((
                "Tümünü SQL dosyasına kaydet…".into(),
                "",
                Box::new(|g, _, cx| g.export_to_file(Format::Insert, cx)),
            )),
            None,
            Some((
                "Düzenleyicide aç".into(),
                "⇧↵",
                Box::new(|g, w, cx| g.open_value_editor(&OpenValueEditor, w, cx)),
            )),
        ];
        if let Some(target) = self.selected_link() {
            entries.insert(0, None);
            entries.insert(
                0,
                Some((
                    format!("İlgili kayda git → {target}").into(),
                    "⌘↵",
                    Box::new(|g, w, cx| g.follow_link(&FollowLink, w, cx)),
                )),
            );
        }
        if editable {
            entries.push(Some((
                "NULL yap".into(),
                "",
                Box::new(|g, _, cx| g.set_selected_null(cx)),
            )));
            entries.push(Some((
                "Satırı sil / geri al".into(),
                "",
                Box::new(|g, _, cx| g.toggle_delete_selected(cx)),
            )));
        }
        let items = entries
            .into_iter()
            .enumerate()
            .map(|(ix, entry)| match entry {
                None => div().my_1().h(px(1.)).bg(theme::line()).into_any_element(),
                Some((label, shortcut, handler)) => div()
                    .id(("grid-menu", ix))
                    .h(px(26.))
                    .px_2()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap_4()
                    .rounded_sm()
                    .cursor_pointer()
                    .hover(|style| style.bg(theme::hover()))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.context_menu = None;
                            handler(this, window, cx);
                            cx.notify();
                        }),
                    )
                    .child(label)
                    .child(div().text_color(theme::text_faint()).child(shortcut))
                    .into_any_element(),
            });
        Some(
            deferred(
                anchored().position(position).snap_to_window().child(
                    div()
                        .id("grid-menu")
                        .min_w(px(240.))
                        .p_1()
                        .flex()
                        .flex_col()
                        .rounded_md()
                        .border_1()
                        .border_color(theme::line_strong())
                        .bg(theme::bg_raised())
                        .shadow_lg()
                        .text_sm()
                        .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                            this.context_menu = None;
                            cx.notify();
                        }))
                        .children(items),
                ),
            )
            .with_priority(1)
            .into_any_element(),
        )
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
                        let sortable = self.sorting.is_some();
                        // Bu sütun şu an genişletiliyor mu (fare nerede olursa olsun).
                        let resizing = matches!(
                            self.drag,
                            Some(Drag::ResizeColumn { column: dragged, .. }) if dragged == column
                        );
                        let arrow = match self.sorting {
                            Some(Some((sorted, true))) if sorted == column => Some("↑"),
                            Some(Some((sorted, false))) if sorted == column => Some("↓"),
                            _ => None,
                        };
                        cell(*width)
                            .relative()
                            .h_full()
                            .flex()
                            .items_center()
                            .gap_1()
                            // Sağ kenar çizgisi: genişletilirken amber (kenar çubuğu
                            // ayırıcısı gibi 1 px), bırakılınca eski rengine döner.
                            .border_r_1()
                            .border_color(if resizing {
                                theme::accent()
                            } else {
                                theme::line()
                            })
                            .when(sortable, |header| {
                                header
                                    .cursor_pointer()
                                    .hover(|style| style.text_color(theme::text()))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |_this, _event, _window, cx| {
                                            cx.emit(DataGridEvent::SortRequested(column))
                                        }),
                                    )
                            })
                            .child(div().truncate().child(name.clone()))
                            .children(
                                arrow.map(|arrow| div().text_color(theme::accent()).child(arrow)),
                            )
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
                                    // Hover rengi yok: tutamaç fareyle birlikte kaydığı için
                                    // gpui hover durumunu bırakınca güncellemiyor, vurgu takılı
                                    // kalıyordu. Vurguyu `resizing` (sürükleme durumu) verir.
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
        let base = self.base_rows();
        let total = self.total_rows();
        let columns = self.result.columns.len();
        range
            .filter(|ix| *ix < total)
            .map(|ix| {
                let is_new = ix >= base;
                let is_deleted = self.deleted.contains(&ix);
                let marker = if is_new {
                    "+".to_string()
                } else if is_deleted {
                    "×".to_string()
                } else {
                    (ix + 1).to_string()
                };
                div()
                    .flex()
                    .flex_row()
                    .h(px(ROW_HEIGHT))
                    .items_center()
                    // Okumayı kolaylaştırmak için her ikinci satır biraz farklı.
                    .when(ix % 2 == 1, |row| row.bg(theme::bg_zebra()))
                    .when(is_new, |row| row.bg(theme::inserted_row()))
                    .when(is_deleted, |row| {
                        row.bg(theme::deleted_row())
                            .text_color(theme::text_faint())
                            .line_through()
                    })
                    .hover(|style| style.bg(theme::hover()))
                    .child(
                        cell(ROW_NUMBER_WIDTH)
                            .h_full()
                            .flex()
                            .items_center()
                            .justify_end()
                            .border_r_1()
                            .border_color(theme::line())
                            .text_color(if is_new {
                                theme::success()
                            } else if is_deleted {
                                theme::danger()
                            } else {
                                theme::text_faint()
                            })
                            .cursor_pointer()
                            // Satır numarasına tıklamak tüm satırı seçer (⇧ ile aralık).
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                                    this.commit_edit(cx);
                                    let last = this.result.columns.len().saturating_sub(1);
                                    if event.modifiers.shift && this.selected.is_some() {
                                        let anchor_row = this.anchor.map(|a| a.0).unwrap_or(ix);
                                        this.anchor = Some((anchor_row, 0));
                                        this.selected = Some((ix, last));
                                    } else {
                                        this.anchor = Some((ix, 0));
                                        this.selected = Some((ix, last));
                                    }
                                    this.notice = None;
                                    cx.notify();
                                }),
                            )
                            .child(marker),
                    )
                    .children(
                        (0..columns)
                            .zip(&self.column_widths)
                            .map(|(column, width)| self.render_cell(ix, column, *width, cx)),
                    )
                    .into_any_element()
            })
            .collect()
    }

    fn render_cell(&self, row: usize, column: usize, width: f32, cx: &Context<Self>) -> AnyElement {
        // Düzenlenen hücre: içinde metin kutusu.
        if let Some(editor) = self
            .editing
            .as_ref()
            .filter(|editor| editor.row == row && editor.column == column)
        {
            return div()
                .w(px(width))
                .flex_shrink_0()
                .h_full()
                // Sütun yönünde flex: çocuk (metin kutusu) yatayda hücrenin tamamını
                // kaplar. Satır yönünde olsaydı yalnızca içindeki yazı kadar genişlerdi.
                .flex()
                .flex_col()
                .justify_center()
                .px(px(1.))
                .child(editor.input.clone())
                .into_any_element();
        }

        let shown = self.shown(row, column);
        let (text, faint, is_number, changed) = match &shown {
            Shown::Original(Value::Null) => ("NULL".to_string(), true, false, false),
            Shown::Original(value) => (
                display_value(value),
                false,
                matches!(
                    value,
                    Value::Integer(_) | Value::Real(_) | Value::Numeric(_)
                ),
                false,
            ),
            Shown::Changed(None) => ("NULL".to_string(), true, false, true),
            Shown::Changed(Some(text)) => (display_text(text), false, false, true),
            Shown::Default => ("DEFAULT".to_string(), true, false, false),
        };
        let is_selected = self.selected == Some((row, column));
        let in_range = !is_selected && self.in_selection(row, column);
        cell(width)
            .h_full()
            .flex()
            .items_center()
            // Sayılar sağa yaslanır: basamaklar alt alta gelir.
            .when(is_number, |cell| cell.justify_end())
            .when(faint, |cell| cell.text_color(theme::text_faint()).italic())
            .when(changed && !is_selected && !in_range, |cell| {
                cell.bg(theme::changed_cell())
            })
            .when(in_range, |cell| cell.bg(theme::selection()))
            .when(is_selected, |cell| {
                cell.bg(theme::selection())
                    .border_1()
                    .border_color(theme::accent())
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    // Çift tık: hücreyi düzenle. Tek tık: seç (açık düzenlemeyi kaydederek).
                    if event.click_count >= 2 {
                        this.double_click(row, column, window, cx);
                    } else {
                        this.commit_edit(cx);
                        this.select(row, column, event.modifiers.shift, cx);
                    }
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, _window, cx| {
                    // Seçimin dışına sağ tıklandıysa önce o hücreyi seç.
                    this.commit_edit(cx);
                    if !this.in_selection(row, column) {
                        this.select(row, column, false, cx);
                    }
                    this.context_menu = Some(event.position);
                    cx.notify();
                }),
            )
            .child(text)
            .into_any_element()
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
        let row_count = self.base_rows();
        let list_rows = self.total_rows();
        let column_count = self.result.columns.len();
        let mut footer = if self.loading_more {
            format!("{row_count} satır, devamı yükleniyor…")
        } else if let Some(error) = &self.load_more_error {
            format!("{row_count} satır; devamı yüklenemedi: {error}")
        } else if self.truncated {
            format!("{row_count} satır yüklendi, kaydırdıkça devamı gelir · {column_count} sütun")
        } else {
            format!("{row_count} satır, {column_count} sütun")
        };
        if !self.inserted.is_empty() {
            footer.push_str(&format!(", {} yeni", self.inserted.len()));
        }
        // Seçili hücrenin yeri ("satır 12, price") ya da seçimin boyutu; varsa son mesaj.
        let position = self.notice.clone().or_else(|| {
            let (rows, columns) = self.selection()?;
            let (row, column) = self.selected?;
            if rows.start() == rows.end() && columns.start() == columns.end() {
                let name = self.result.columns.get(column)?;
                Some(format!("satır {}, {name}", row + 1))
            } else {
                Some(format!(
                    "{} satır × {} sütun seçili",
                    rows.end() - rows.start() + 1,
                    columns.end() - columns.start() + 1
                ))
            }
        });

        div()
            .key_context(CONTEXT)
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::copy_cell))
            .on_action(cx.listener(Self::copy_with_headers))
            .on_action(cx.listener(Self::edit_cell))
            .on_action(cx.listener(Self::open_value_editor))
            .on_action(cx.listener(Self::move_up))
            .on_action(cx.listener(Self::move_down))
            .on_action(cx.listener(Self::move_left))
            .on_action(cx.listener(Self::move_right))
            .on_action(cx.listener(Self::extend_up))
            .on_action(cx.listener(Self::extend_down))
            .on_action(cx.listener(Self::extend_left))
            .on_action(cx.listener(Self::extend_right))
            .on_action(cx.listener(Self::first_row))
            .on_action(cx.listener(Self::last_row))
            .on_action(cx.listener(Self::select_all_cells))
            .on_action(cx.listener(Self::close_menu))
            .children(self.render_context_menu(cx))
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
                                    list_rows,
                                    cx.processor(|this, range: Range<usize>, _window, cx| {
                                        this.maybe_load_more(range.end, cx);
                                        this.render_rows(range, cx)
                                    }),
                                )
                                .flex_1()
                                .font_family(theme::DATA_FONT)
                                .text_size(px(crate::settings::grid_font_size()))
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

/// Bekleyen değişikliğin metni (çok satırlıysa tek satıra indirilir).
fn display_text(text: &str) -> String {
    if text.contains('\n') {
        text.replace(['\r', '\n'], " ")
    } else {
        text.to_string()
    }
}

/// Bir değeri veritabanına parametre olarak gönderilecek metne çevirir (`None` = NULL).
fn param(value: &Value) -> Result<Option<String>, String> {
    match value {
        Value::Null => Ok(None),
        Value::Blob(_) => Err("İkili (BLOB) birincil anahtarlı satırlar düzenlenemiyor.".into()),
        other => Ok(Some(other.to_string())),
    }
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

/// Sonraki partiyi arka planda getirip grid'e ekler (tablo ve SQL sekmesi ortak).
pub fn load_more_rows(
    grid: gpui::Entity<crate::data_grid::DataGrid>,
    connection_id: usize,
    config: crate::connection::ConnectionConfig,
    sql: String,
    set: usize,
    offset: usize,
    cx: &mut gpui::App,
) -> gpui::Task<()> {
    use gpui::AppContext;
    let pool = crate::db::pool::Pool::global(cx);
    cx.spawn(async move |cx| {
        let result = cx
            .background_spawn(async move {
                pool.run(connection_id, &config, |driver| {
                    driver.fetch_page(&sql, set, offset, crate::settings::row_batch())
                })
            })
            .await;
        grid.update(cx, |grid, cx| match result {
            Ok(crate::db::QueryOutcome::Rows { result, truncated }) => {
                grid.append_rows(result.rows, truncated, cx)
            }
            Ok(_) => grid.load_more_failed("sorgu satır döndürmedi".into(), cx),
            Err(error) => grid.load_more_failed(error.to_string(), cx),
        });
    })
}
