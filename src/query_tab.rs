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

actions!(query_tab, [CancelQuery, ToggleHistory]);

const CONTEXT: &str = "QueryTab";

pub fn bind_keys(cx: &mut App) {
    // ⌘. macOS'ta "durdur" kısayoludur (Terminal, Xcode...).
    cx.bind_keys([
        KeyBinding::new("cmd-.", CancelQuery, Some(CONTEXT)),
        KeyBinding::new("cmd-y", ToggleHistory, Some(CONTEXT)),
    ]);
}

/// Sağdan açılan geçmiş paneli: bu bağlantıda çalıştırılan sorgular, en yeni üstte.
struct HistoryPanel {
    entries: Vec<HistoryEntry>,
    filter: Entity<TextInput>,
    _subscription: Subscription,
}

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
    /// Son çalıştırılan sorgu ("devamını yükle" için) ve o yükleme.
    last_sql: Option<String>,
    more_task: Option<Task<()>>,
    /// Açık geçmiş paneli.
    history: Option<HistoryPanel>,
    history_task: Option<Task<()>>,
    _subscription: Subscription,
    grid_subscription: Option<Subscription>,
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
            last_sql: None,
            more_task: None,
            history: None,
            history_task: None,
            _subscription: subscription,
            grid_subscription: None,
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
        // Bir sorgu çalışırken ikincisi başlatılmaz: bağlantı zaten meşgul, yenisi yalnızca
        // sırada bekler. Önce durdurmak gerekir.
        if matches!(self.outcome, Outcome::Running) {
            return;
        }
        let Some(sql) = self.editor.read(cx).sql_to_run() else {
            return;
        };
        let sql_for_history = sql.clone();
        self.cancel_requested = false;
        self.cancel_error = None;
        self.started = Some(Instant::now());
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
            let (result, elapsed) = cx
                .background_spawn(async move {
                    let started = Instant::now();
                    let result = pool.run(connection_id, &config, |driver| {
                        driver.execute(&sql, ROW_LIMIT)
                    });
                    (result, started.elapsed())
                })
                .await;
            this.update(cx, |this, cx| {
                this.elapsed = Some(elapsed);
                this.started = None;
                this.tick_task = None;
                let cancelled = std::mem::take(&mut this.cancel_requested);
                this.outcome = match result {
                    Ok(QueryOutcome::Rows { result, truncated }) => {
                        let quote = this.config.kind.quote_char();
                        let grid = cx.new(|cx| {
                            DataGrid::new(result, truncated, cx).with_export_target("sonuc", quote)
                        });
                        this.grid_subscription =
                            Some(cx.subscribe(&grid, |this, grid, event, cx| match event {
                                DataGridEvent::ValueEditorRequested { row, column } => {
                                    this.view_value(&grid, *row, *column, cx);
                                }
                                DataGridEvent::LoadMore { offset } => {
                                    if let Some(sql) = this.last_sql.clone() {
                                        this.more_task = Some(crate::data_grid::load_more_rows(
                                            grid,
                                            this.connection_id,
                                            this.config.clone(),
                                            sql,
                                            *offset,
                                            cx,
                                        ));
                                    }
                                }
                                DataGridEvent::SortRequested(_) => {}
                            }));
                        this.last_sql = Some(sql_for_history.clone());
                        Outcome::Rows(grid)
                    }
                    Ok(QueryOutcome::Affected(count)) => {
                        // CREATE / ALTER / DROP olabilir: tamamlama adlarını tazele.
                        this.load_catalog(cx);
                        Outcome::Affected(count)
                    }
                    Err(error) if cancelled => Outcome::Cancelled(error.to_string()),
                    Err(error) => Outcome::Failed(error.to_string()),
                };
                this.record_history(sql_for_history, elapsed, cx);
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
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
    fn record_history(&mut self, sql: String, elapsed: Duration, cx: &mut Context<Self>) {
        let (ok, summary) = match &self.outcome {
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
