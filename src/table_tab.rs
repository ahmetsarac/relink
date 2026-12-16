//! Bir tablonun verisini gösteren sekme: üstte filtre (`WHERE`) çubuğu, altta grid.
//!
//! Sıralama ve filtre **sunucuda** yapılır: sorgu `WHERE ... ORDER BY ...` ile yeniden
//! çalıştırılır. Böylece yalnızca ekrandaki 10.000 satır değil, tablonun tamamı sıralanır.
//!
//! Birincil anahtarı olan tablolarda veri düzenlenebilir: değişiklikler önce grid'de
//! bekler, "Kaydet" ile tek bir transaction içinde veritabanına yazılır.

use std::cell::RefCell;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, Context, Entity, Focusable, Subscription, Task, Window, div, prelude::*, px, svg,
};

use crate::assets::icon;
use crate::code_editor::CodeEditor;
use crate::connection::ConnectionConfig;
use crate::copy_button::{CopyButton, error_message};
use crate::data_grid::{DataGrid, DataGridEvent};
use crate::db::pool::Pool;
use crate::db::{ColumnInfo, ForeignLink, QueryOutcome, TableDetails};
use crate::text_input::{TextInput, TextInputEvent};
use crate::theme;
use crate::value_editor::{ValueEditor, ValueEditorEvent};

/// Sekmede veri mi, tablonun DDL'i mi görünüyor.
#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Data,
    Ddl,
}

/// DDL'in durumu: yükleniyor, hazır (salt okunur editörde), ya da hata.
enum Ddl {
    Loading,
    Ready(Entity<CodeEditor>),
    Failed(String),
}

enum State {
    Loading,
    Loaded(Entity<DataGrid>),
    Failed(String),
}

pub enum TableTabEvent {
    /// Yabancı anahtarın gösterdiği satırı aç: hedef tablo, `filter` ile.
    OpenRelated {
        schema: String,
        table: String,
        filter: String,
    },
}

impl gpui::EventEmitter<TableTabEvent> for TableTab {}

pub struct TableTab {
    connection_id: usize,
    config: ConnectionConfig,
    schema: String,
    table: String,
    filter_input: Entity<TextInput>,
    /// Uygulanmış (son çalıştırılan) filtre; kutuda yazan henüz uygulanmamış olabilir.
    applied_filter: String,
    /// Sıralama: (sütun adı, artan mı).
    sort: Option<(String, bool)>,
    state: State,
    /// Son yüklemenin süresi ve çalıştırılan SQL (araç çubuğunda gösterilir).
    last_run: Option<(Duration, String)>,
    load_task: Option<Task<()>>,
    grid_subscriptions: Vec<Subscription>,
    _subscriptions: Vec<Subscription>,
    /// Tablonun sütunları (tipleri ve birincil anahtar bilgisiyle); kaydederken gerekir.
    columns: Vec<ColumnInfo>,
    /// Birincil anahtar sütunlarının sonuçtaki sıraları. Boşsa düzenleme kapalı.
    key_columns: Vec<usize>,
    foreign_links: Vec<ForeignLink>,
    /// Kullanıcıya kısa bir bilgi: (mesaj, hata mı).
    notice: Option<(String, bool)>,
    save_task: Option<Task<()>>,
    more_task: Option<Task<()>>,
    /// Açık büyük değer düzenleyicisi: (pencere, satır, sütun, abonelik).
    value_editor: Option<(Entity<ValueEditor>, usize, usize, Subscription)>,
    /// Düzenleyici kapanınca klavye odağı grid'e dönsün (bir sonraki çizimde).
    refocus_grid: bool,
    /// Prod: kaydetmeden önce onay soruluyor / verildi.
    confirm_save: bool,
    save_confirmed: bool,
    mode: Mode,
    ddl: Option<Ddl>,
    ddl_task: Option<Task<()>>,
}

impl TableTab {
    pub fn config(&self) -> &ConnectionConfig {
        &self.config
    }

    pub fn schema(&self) -> &str {
        &self.schema
    }

    pub fn table(&self) -> &str {
        &self.table
    }

