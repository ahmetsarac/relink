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
use crate::theme;
use crate::value_editor::ValueEditor;

actions!(query_tab, [CancelQuery]);

const CONTEXT: &str = "QueryTab";

pub fn bind_keys(cx: &mut App) {
    // ⌘. macOS'ta "durdur" kısayoludur (Terminal, Xcode...).
    cx.bind_keys([KeyBinding::new("cmd-.", CancelQuery, Some(CONTEXT))]);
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
                            Some(cx.subscribe(&grid, |this, grid, event, cx| {
                                if let DataGridEvent::ValueEditorRequested { row, column } = event {
                                    this.view_value(&grid, *row, *column, cx);
                                }
                            }));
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
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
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
