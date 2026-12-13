//! SQL editörü sekmesi: üstte editör, altta son çalıştırmanın sonucu.

use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Context, Entity, FocusHandle, Focusable, FontWeight, KeyBinding, Subscription,
    Task, Window, actions, div, prelude::*, px, relative, svg,
};

use crate::assets::icon;
use crate::code_editor::{CodeEditor, CodeEditorEvent};
use crate::completion::Catalog;
use crate::connection::{ConnectionConfig, DbKind};
use crate::data_grid::{DataGrid, DataGridEvent};
use crate::db::pool::Pool;
use crate::db::{QueryOutcome, ROW_LIMIT};
use crate::storage::{self, HistoryEntry};
use crate::text_input::{TextInput, TextInputEvent};
use crate::theme;
use crate::value_editor::ValueEditor;

actions!(query_tab, [CancelQuery, ToggleHistory, RunAll]);

const CONTEXT: &str = "QueryTab";

pub fn bind_keys(cx: &mut App) {
    // ⌘. macOS'ta "durdur" kısayoludur (Terminal, Xcode...).
    cx.bind_keys([
        KeyBinding::new("cmd-.", CancelQuery, Some(CONTEXT)),
        KeyBinding::new("cmd-y", ToggleHistory, Some(CONTEXT)),
        KeyBinding::new("cmd-shift-enter", RunAll, Some(CONTEXT)),
    ]);
}

/// Sağdan açılan geçmiş paneli: bu bağlantıda çalıştırılan sorgular, en yeni üstte.
struct HistoryPanel {
    entries: Vec<HistoryEntry>,
    filter: Entity<TextInput>,
    _subscription: Subscription,
}

/// Bir ifadenin sonucu. "Tümünü çalıştır"da her ifade için bir tane.
struct RunResult {
    sql: String,
    outcome: Outcome,
}

#[derive(Clone)]
enum Outcome {
    /// Henüz bir şey çalıştırılmadı.
    Empty,
    Running,
    /// Kullanıcı durdurdu; sunucunun mesajıyla.
    Cancelled(String),
    Rows(Entity<DataGrid>),
    Affected(usize),
    Failed(String),
}

pub struct QueryTab {
    connection_id: usize,
    config: ConnectionConfig,
    editor: Entity<CodeEditor>,
    outcome: Outcome,
    /// Son çalıştırmanın süresi.
    elapsed: Option<Duration>,
    run_task: Option<Task<()>>,
    /// Çalışan sorgunun başladığı an (süre sayacı için) ve sayacı yenileyen görev.
    started: Option<Instant>,
    tick_task: Option<Task<()>>,
    /// İptal istendi: sorgu hatayla dönünce "iptal edildi" olarak gösterilir.
    cancel_requested: bool,
    cancel_task: Option<Task<()>>,
    /// İptal isteği gönderilemediyse sebebi.
    cancel_error: Option<String>,
    catalog_task: Option<Task<()>>,
    /// Son çalıştırmanın sonuçları (script'te ifade başına bir tane) ve görünen.
    results: Vec<RunResult>,
    selected_result: usize,
    more_task: Option<Task<()>>,
    /// Açık geçmiş paneli.
    history: Option<HistoryPanel>,
    history_task: Option<Task<()>>,
    _subscription: Subscription,
    grid_subscriptions: Vec<Subscription>,
    /// Bir hücrenin değerine bakmak için açılan pencere (sorgu sonucu salt okunur).
    value_viewer: Option<(Entity<ValueEditor>, Subscription)>,
}

impl QueryTab {
    pub fn config(&self) -> &ConnectionConfig {
        &self.config
    }