    pub fn new(
        connection_id: usize,
        config: ConnectionConfig,
        schema: String,
        table: String,
        filter: String,
        cx: &mut Context<Self>,
    ) -> Self {
        let filter_input =
            cx.new(|cx| TextInput::new("WHERE koşulu, örn. id > 10", cx).with_text(filter.clone()));
        let subscription = cx.subscribe(&filter_input, |this, _input, event, cx| match event {
            TextInputEvent::Submit => this.apply_filter(cx),
            TextInputEvent::Cancel => {}
        });
        let mut tab = Self {
            connection_id,
            config,
            schema,
            table,
            filter_input,
            applied_filter: filter,
            sort: None,
            state: State::Loading,
            last_run: None,
            load_task: None,
            grid_subscriptions: Vec::new(),
            _subscriptions: vec![subscription],
            columns: Vec::new(),
            key_columns: Vec::new(),
            foreign_links: Vec::new(),
            notice: None,
            save_task: None,
            more_task: None,
            value_editor: None,
            refocus_grid: false,
            confirm_save: false,
            save_confirmed: false,
            mode: Mode::Data,
            ddl: None,
            ddl_task: None,
        };
        tab.load(cx);
        tab
    }

    pub fn is_table(&self, connection_id: usize, schema: &str, table: &str) -> bool {
        self.connection_id == connection_id && self.schema == schema && self.table == table
    }

    fn apply_filter(&mut self, cx: &mut Context<Self>) {
        self.applied_filter = self.filter_input.read(cx).text().trim().to_string();
        self.load(cx);
    }

    /// ⌘F: WHERE kutusuna odaklan.
    pub fn focus_filter(&self, window: &mut Window, cx: &mut Context<Self>) {
        let focus = self.filter_input.focus_handle(cx);
        window.focus(&focus, cx);
    }

    /// Filtreyi dışarıdan verir (ilgili kayda gidince). Kaydedilmemiş değişiklik varsa
    /// dokunmaz: yeniden yükleme onları kaybettirirdi.
    pub fn show_filtered(&mut self, filter: String, cx: &mut Context<Self>) {
        if self.pending_count(cx) == 0 {
            self.filter_input
                .update(cx, |input, cx| input.set_text(filter, cx));
            self.mode = Mode::Data;
            self.apply_filter(cx);
        } else {
            self.notice = Some((
                "İlgili kayda gidilemedi: önce buradaki değişiklikleri kaydedin ya da vazgeçin."
                    .to_string(),
                true,
            ));
            cx.notify();
        }
    }

    /// Yabancı anahtar hücresinin gösterdiği satırı açtırır.
    fn follow_link(&mut self, row: usize, column: usize, cx: &mut Context<Self>) {
        let Some(grid) = self.grid() else {
            return;
        };
        let grid = grid.read(cx);
        let names = grid.column_names();
        let Some(link) = names
            .get(column)
            .and_then(|name| find_link(&self.foreign_links, name))
            .cloned()
        else {
            return;
        };
        // Birden çok sütunlu anahtarda hepsinin değeri gerekir.
        let mut conditions = Vec::new();
        for (source, target) in link.columns.iter().zip(&link.target_columns) {
            let value = names
                .iter()
                .position(|name| name == source)
                .and_then(|ix| Some((ix, grid.cell_value(row, ix)??)));
            let Some((ix, value)) = value else {
                self.notice = Some((
                    format!("{source} boş (NULL): bağlı olduğu bir kayıt yok."),
                    true,
                ));
                cx.notify();
                return;
            };
            conditions.push(format!(
                "{} = {}",
                crate::db::quote_name(&self.config.kind, target),
                crate::db::sql_literal(&self.config.kind, &value, grid.is_number(row, ix)),
            ));
        }
        cx.emit(TableTabEvent::OpenRelated {
            schema: link.target_schema,
            table: link.target_table,
            filter: conditions.join(" AND "),
        });
    }

    fn clear_filter(&mut self, cx: &mut Context<Self>) {
        self.filter_input
            .update(cx, |input, cx| input.set_text("", cx));
        self.apply_filter(cx);
    }

