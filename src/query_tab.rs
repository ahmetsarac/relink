//! SQL editörü sekmesi: üstte editör, altta son çalıştırmanın sonucu.

use std::time::{Duration, Instant};

use gpui::{
    AnyElement, Context, Entity, FocusHandle, Focusable, FontWeight, Subscription, Task, Window,
    div, prelude::*, px, relative, svg,
};

use crate::assets::icon;
use crate::code_editor::{CodeEditor, CodeEditorEvent};
use crate::connection::ConnectionConfig;
use crate::data_grid::{DataGrid, DataGridEvent};
use crate::db::pool::Pool;
use crate::db::{QueryOutcome, ROW_LIMIT};
use crate::theme;
use crate::value_editor::ValueEditor;

enum Outcome {
    /// Henüz bir şey çalıştırılmadı.
    Empty,
    Running,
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
    _subscription: Subscription,
    grid_subscription: Option<Subscription>,
    /// Bir hücrenin değerine bakmak için açılan pencere (sorgu sonucu salt okunur).
    value_viewer: Option<(Entity<ValueEditor>, Subscription)>,
}

impl QueryTab {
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
            _subscription: subscription,
            grid_subscription: None,
            value_viewer: None,
        }
    }

    #[cfg(test)]
    pub fn editor(&self) -> &Entity<CodeEditor> {
        &self.editor
    }

    /// Seçimi ya da imleçteki ifadeyi arka planda çalıştırır.
    fn run(&mut self, cx: &mut Context<Self>) {
        let Some(sql) = self.editor.read(cx).sql_to_run() else {
            return;
        };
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
                this.outcome = match result {
                    Ok(QueryOutcome::Rows { result, truncated }) => {
                        let grid = cx.new(|cx| DataGrid::new(result, truncated, cx));
                        this.grid_subscription =
                            Some(cx.subscribe(&grid, |this, grid, event, cx| {
                                if let DataGridEvent::ValueEditorRequested { row, column } = event {
                                    this.view_value(&grid, *row, *column, cx);
                                }
                            }));
                        Outcome::Rows(grid)
                    }
                    Ok(QueryOutcome::Affected(count)) => Outcome::Affected(count),
                    Err(error) => Outcome::Failed(error.to_string()),
                };
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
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
        let timing = match (&self.outcome, self.elapsed) {
            (Outcome::Running, _) => Some("Çalışıyor...".to_string()),
            (_, Some(elapsed)) => Some(format!("{} ms", elapsed.as_millis())),
            _ => None,
        };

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