    pub fn new(connection_id: usize, config: ConnectionConfig, cx: &mut Context<Self>) -> Self {
        let editor = cx.new(CodeEditor::new);
        let subscription = cx.subscribe(&editor, |this, _editor, event, cx| match event {
            CodeEditorEvent::Run => this.run(cx),
        });
        Self {
            connection_id,
            config,
            editor,
            outcome: Outcome::Empty,
            elapsed: None,
            run_task: None,
            started: None,
            tick_task: None,
            cancel_requested: false,
            cancel_task: None,
            cancel_error: None,
            catalog_task: None,
            results: Vec::new(),
            selected_result: 0,
            more_task: None,
            history: None,
            history_task: None,
            _subscription: subscription,
            grid_subscriptions: Vec::new(),
            value_viewer: None,
        }
        .with_catalog(cx)
    }

    fn with_catalog(mut self, cx: &mut Context<Self>) -> Self {
        self.load_catalog(cx);
        self
    }

    /// Otomatik tamamlama için tablo ve sütun adlarını arka planda yükleyip editöre verir.
    /// Hata olursa sessizce geçer: tamamlama yalnızca anahtar sözcüklerle çalışır.
    fn load_catalog(&mut self, cx: &mut Context<Self>) {
        let pool = Pool::global(cx);
        let (connection_id, config) = (self.connection_id, self.config.clone());
        let (quote, folds_to_lower) = match config.kind {
            DbKind::Postgres => ('"', true),
            DbKind::MySql => ('`', false),
            DbKind::Sqlite => ('"', false),
        };
        let editor = self.editor.clone();
        self.catalog_task = Some(cx.spawn(async move |_this, cx| {
            let rows = cx
                .background_spawn(async move {
                    pool.run(connection_id, &config, |driver| driver.catalog())
                })
                .await;
            let rows = rows.unwrap_or_else(|error| {
                log::warn!("tamamlama için adlar okunamadı: {error}");
                Vec::new()
            });
            let catalog = std::sync::Arc::new(Catalog::new(rows, quote, folds_to_lower));
            editor.update(cx, |editor, _| editor.set_catalog(catalog));
        }));
    }

    #[cfg(test)]
    pub fn editor(&self) -> &Entity<CodeEditor> {
        &self.editor
    }

    /// Seçimi ya da imleçteki ifadeyi arka planda çalıştırır.
    pub fn run(&mut self, cx: &mut Context<Self>) {
        if let Some(sql) = self.editor.read(cx).sql_to_run() {
            self.start(vec![sql], cx);
        }
    }

    /// ⇧⌘↵: editördeki (ya da seçili) tüm ifadeleri sırayla çalıştırır. Bir ifade hata
    /// verirse durur; her ifadenin sonucu ayrı bir sonuç sekmesinde görünür.
    pub fn run_all(&mut self, cx: &mut Context<Self>) {
        let editor = self.editor.read(cx);
        let text = editor
            .selected_text()
            .unwrap_or_else(|| editor.text().to_string());
        let statements: Vec<String> = crate::code_editor::split_statements(&text)
            .into_iter()
            .map(|range| text[range].trim().to_string())
            .collect();
        self.start(statements, cx);
    }

    fn run_all_action(&mut self, _: &RunAll, _: &mut Window, cx: &mut Context<Self>) {
        self.run_all(cx);
    }