    /// Başlığa tıklanınca: aynı sütunda artan → azalan → sırasız; yeni sütunda artan.
    fn toggle_sort(&mut self, column: usize, cx: &mut Context<Self>) {
        let State::Loaded(grid) = &self.state else {
            return;
        };
        let Some(name) = grid.read(cx).column_names().get(column).cloned() else {
            return;
        };
        self.sort = match self.sort.take() {
            Some((current, true)) if current == name => Some((name, false)),
            Some((current, false)) if current == name => None,
            _ => Some((name, true)),
        };
        self.load(cx);
    }

    fn grid(&self) -> Option<&Entity<DataGrid>> {
        match &self.state {
            State::Loaded(grid) => Some(grid),
            _ => None,
        }
    }

    pub fn pending_count(&self, cx: &gpui::App) -> usize {
        self.grid()
            .map(|grid| grid.read(cx).change_count())
            .unwrap_or(0)
    }

    /// Sorguyu (filtre ve sıralamayla) arka planda çalıştırır. Kaydedilmemiş değişiklik
    /// varsa çalıştırmaz: yeniden yükleme onları kaybettirirdi.
    pub fn load(&mut self, cx: &mut Context<Self>) {
        if self.pending_count(cx) > 0 {
            self.notice = Some((
                "Önce değişiklikleri kaydedin ya da vazgeçin.".to_string(),
                true,
            ));
            cx.notify();
            return;
        }
        self.reload(cx);
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        let pool = Pool::global(cx);
        let (connection_id, config) = (self.connection_id, self.config.clone());
        let (schema, table) = (self.schema.clone(), self.table.clone());
        let filter = self.applied_filter.clone();
        let sort = self.sort.clone();

        // Yeniden yüklerken eski grid'in sütun genişliklerini sakla: aynı sütunlar gelirse
        // kullanıcının ayarladığı genişlikler kaybolmasın.
        let previous = match &self.state {
            State::Loaded(grid) => {
                let grid = grid.read(cx);
                Some((grid.column_names().to_vec(), grid.column_widths().to_vec()))
            }
            _ => None,
        };

        self.state = State::Loading;
        self.load_task = Some(cx.spawn(async move |this, cx| {
            let (result, elapsed, sql) = cx
                .background_spawn(async move {
                    let started = Instant::now();
                    // `pool.run` işlemi gerekirse iki kez çalıştırabilsin diye `Fn` closure
                    // ister; `Fn` dışarıdaki bir değişkeni değiştiremez. `RefCell` bu
                    // değişikliğe derleme yerine çalışma anında izin verir.
                    let ran = RefCell::new(String::new());
                    let result = pool.run(connection_id, &config, |driver| {
                        // Yapı (birincil anahtar, tipler) düzenleme için gerekli.
                        let details = driver.describe_table(&schema, &table)?;
                        let order = sort.as_ref().map(|(column, asc)| (column.as_str(), *asc));
                        let sql = driver.select_sql(&schema, &table, Some(&filter), order);
                        *ran.borrow_mut() = sql.clone();
                        Ok((details, driver.execute(&sql, crate::settings::row_batch())?))
                    });
                    (result, started.elapsed(), ran.into_inner())
                })
                .await;
            this.update(cx, |this, cx| {
                this.last_run = Some((elapsed, sql));
                // "Durduruluyor..." mesajı yükleme bitince kalkar.
                if this
                    .notice
                    .as_ref()
                    .is_some_and(|(text, _)| text == "Durduruluyor...")
                {
                    this.notice = None;
                }
                this.state = match result {
                    Ok((details, QueryOutcome::Rows { result, truncated })) => {
                        let TableDetails {
                            columns,
                            foreign_keys,
                            ..
                        } = details;
                        this.foreign_links = foreign_keys
                            .into_iter()
                            .map(|key| key.link)
                            .filter(|link| {
                                !link.columns.is_empty()
                                    && link.columns.len() == link.target_columns.len()
                            })
                            .collect();
                        let links = result
                            .columns
                            .iter()
                            .map(|name| {
                                find_link(&this.foreign_links, name)
                                    .map(|link| link.target_table.clone())
                            })
                            .collect();
                        // Birincil anahtar sütunlarının hepsi sonuçta olmalı (SELECT * ile olur).
                        let key_columns: Vec<usize> = columns
                            .iter()
                            .filter(|column| column.primary_key)
                            .filter_map(|column| {
                                result.columns.iter().position(|name| *name == column.name)
                            })
                            .collect();
                        let key_count = columns.iter().filter(|c| c.primary_key).count();
                        let editable = key_count > 0
                            && key_columns.len() == key_count
                            && !this.config.read_only;
                        this.columns = columns;
                        this.key_columns = key_columns;
                        let sorted_column = this.sort.as_ref().and_then(|(name, asc)| {
                            result
                                .columns
                                .iter()
                                .position(|column| column == name)
                                .map(|ix| (ix, *asc))
                        });
                        let widths = previous
                            .filter(|(names, _)| *names == result.columns)
                            .map(|(_, widths)| widths);
                        // Varsayılan şemada yalnızca tablo adı, diğerlerinde `şema.tablo`.
                        let export_name =
                            if matches!(this.schema.as_str(), "public" | "main" | "dbo") {
                                this.table.clone()
                            } else {
                                format!("{}.{}", this.schema, this.table)
                            };
                        let quote = this.config.kind.quote_char();
                        // Tarih/zaman sütunları (takvimli düzenleyici için).
                        let temporal: Vec<bool> = result
                            .columns
                            .iter()
                            .map(|name| {
                                this.columns.iter().any(|info| {
                                    info.name == *name && {
                                        let t = info.data_type.to_lowercase();
                                        t.contains("date") || t.contains("time")
                                    }
                                })
                            })
                            .collect();
                        let grid = cx.new(|cx| {
                            let grid = DataGrid::new(result, truncated, cx)
                                .sortable(sorted_column)
                                .editable(editable)
                                .with_export_target(export_name, quote)
                                .with_temporal_columns(temporal)
                                .with_links(links);
                            match widths {
                                Some(widths) => grid.with_column_widths(widths),
                                None => grid,
                            }
                        });
                        this.grid_subscriptions = vec![
                            cx.subscribe(&grid, |this, _grid, event, cx| match event {
                                DataGridEvent::SortRequested(column) => {
                                    this.toggle_sort(*column, cx)
                                }
                                DataGridEvent::ValueEditorRequested { row, column } => {
                                    this.open_value_editor(*row, *column, cx)
                                }
                                DataGridEvent::LoadMore { offset } => this.load_more(*offset, cx),
                                DataGridEvent::FollowLink { row, column } => {
                                    this.follow_link(*row, *column, cx)
                                }
                            }),
                            // Grid'de bir şey değişince (bekleyen değişiklik sayısı) araç
                            // çubuğu da yeniden çizilsin.
                            cx.observe(&grid, |_this, _grid, cx| cx.notify()),
                        ];
                        State::Loaded(grid)
                    }
                    Ok((_, _)) => State::Failed("Tablo sorgusu satır döndürmedi.".to_string()),
                    Err(error) => State::Failed(error.to_string()),
                };
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// Grid sona yaklaştı: aynı sorgunun sonraki partisini getir.
    fn load_more(&mut self, offset: usize, cx: &mut Context<Self>) {
        let (Some(grid), Some((_, sql))) = (self.grid().cloned(), self.last_run.clone()) else {
            return;
        };
        self.more_task = Some(crate::data_grid::load_more_rows(
            grid,
            self.connection_id,
            self.config.clone(),
            sql,
            0,
            offset,
            cx,
        ));
    }

    // ---- DDL ----

    fn set_mode(&mut self, mode: Mode, cx: &mut Context<Self>) {
        self.mode = mode;
        if mode == Mode::Ddl && !matches!(self.ddl, Some(Ddl::Ready(_)) | Some(Ddl::Loading)) {
            self.load_ddl(cx);
        }
        cx.notify();
    }

    /// Tablonun oluşturma SQL'ini arka planda getirir.
    fn load_ddl(&mut self, cx: &mut Context<Self>) {
        let pool = Pool::global(cx);
        let (connection_id, config) = (self.connection_id, self.config.clone());
        let (schema, table) = (self.schema.clone(), self.table.clone());
        self.ddl = Some(Ddl::Loading);
        self.ddl_task = Some(cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    pool.run(connection_id, &config, |driver| {
                        driver.table_ddl(&schema, &table)
                    })
                })
                .await;
            this.update(cx, |this, cx| {
                this.ddl = Some(match result {
                    Ok(ddl) => Ddl::Ready(cx.new(|cx| {
                        let mut editor = CodeEditor::new(cx).read_only();
                        editor.set_text(&ddl, 0, cx);
                        editor
                    })),
                    Err(error) => Ddl::Failed(error.to_string()),
                });
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn copy_ddl(&mut self, cx: &mut Context<Self>) {
        if let Some(Ddl::Ready(editor)) = &self.ddl {
            let text = editor.read(cx).text().to_string();
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
            self.notice = Some(("DDL kopyalandı".to_string(), false));
            cx.notify();
        }
    }

    fn render_mode_switch(&self, cx: &Context<Self>) -> impl IntoElement {
        let segment = |id: &'static str, label: &'static str, mode: Mode| {
            let active = self.mode == mode;
            div()
                .id(id)
                .h(px(24.))
                .px_3()
                .flex()
                .items_center()
                .rounded_md()
                .text_xs()
                .cursor_pointer()
                .when(active, |segment| {
                    segment
                        .bg(theme::bg_raised())
                        .text_color(theme::text())
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                })
                .when(!active, |segment| {
                    segment
                        .text_color(theme::text_muted())
                        .hover(|style| style.text_color(theme::text()))
                })
                .on_click(cx.listener(move |this, _, _, cx| this.set_mode(mode, cx)))
                .child(label)
        };
        div()
            .flex()
            .flex_row()
            .p(px(2.))
            .rounded_lg()
            .bg(theme::bg_sunken())
            .border_1()
            .border_color(theme::line())
            .child(segment("mode-data", "Veri", Mode::Data))
            .child(segment("mode-ddl", "DDL", Mode::Ddl))
    }

    fn render_ddl(&self) -> AnyElement {
        match &self.ddl {
            Some(Ddl::Ready(editor)) => div()
                .flex_1()
                .overflow_hidden()
                .child(editor.clone())
                .into_any_element(),
            Some(Ddl::Failed(error)) => div()
                .p_3()
                .child(error_message("copy-ddl-error", error))
                .into_any_element(),
            _ => div()
                .p_3()
                .text_color(theme::text_muted())
                .child("DDL yükleniyor...")
                .into_any_element(),
        }
    }

    // ---- Düzenleme ----

    /// Hücreyi büyük düzenleyicide açar. Tablo düzenlenemiyorsa yalnızca okumak için.
    fn open_value_editor(&mut self, row: usize, column: usize, cx: &mut Context<Self>) {
        let Some(grid) = self.grid().cloned() else {
            return;
        };
        let (value, bytes, read_only, name) = {
            let grid = grid.read(cx);
            let name = grid.column_names().get(column).cloned().unwrap_or_default();
            (
                grid.cell_value(row, column),
                grid.cell_bytes(row, column),
                !grid.can_edit(row),
                name,
            )
        };
        let data_type = self
            .columns
            .iter()
            .find(|info| info.name == name)
            .map(|info| info.data_type.clone())
            .unwrap_or_default();
        let editor = match (value, bytes) {
            (Some(value), _) => {
                cx.new(|cx| ValueEditor::new(name, data_type, value, read_only, cx))
            }
            (None, Some(bytes)) => cx.new(|cx| ValueEditor::bytes(name, data_type, bytes, cx)),
            (None, None) => return,
        };
        let subscription = cx.subscribe(&editor, move |this, _editor, event, cx| {
            if let ValueEditorEvent::Apply(value) = event {
                if let Some(grid) = this.grid().cloned() {
                    grid.update(cx, |grid, cx| {
                        grid.set_cell_value(row, column, value.clone(), cx)
                    });
                }
            }
            this.value_editor = None;
            this.refocus_grid = true;
            cx.notify();
        });
        self.value_editor = Some((editor, row, column, subscription));
        cx.notify();
    }

    fn open_selected_in_value_editor(&mut self, cx: &mut Context<Self>) {
        let Some(grid) = self.grid().cloned() else {
            return;
        };
        grid.update(cx, |grid, cx| grid.commit_edit(cx));
        if let Some((row, column)) = grid.read(cx).selected() {
            self.open_value_editor(row, column, cx);
        }
    }

    /// Bekleyen değişiklikleri tek bir transaction ile veritabanına yazar. Prod'da önce
    /// onay ister (düzenleme çubuğunda).
    fn save(&mut self, cx: &mut Context<Self>) {
        if self.config.environment.is_production()
            && crate::settings::Settings::get(cx).confirm_production
            && !std::mem::take(&mut self.save_confirmed)
        {
            self.confirm_save = true;
            cx.notify();
            return;
        }
        self.confirm_save = false;
        let Some(grid) = self.grid().cloned() else {
            return;
        };
        grid.update(cx, |grid, cx| grid.commit_edit(cx));
        let changes = match grid.read(cx).pending_changes(&self.key_columns) {
            Ok(changes) if changes.is_empty() => return,
            Ok(changes) => changes,
            Err(error) => {
                self.notice = Some((error, true));
                cx.notify();
                return;
            }
        };
        let pool = Pool::global(cx);
        let (connection_id, config) = (self.connection_id, self.config.clone());
        let (schema, table) = (self.schema.clone(), self.table.clone());
        let columns = self.columns.clone();
        self.notice = Some(("Kaydediliyor...".to_string(), false));
        self.save_task = Some(cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    pool.run(connection_id, &config, |driver| {
                        driver.apply_changes(&schema, &table, &columns, &changes)
                    })
                })
                .await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(rows) => {
                        this.notice = Some((format!("Kaydedildi: {rows} satır."), false));
                        // Değişiklikler artık veritabanında: grid'i temizle ve tazesini getir
                        // (varsayılan değerler, otomatik artan id'ler...).
                        grid.update(cx, |grid, cx| grid.discard_changes(cx));
                        this.reload(cx);
                    }
                    // Hata: hiçbir şey kaydedilmedi; değişiklikler grid'de durur, düzeltilebilir.
                    Err(error) => this.notice = Some((error.to_string(), true)),
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn discard(&mut self, cx: &mut Context<Self>) {
        if let Some(grid) = self.grid().cloned() {
            grid.update(cx, |grid, cx| grid.discard_changes(cx));
        }
        self.notice = None;
        cx.notify();
    }

    /// Grid'in altındaki düzenleme çubuğu: satır ekle/sil, NULL, Kaydet / Vazgeç.
    fn render_edit_bar(&self, cx: &Context<Self>) -> Option<impl IntoElement> {
        let grid = self.grid()?;
        let (editable, has_selection, pending) = {
            let grid = grid.read(cx);
            (
                grid.is_editable(),
                grid.has_selection(),
                grid.change_count(),
            )
        };
        let grid_for = |grid: &Entity<DataGrid>| grid.clone();

        let mut bar = div()
            .h(px(36.))
            .flex_shrink_0()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .px_3()
            .bg(theme::bg_panel())
            .border_t_1()
            .border_color(theme::line())
            .text_xs();

        if !editable {
            bar = bar.child(div().text_color(theme::text_faint()).child(
                if self.config.read_only {
                    "Salt okunur bağlantı: düzenleme kapalı."
                } else {
                    "Birincil anahtarı olmayan tablo: düzenleme kapalı."
                },
            ));
        } else {
            let add = grid_for(grid);
            let null = grid_for(grid);
            let delete = grid_for(grid);
            bar = bar
                .child(
                    toolbar_button("add-row", "+ Satır")
                        .on_click(move |_, _, cx| add.update(cx, |grid, cx| grid.add_row(cx))),
                )
                .child(
                    toolbar_button("delete-row", "Satırı sil")
                        .when(!has_selection, |button| button.opacity(0.5))
                        .on_click(move |_, _, cx| {
                            delete.update(cx, |grid, cx| grid.toggle_delete_selected(cx))
                        }),
                )
                .child(
                    toolbar_button("set-null", "NULL yap")
                        .when(!has_selection, |button| button.opacity(0.5))
                        .on_click(move |_, _, cx| {
                            null.update(cx, |grid, cx| grid.set_selected_null(cx))
                        }),
                )
                .child(
                    toolbar_button("open-value", "Düzenleyicide aç ⇧↵")
                        .when(!has_selection, |button| button.opacity(0.5))
                        .on_click(
                            cx.listener(|this, _, _, cx| this.open_selected_in_value_editor(cx)),
                        ),
                );
        }

        // Seçili hücre bir yabancı anahtarsa: gösterdiği satıra git.
        if let Some(target) = grid.read(cx).selected_link() {
            let follow = grid_for(grid);
            bar = bar.child(
                toolbar_button("follow-link", format!("→ {target} ⌘↵"))
                    .text_color(theme::accent())
                    .tooltip(crate::tooltip::text_tooltip("İlgili kayda git"))
                    .on_click(move |_, window, cx| {
                        follow.update(cx, |grid, cx| {
                            grid.follow_link(&crate::data_grid::FollowLink, window, cx)
                        })
                    }),
            );
        }

        bar = bar
            .child(div().flex_1())
            .children(self.notice.as_ref().map(|(text, error)| {
                div()
                    .truncate()
                    .text_color(if *error {
                        theme::danger()
                    } else {
                        theme::success()
                    })
                    .child(text.clone())
            }))
            // Bu satırda uzun hata kırpılır; düğme tamamını kopyalar.
            .children(
                self.notice
                    .as_ref()
                    .filter(|(_, error)| *error)
                    .map(|(text, _)| CopyButton::new("copy-notice", text.clone())),
            );

        if editable && pending == 0 && self.notice.is_none() {
            bar = bar.child(
                div()
                    .text_color(theme::text_faint())
                    .child("Düzenlemek için hücreye çift tıklayın"),
            );
        }
        // Prod onayı: kaydetmeden önce kırmızı soru.
        if self.confirm_save && pending > 0 {
            let danger = theme::environment(crate::connection::Environment::Production);
            return Some(
                bar.child(
                    div()
                        .text_color(danger)
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(format!("PROD: {pending} değişiklik kaydedilsin mi?")),
                )
                .child(
                    toolbar_button("cancel-save", "Vazgeç").on_click(cx.listener(
                        |this, _, _, cx| {
                            this.confirm_save = false;
                            cx.notify();
                        },
                    )),
                )
                .child(
                    div()
                        .id("confirm-save")
                        .h(px(26.))
                        .px_3()
                        .flex()
                        .items_center()
                        .rounded_md()
                        .bg(danger)
                        .text_color(theme::text_on_accent())
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.save_confirmed = true;
                            this.save(cx);
                        }))
                        .child("Evet, kaydet"),
                ),
            );
        }
        if pending > 0 {
            bar = bar
                .child(
                    div()
                        .text_color(theme::accent())
                        .child(format!("{pending} değişiklik")),
                )
                .child(
                    toolbar_button("discard", "Vazgeç")
                        .on_click(cx.listener(|this, _event, _window, cx| this.discard(cx))),
                )
                .child(
                    div()
                        .id("save")
                        .h(px(26.))
                        .px_3()
                        .flex()
                        .items_center()
                        .rounded_md()
                        .bg(theme::accent())
                        .text_color(theme::text_on_accent())
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .cursor_pointer()
                        .hover(|style| style.bg(theme::accent_hover()))
                        .on_click(cx.listener(|this, _event, _window, cx| this.save(cx)))
                        .child("Kaydet"),
                );
        }
        Some(bar)
    }

    fn render_toolbar(&self, cx: &Context<Self>) -> AnyElement {
        let has_filter = !self.applied_filter.is_empty();
        if self.mode == Mode::Ddl {
            return div()
                .h(px(40.))
                .flex_shrink_0()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .px_3()
                .bg(theme::bg_panel())
                .border_b_1()
                .border_color(theme::line())
                .child(self.render_mode_switch(cx))
                .child(div().flex_1())
                .children(self.notice.as_ref().map(|(text, _)| {
                    div()
                        .text_xs()
                        .text_color(theme::success())
                        .child(text.clone())
                }))
                .child(
                    toolbar_button("copy-ddl", "Kopyala")
                        .on_click(cx.listener(|this, _, _, cx| this.copy_ddl(cx))),
                )
                .child(
                    toolbar_button("reload-ddl", "Yenile")
                        .on_click(cx.listener(|this, _, _, cx| this.load_ddl(cx))),
                )
                .into_any_element();
        }
        div()
            .h(px(40.))
            .flex_shrink_0()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .px_3()
            .bg(theme::bg_panel())
            .border_b_1()
            .border_color(theme::line())
            .child(self.render_mode_switch(cx))
            .child(
                div()
                    .text_xs()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(if has_filter {
                        theme::accent()
                    } else {
                        theme::text_muted()
                    })
                    .child("WHERE"),
            )
            .child(div().flex_1().child(self.filter_input.clone()))
            .child(
                toolbar_button("apply-filter", "Uygula")
                    .on_click(cx.listener(|this, _event, _window, cx| this.apply_filter(cx))),
            )
            .when(has_filter, |bar| {
                bar.child(
                    toolbar_button("clear-filter", "Temizle")
                        .on_click(cx.listener(|this, _event, _window, cx| this.clear_filter(cx))),
                )
            })
            .child(
                div()
                    .id("reload-table")
                    .size(px(28.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_md()
                    .cursor_pointer()
                    .hover(|style| style.bg(theme::hover()))
                    .on_click(cx.listener(|this, _event, _window, cx| this.load(cx)))
                    .child(
                        svg()
                            .path(icon::REFRESH)
                            .size(px(14.))
                            .text_color(theme::text_muted()),
                    ),
            )
            .children(self.last_run.as_ref().map(|(elapsed, _)| {
                div()
                    .text_xs()
                    .text_color(theme::text_faint())
                    .child(format!("{} ms", elapsed.as_millis()))
            }))
            .into_any_element()
    }

    /// Yükleme sürerken "Durdur": sorguyu sunucuda iptal eder.
    fn stop_loading(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.state, State::Loading) {
            return;
        }
        let pool = Pool::global(cx);
        let id = self.connection_id;
        cx.background_spawn(async move {
            if let Err(error) = pool.cancel(id) {
                log::warn!("durdurulamadı: {error}");
            }
        })
        .detach();
        self.notice = Some(("Durduruluyor...".to_string(), false));
        cx.notify();
    }

    fn render_body(&self, cx: &Context<Self>) -> AnyElement {
        match &self.state {
            State::Loading => div()
                .p_3()
                .flex()
                .flex_row()
                .items_center()
                .gap_3()
                .text_color(theme::text_muted())
                .child("Veri yükleniyor...")
                .child(
                    toolbar_button("stop-loading", "Durdur")
                        .on_click(cx.listener(|this, _, _, cx| this.stop_loading(cx))),
                )
                .into_any_element(),
            State::Failed(error) => div()
                .p_3()
                .flex()
                .flex_col()
                .gap_1()
                .child(error_message("copy-table-error", error))
                .children(self.last_run.as_ref().map(|(_, sql)| {
                    div()
                        .text_xs()
                        .text_color(theme::text_faint())
                        .font_family(theme::DATA_FONT)
                        .child(sql.clone())
                }))
                .into_any_element(),
            State::Loaded(grid) => div()
                .flex_1()
                .overflow_hidden()
                .child(grid.clone())
                .into_any_element(),
        }
    }
}

/// Sütunun içinde olduğu yabancı anahtar. Birden çoksa en az sütunlu olan (en doğrudan).
fn find_link<'a>(links: &'a [ForeignLink], column: &str) -> Option<&'a ForeignLink> {
    links
        .iter()
        .filter(|link| link.columns.iter().any(|name| name == column))
        .min_by_key(|link| link.columns.len())
}

fn toolbar_button(
    id: &'static str,
    label: impl Into<gpui::SharedString>,
) -> gpui::Stateful<gpui::Div> {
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
        .child(label.into())
}

impl Render for TableTab {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.refocus_grid) {
            if let Some(grid) = self.grid() {
                let focus = grid.read(cx).focus_handle(cx);
                window.focus(&focus, cx);
            }
        }
        div()
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(self.render_toolbar(cx))
            .when(self.mode == Mode::Ddl, |tab| tab.child(self.render_ddl()))
            .when(self.mode == Mode::Data, |tab| {
                tab.child(self.render_body(cx))
                    .children(self.render_edit_bar(cx))
            })
            // Büyük düzenleyici: sekmenin üstünde, arkası karartılmış.
            .when_some(self.value_editor.as_ref(), |root, (editor, ..)| {
                root.child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(theme::overlay())
                        .occlude()
                        .child(editor.clone()),
                )
            })
    }
}