    fn start(&mut self, statements: Vec<String>, cx: &mut Context<Self>) {
        // Bir sorgu çalışırken ikincisi başlatılmaz: bağlantı zaten meşgul, yenisi yalnızca
        // sırada bekler. Önce durdurmak gerekir.
        if matches!(self.outcome, Outcome::Running) || statements.is_empty() {
            return;
        }
        self.cancel_requested = false;
        self.cancel_error = None;
        self.results.clear();
        self.selected_result = 0;
        self.grid_subscriptions.clear();
        let started = Instant::now();
        self.started = Some(started);
        // Uzun sorgularda geçen süre canlı görünsün.
        self.tick_task = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(200))
                    .await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        }));
        let config = self.config.clone();
        let connection_id = self.connection_id;
        let pool = Pool::global(cx);
        self.outcome = Outcome::Running;
        self.run_task = Some(cx.spawn(async move |this, cx| {
            for sql in statements {
                let (pool, config, query) = (pool.clone(), config.clone(), sql.clone());
                let (result, elapsed) = cx
                    .background_spawn(async move {
                        let started = Instant::now();
                        let result = pool.run(connection_id, &config, |driver| {
                            driver.execute(&query, ROW_LIMIT)
                        });
                        (result, started.elapsed())
                    })
                    .await;
                let keep_going = this
                    .update(cx, |this, cx| {
                        this.finish_statement(sql, result, elapsed, cx)
                    })
                    .unwrap_or(false);
                if !keep_going {
                    break;
                }
            }
            this.update(cx, |this, cx| {
                this.elapsed = Some(started.elapsed());
                this.started = None;
                this.tick_task = None;
                this.cancel_requested = false;
                // Hata varsa onu, yoksa sonuncuyu göster.
                this.selected_result = this
                    .results
                    .iter()
                    .position(|r| matches!(r.outcome, Outcome::Failed(_) | Outcome::Cancelled(_)))
                    .unwrap_or(this.results.len().saturating_sub(1));
                this.outcome = this
                    .results
                    .get(this.selected_result)
                    .map(|r| r.outcome.clone())
                    .unwrap_or(Outcome::Empty);
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// Bir ifade bitti: sonucunu kaydeder. Devam edilsin mi (hata/iptal yoksa)?
    fn finish_statement(
        &mut self,
        sql: String,
        result: Result<QueryOutcome, crate::db::DbError>,
        elapsed: Duration,
        cx: &mut Context<Self>,
    ) -> bool {
        let cancelled = self.cancel_requested;
        let outcome = match result {
            Ok(QueryOutcome::Rows { result, truncated }) => {
                let quote = self.config.kind.quote_char();
                let grid = cx.new(|cx| {
                    DataGrid::new(result, truncated, cx).with_export_target("sonuc", quote)
                });
                let grid_sql = sql.clone();
                self.grid_subscriptions
                    .push(
                        cx.subscribe(&grid, move |this, grid, event, cx| match event {
                            DataGridEvent::ValueEditorRequested { row, column } => {
                                this.view_value(&grid, *row, *column, cx);
                            }
                            DataGridEvent::LoadMore { offset } => {
                                this.more_task = Some(crate::data_grid::load_more_rows(
                                    grid,
                                    this.connection_id,
                                    this.config.clone(),
                                    grid_sql.clone(),
                                    *offset,
                                    cx,
                                ));
                            }
                            DataGridEvent::SortRequested(_) => {}
                        }),
                    );
                Outcome::Rows(grid)
            }
            Ok(QueryOutcome::Affected(count)) => {
                // CREATE / ALTER / DROP olabilir: tamamlama adlarını tazele.
                self.load_catalog(cx);
                Outcome::Affected(count)
            }
            Err(error) if cancelled => Outcome::Cancelled(error.to_string()),
            Err(error) => Outcome::Failed(error.to_string()),
        };
        let keep_going =
            !cancelled && !matches!(outcome, Outcome::Failed(_) | Outcome::Cancelled(_));
        self.record_history(&sql, &outcome, elapsed, cx);
        self.results.push(RunResult { sql, outcome });
        cx.notify();
        keep_going
    }

    fn select_result(&mut self, ix: usize, cx: &mut Context<Self>) {
        if let Some(result) = self.results.get(ix) {
            self.selected_result = ix;
            if !matches!(self.outcome, Outcome::Running) {
                self.outcome = result.outcome.clone();
            }
            cx.notify();
        }
    }

    /// Birden çok sonuç varsa üstte sekmeler: "1 · 12 satır", "2 · hata"...
    fn render_result_tabs(&self, cx: &Context<Self>) -> Option<impl IntoElement> {
        if self.results.len() < 2 {
            return None;
        }
        let running = matches!(self.outcome, Outcome::Running);
        Some(
            div()
                .id("result-tabs")
                .flex_shrink_0()
                .h(px(30.))
                .px_2()
                .flex()
                .flex_row()
                .items_center()
                .gap_1()
                .overflow_x_scroll()
                .border_b_1()
                .border_color(theme::line())
                .bg(theme::bg_panel())
                .children(self.results.iter().enumerate().map(|(ix, result)| {
                    let (label, color) = match &result.outcome {
                        Outcome::Rows(grid) => (
                            format!("{} satır", grid.read(cx).row_count()),
                            theme::text(),
                        ),
                        Outcome::Affected(count) => {
                            (format!("{count} etkilendi"), theme::text_muted())
                        }
                        Outcome::Failed(_) => ("hata".to_string(), theme::danger()),
                        Outcome::Cancelled(_) => ("durduruldu".to_string(), theme::text_muted()),
                        _ => (String::new(), theme::text_muted()),
                    };
                    let active = ix == self.selected_result && !running;
                    div()
                        .id(("result-tab", ix))
                        .h(px(22.))
                        .px_2()
                        .flex()
                        .items_center()
                        .gap_1()
                        .rounded_md()
                        .text_xs()
                        .cursor_pointer()
                        .when(active, |tab| tab.bg(theme::bg_raised()))
                        .hover(|tab| tab.bg(theme::hover()))
                        .on_click(cx.listener(move |this, _, _, cx| this.select_result(ix, cx)))
                        .tooltip(crate::tooltip::text_tooltip(result.sql.clone()))
                        .child(
                            div()
                                .text_color(theme::text_faint())
                                .child(format!("{}", ix + 1)),
                        )
                        .child(div().text_color(color).child(label))
                }))
                .when(running, |tabs| {
                    tabs.child(
                        div()
                            .px_2()
                            .text_xs()
                            .text_color(theme::text_faint())
                            .child(format!("{}. ifade çalışıyor…", self.results.len() + 1)),
                    )
                }),
        )
    }

    pub fn editor_text(&self, cx: &App) -> String {
        self.editor.read(cx).text().to_string()
    }

    /// Kapanmadan önceki metni geri koyar (oturum geri yüklenirken).
    pub fn restore_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.editor
            .update(cx, |editor, cx| editor.set_text(text, text.len(), cx));
    }

    /// Biten bir çalıştırmayı geçmiş dosyasına ekler (arka planda).
    fn record_history(
        &mut self,
        sql: &str,
        outcome: &Outcome,
        elapsed: Duration,
        cx: &mut Context<Self>,
    ) {
        let (ok, summary) = match outcome {
            Outcome::Rows(grid) => {
                let rows = grid.read(cx).row_count();
                (true, format!("{rows} satır"))
            }
            Outcome::Affected(count) => (true, format!("{count} satır etkilendi")),
            Outcome::Cancelled(_) => (false, "durduruldu".to_string()),
            Outcome::Failed(error) => (false, error.lines().next().unwrap_or("").to_string()),
            _ => return,
        };
        let entry = HistoryEntry {
            connection: self.config.uid.clone(),
            sql: sql.trim().to_string(),
            at: chrono::Utc::now().timestamp(),
            ms: elapsed.as_millis() as u64,
            ok,
            summary,
        };
        if let Some(panel) = &mut self.history {
            panel.entries.insert(0, entry.clone());
        }
        cx.background_spawn(async move {
            if let Err(error) = storage::append_history(&entry) {
                log::warn!("geçmiş yazılamadı: {error}");
            }
        })
        .detach();
    }

    /// Geçmiş panelini açar/kapatır. Açarken kayıtlar arka planda okunur.
    fn toggle_history(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.history.take().is_some() {
            let focus = self.editor.focus_handle(cx);
            window.focus(&focus, cx);
            cx.notify();
            return;
        }
        let filter = cx.new(|cx| TextInput::new("Geçmişte ara", cx));
        let subscription = cx.subscribe_in(&filter, window, |this, _input, event, window, cx| {
            match event {
                // Enter: süzülmüş listedeki ilk sorguyu al.
                TextInputEvent::Submit => {
                    if let Some(sql) = this.filtered_history(cx).first().map(|e| e.sql.clone()) {
                        this.use_history(sql, window, cx);
                    }
                }
                TextInputEvent::Cancel => this.toggle_history(window, cx),
            }
        });
        let focus = filter.focus_handle(cx);
        window.focus(&focus, cx);
        self.history = Some(HistoryPanel {
            entries: Vec::new(),
            filter,
            _subscription: subscription,
        });
        let uid = self.config.uid.clone();
        self.history_task = Some(cx.spawn(async move |this, cx| {
            let entries = cx
                .background_spawn(async move { storage::load_history(&uid).unwrap_or_default() })
                .await;
            this.update(cx, |this, cx| {
                if let Some(panel) = &mut this.history {
                    panel.entries = entries;
                    cx.notify();
                }
            })
            .ok();
        }));
        cx.notify();
    }

    fn toggle_history_action(
        &mut self,
        _: &ToggleHistory,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.toggle_history(window, cx);
    }

    fn filtered_history(&self, cx: &App) -> Vec<&HistoryEntry> {
        let Some(panel) = &self.history else {
            return Vec::new();
        };
        let needle = panel.filter.read(cx).text().to_lowercase();
        panel
            .entries
            .iter()
            .filter(|entry| needle.is_empty() || entry.sql.to_lowercase().contains(&needle))
            .take(300)
            .collect()
    }

    /// Geçmişteki sorguyu editöre koyar (geri alınabilir) ve paneli kapatır.
    fn use_history(&mut self, sql: String, window: &mut Window, cx: &mut Context<Self>) {
        self.editor
            .update(cx, |editor, cx| editor.replace_all(&sql, cx));
        self.history = None;
        let focus = self.editor.focus_handle(cx);
        window.focus(&focus, cx);
        cx.notify();
    }

    fn render_history(&self, cx: &Context<Self>) -> Option<impl IntoElement> {
        let panel = self.history.as_ref()?;
        let entries = self.filtered_history(cx);
        let total = panel.entries.len();
        let rows =
            entries.into_iter().enumerate().map(|(ix, entry)| {
                let when = chrono::DateTime::from_timestamp(entry.at, 0)
                    .map(|time| {
                        time.with_timezone(&chrono::Local)
                            .format("%d.%m %H:%M")
                            .to_string()
                    })
                    .unwrap_or_default();
                let sql = entry.sql.clone();
                let preview: String = entry.sql.lines().take(3).collect::<Vec<_>>().join("\n");
                div()
                    .id(("history", ix))
                    .px_3()
                    .py_2()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .border_b_1()
                    .border_color(theme::line())
                    .cursor_pointer()
                    .hover(|row| row.bg(theme::hover()))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.use_history(sql.clone(), window, cx)
                    }))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap_2()
                            .text_xs()
                            .text_color(theme::text_faint())
                            .child(when)
                            .child(format!("{} ms", entry.ms))
                            .child(
                                div()
                                    .truncate()
                                    .text_color(if entry.ok {
                                        theme::success()
                                    } else {
                                        theme::danger()
                                    })
                                    .child(entry.summary.clone()),
                            ),
                    )
                    .child(
                        div()
                            .font_family(theme::DATA_FONT)
                            .text_xs()
                            .text_color(theme::text())
                            .max_h(px(54.))
                            .overflow_hidden()
                            .child(preview),
                    )
            });
        Some(
            div()
                .absolute()
                .top(px(40.))
                .right_0()
                .bottom_0()
                .w(px(420.))
                .flex()
                .flex_col()
                .bg(theme::bg_panel())
                .border_l_1()
                .border_color(theme::line_strong())
                .shadow_lg()
                .occlude()
                .child(
                    div()
                        .p_2()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .border_b_1()
                        .border_color(theme::line())
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .justify_between()
                                .text_xs()
                                .text_color(theme::text_muted())
                                .child(format!("Sorgu geçmişi ({total})"))
                                .child(div().text_color(theme::text_faint()).child("⌘Y kapat")),
                        )
                        .child(panel.filter.clone()),
                )
                .child(
                    div()
                        .id("history-list")
                        .flex_1()
                        .overflow_y_scroll()
                        .children(rows)
                        .when(total == 0, |list| {
                            list.child(
                                div()
                                    .p_3()
                                    .text_xs()
                                    .text_color(theme::text_faint())
                                    .child("Bu bağlantıda henüz sorgu çalıştırılmadı."),
                            )
                        }),
                ),
        )
    }

    /// Çalışan sorguyu durdurur. İstek arka planda gider (MySQL'de ikinci bir bağlantı
    /// açılır); sorgu, kendi görevinde "iptal edildi" hatasıyla biter.
    fn cancel(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.outcome, Outcome::Running) || self.cancel_requested {
            return;
        }
        self.cancel_requested = true;
        self.cancel_error = None;
        let pool = Pool::global(cx);
        let connection_id = self.connection_id;
        self.cancel_task = Some(cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move { pool.cancel(connection_id) })
                .await;
            if let Err(error) = result {
                this.update(cx, |this, cx| {
                    this.cancel_requested = false;
                    this.cancel_error = Some(format!("Durdurulamadı: {error}"));
                    cx.notify();
                })
                .ok();
            }
        }));
        cx.notify();
    }

    fn cancel_action(&mut self, _: &CancelQuery, _: &mut Window, cx: &mut Context<Self>) {
        self.cancel(cx);
    }

    /// Uzun ya da çok satırlı bir değeri büyük pencerede gösterir (salt okunur).
    fn view_value(
        &mut self,
        grid: &Entity<DataGrid>,
        row: usize,
        column: usize,
        cx: &mut Context<Self>,
    ) {
        let grid = grid.read(cx);
        let Some(value) = grid.cell_value(row, column) else {
            return;
        };
        let name = grid.column_names().get(column).cloned().unwrap_or_default();
        let viewer = cx.new(|cx| ValueEditor::new(name, String::new(), value, true, cx));
        let subscription = cx.subscribe(&viewer, |this, _viewer, _event, cx| {
            this.value_viewer = None;
            cx.notify();
        });
        self.value_viewer = Some((viewer, subscription));
        cx.notify();
    }

    fn render_toolbar(&self, cx: &Context<Self>) -> impl IntoElement {
        let running = matches!(self.outcome, Outcome::Running);
        let timing = match (&self.outcome, self.elapsed, self.started) {
            (Outcome::Running, _, Some(started)) if self.cancel_requested => Some(format!(
                "Durduruluyor... {:.1} s",
                started.elapsed().as_secs_f32()
            )),
            (Outcome::Running, _, Some(started)) => Some(format!(
                "Çalışıyor... {:.1} s",
                started.elapsed().as_secs_f32()
            )),
            (_, Some(elapsed), _) => Some(format!("{} ms", elapsed.as_millis())),
            _ => None,
        };
        let cancelling = self.cancel_requested;

        div()
            .h(px(40.))
            .flex_shrink_0()
            .flex()
            .flex_row()
            .items_center()
            .gap_3()
            .px_3()
            .bg(theme::bg_panel())
            .border_b_1()
            .border_color(theme::line())
            .child(
                div()
                    .id("run-query")
                    .h(px(26.))
                    .px_3()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1p5()
                    .rounded_md()
                    .bg(theme::accent())
                    .text_color(theme::text_on_accent())
                    .font_weight(FontWeight::SEMIBOLD)
                    .cursor_pointer()
                    .hover(|style| style.bg(theme::accent_hover()))
                    .when(running, |button| button.opacity(0.6))
                    .on_click(cx.listener(|this, _event, _window, cx| this.run(cx)))
                    .child(
                        svg()
                            .path(icon::PLAY)
                            .size(px(11.))
                            .text_color(theme::text_on_accent()),
                    )
                    .child("Çalıştır"),
            )
            .child(div().text_xs().text_color(theme::text_faint()).child("⌘↵"))
            .child(
                div()
                    .id("run-all")
                    .h(px(26.))
                    .px_2()
                    .flex()
                    .items_center()
                    .rounded_md()
                    .text_xs()
                    .text_color(theme::text_muted())
                    .cursor_pointer()
                    .hover(|style| style.bg(theme::hover()))
                    .when(running, |button| button.opacity(0.5))
                    .on_click(cx.listener(|this, _, _, cx| this.run_all(cx)))
                    .child("Tümünü çalıştır ⇧⌘↵"),
            )
            .child(
                div()
                    .id("toggle-history")
                    .h(px(26.))
                    .px_2()
                    .flex()
                    .items_center()
                    .rounded_md()
                    .text_xs()
                    .text_color(if self.history.is_some() {
                        theme::accent()
                    } else {
                        theme::text_muted()
                    })
                    .cursor_pointer()
                    .hover(|style| style.bg(theme::hover()))
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_history(window, cx)))
                    .child("Geçmiş ⌘Y"),
            )
            .when(running, |toolbar| {
                toolbar
                    .child(
                        div()
                            .id("cancel-query")
                            .h(px(26.))
                            .px_3()
                            .flex()
                            .items_center()
                            .rounded_md()
                            .border_1()
                            .border_color(theme::danger())
                            .text_color(theme::danger())
                            .font_weight(FontWeight::SEMIBOLD)
                            .cursor_pointer()
                            .hover(|style| style.bg(theme::deleted_row()))
                            .when(cancelling, |button| button.opacity(0.5))
                            .on_click(cx.listener(|this, _event, _window, cx| this.cancel(cx)))
                            .child("Durdur"),
                    )
                    .child(div().text_xs().text_color(theme::text_faint()).child("⌘."))
            })
            .children(
                self.cancel_error
                    .clone()
                    .map(|error| div().text_xs().text_color(theme::danger()).child(error)),
            )
            .child(div().flex_1())
            .children(timing.map(|timing| {
                div()
                    .text_xs()
                    .text_color(theme::text_faint())
                    .child(timing)
            }))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1p5()
                    .text_xs()
                    .text_color(theme::text_muted())
                    .child(
                        svg()
                            .path(icon::DATABASE)
                            .size(px(13.))
                            .text_color(theme::icon_database()),
                    )
                    .child(self.config.name.clone()),
            )
    }

    fn render_outcome(&self) -> AnyElement {
        let message =
            |text: String, color| div().p_3().text_color(color).child(text).into_any_element();
        match &self.outcome {
            Outcome::Empty => message(
                "Sonuçlar burada görünecek. Seçili metin varsa yalnızca o çalışır.".to_string(),
                theme::text_faint(),
            ),
            Outcome::Running => message("Sorgu çalışıyor...".to_string(), theme::text_muted()),
            Outcome::Affected(count) => {
                message(format!("{count} satır etkilendi."), theme::text_muted())
            }
            Outcome::Failed(error) => message(error.clone(), theme::danger()),
            Outcome::Cancelled(reason) => {
                message(format!("Sorgu durduruldu. ({reason})"), theme::text_muted())
            }
            Outcome::Rows(grid) => div()
                .flex_1()
                .overflow_hidden()
                .child(grid.clone())
                .into_any_element(),
        }
    }
}

impl Focusable for QueryTab {
    fn focus_handle(&self, cx: &gpui::App) -> FocusHandle {
        self.editor.focus_handle(cx)
    }
}

impl Render for QueryTab {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .key_context(CONTEXT)
            .on_action(cx.listener(Self::cancel_action))
            .on_action(cx.listener(Self::toggle_history_action))
            .on_action(cx.listener(Self::run_all_action))
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(self.render_toolbar(cx))
            // Editör üstte, sonuçlar altta. Editör yüksekliğin %40'ı.
            .child(
                div()
                    .h(relative(0.4))
                    .flex_shrink_0()
                    .overflow_hidden()
                    .border_b_1()
                    .border_color(theme::line_strong())
                    .child(self.editor.clone()),
            )
            .child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .children(self.render_result_tabs(cx))
                    .child(self.render_outcome()),
            )
            .children(self.render_history(cx))
            .when_some(self.value_viewer.as_ref(), |root, (viewer, _)| {
                root.child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(theme::overlay())
                        .occlude()
                        .child(viewer.clone()),
                )
            })
    }
}
