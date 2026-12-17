//! SQL editörü sekmesi: üstte editör, altta son çalıştırmanın sonucu.

use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, KeyBinding,
    Subscription, Task, Window, actions, div, prelude::*, px, relative, svg,
};

use crate::assets::icon;
use crate::code_editor::{CodeEditor, CodeEditorEvent};
use crate::completion::Catalog;
use crate::connection::{ConnectionConfig, DbKind};
use crate::copy_button::error_message;
use crate::data_grid::{DataGrid, DataGridEvent};
use crate::db::QueryOutcome;
use crate::db::pool::Pool;
use crate::sql_file::SqlFile;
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
    /// İfadenin kaçıncı sonucu (çoğunlukla tek sonuç: 0).
    set: usize,
    outcome: Outcome,
}

/// Bir ifadenin türü: işlem komutları sürücünün kendi yollarıyla çalışır.
#[derive(Clone, Copy, PartialEq)]
enum Step {
    Begin,
    Commit,
    Rollback,
    Sql,
}

fn classify(sql: &str) -> Step {
    let words: Vec<String> = sql
        .trim()
        .trim_end_matches(';')
        .split_whitespace()
        .map(|word| word.to_uppercase())
        .collect();
    match words
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["BEGIN"] | ["BEGIN", "TRANSACTION" | "TRAN" | "WORK"] | ["START", "TRANSACTION"] => {
            Step::Begin
        }
        ["COMMIT"] | ["COMMIT", "TRANSACTION" | "TRAN" | "WORK"] | ["END"] => Step::Commit,
        ["ROLLBACK"] | ["ROLLBACK", "TRANSACTION" | "TRAN" | "WORK"] => Step::Rollback,
        _ => Step::Sql,
    }
}

/// Editör / sonuç ayırıcısı sürükleniyor (gpui sürükleme etiketi).
#[derive(Clone)]
pub struct EditorSplitDrag;

/// Her SQL sekmesinin kendi oturumu olur: bir sekmedeki uzun sorgu diğerlerini, tabloları
/// ve ağacı bekletmez. Bu sayaç oturumların havuzdaki anahtarlarını verir.
static NEXT_OWN_KEY: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(1_000_000);

#[derive(Clone)]
enum Outcome {
    /// Henüz bir şey çalıştırılmadı.
    Empty,
    Running,
    /// Kullanıcı durdurdu; sunucunun mesajıyla.
    Cancelled(String),
    Rows(Entity<DataGrid>),
    Affected(usize),
    /// "İşlem başladı" gibi bilgi.
    Message(String),
    Failed(String),
}

pub enum QueryTabEvent {
    /// Çalışan ifadeler veritabanının yapısını değiştirdi (CREATE, ALTER, DROP...) ve
    /// değişiklik kalıcı: ağaç ve tamamlama listeleri yenilenmeli.
    SchemaChanged,
}

impl EventEmitter<QueryTabEvent> for QueryTab {}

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
    /// Birden çok sonuç alt alta mı (yoksa sekmelerde mi) gösterilir.
    stacked: bool,
    more_task: Option<Task<()>>,
    /// Açık geçmiş paneli.
    history: Option<HistoryPanel>,
    history_task: Option<Task<()>>,
    _subscription: Subscription,
    grid_subscriptions: Vec<Subscription>,
    /// Bir hücrenin değerine bakmak için açılan pencere (sorgu sonucu salt okunur).
    value_viewer: Option<(Entity<ValueEditor>, Subscription)>,
    // ---- İşlem (transaction) ----
    /// Açıksa her ifade kendiliğinden onaylanır. Kapalıysa değişiklikler "Commit" ile
    /// onaylanana kadar bekler.
    auto_commit: bool,
    /// Bu sekmenin kendi bağlantısının havuz anahtarı.
    own_key: usize,
    /// Açık bir işlem var mı ve içinde kaç ifade çalıştı.
    tx_open: bool,
    tx_count: usize,
    /// Yapıyı değiştiren bir ifade çalıştı ama henüz haber verilmedi. Açık işlemde Commit'i
    /// bekler: o zamana kadar değişikliği diğer oturumlar görmez.
    schema_dirty: bool,
    /// Sekmenin bağlı olduğu `.sql` dosyası.
    file: Option<SqlFile>,
    pool: Pool,
    /// Editörün yükseklikteki payı (0..1) ve sürükleniyor mu; gövdenin yeri (oran için).
    /// Prod'da veriyi değiştiren ifadeler onay bekliyor; onaylandıysa bir sonraki başlatma
    /// sormadan geçer.
    pending_confirm: Option<Vec<String>>,
    confirmed: bool,
    editor_share: f32,
    resizing: bool,
    body_bounds: std::rc::Rc<std::cell::Cell<gpui::Bounds<gpui::Pixels>>>,
}

impl Drop for QueryTab {
    /// Kendi bağlantısını kapat: açık işlem varsa sunucu onu geri alır.
    fn drop(&mut self) {
        self.pool.forget(self.own_key);
    }
}

impl QueryTab {
    pub fn config(&self) -> &ConnectionConfig {
        &self.config
    }

    pub fn new(connection_id: usize, config: ConnectionConfig, cx: &mut Context<Self>) -> Self {
        let tsql = config.kind == DbKind::MsSql;
        let editor = cx.new(|cx| CodeEditor::new(cx).tsql(tsql));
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
            stacked: true,
            more_task: None,
            history: None,
            history_task: None,
            _subscription: subscription,
            grid_subscriptions: Vec::new(),
            value_viewer: None,
            auto_commit: crate::settings::Settings::get(cx).auto_commit,
            own_key: NEXT_OWN_KEY.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            tx_open: false,
            tx_count: 0,
            schema_dirty: false,
            file: None,
            pool: Pool::global(cx),
            pending_confirm: None,
            confirmed: false,
            editor_share: 0.4,
            resizing: false,
            body_bounds: Default::default(),
        }
        .with_catalog(cx)
    }

    fn with_catalog(mut self, cx: &mut Context<Self>) -> Self {
        self.load_catalog(cx);
        self
    }

    /// Otomatik tamamlama için tablo ve sütun adlarını arka planda yükleyip editöre verir.
    /// Hata olursa sessizce geçer: tamamlama yalnızca anahtar sözcüklerle çalışır.
    pub fn load_catalog(&mut self, cx: &mut Context<Self>) {
        let pool = Pool::global(cx);
        let (connection_id, config) = (self.connection_id, self.config.clone());
        let (quote, folds_to_lower) = match config.kind {
            DbKind::Postgres => ('"', true),
            DbKind::MySql => ('`', false),
            DbKind::Sqlite | DbKind::MsSql => ('"', false),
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

    /// Seçimi ya da imleçteki ifadeyi arka planda çalıştırır. Seçimde birden çok ifade
    /// varsa her biri ayrı çalışır ve ayrı bir sonuç olur.
    pub fn run(&mut self, cx: &mut Context<Self>) {
        let editor = self.editor.read(cx);
        let Some(sql) = editor.sql_to_run() else {
            return;
        };
        let statements: Vec<String> = crate::code_editor::split_statements(&sql, editor.is_tsql())
            .into_iter()
            .map(|range| sql[range].trim().to_string())
            .collect();
        self.start(statements, cx);
    }

    /// ⇧⌘↵: editördeki (ya da seçili) tüm ifadeleri sırayla çalıştırır. Bir ifade hata
    /// verirse durur; her ifadenin sonucu ayrı bir sonuç sekmesinde görünür.
    pub fn run_all(&mut self, cx: &mut Context<Self>) {
        let editor = self.editor.read(cx);
        let text = editor
            .selected_text()
            .unwrap_or_else(|| editor.text().to_string());
        let statements: Vec<String> = crate::code_editor::split_statements(&text, editor.is_tsql())
            .into_iter()
            .map(|range| text[range].trim().to_string())
            .collect();
        self.start(statements, cx);
    }

    fn run_all_action(&mut self, _: &RunAll, _: &mut Window, cx: &mut Context<Self>) {
        self.run_all(cx);
    }

    /// Sorguların gideceği havuz anahtarı: her SQL sekmesinin kendi oturumu var.
    fn pool_key(&self) -> usize {
        self.own_key
    }

    /// Ayırıcı bırakıldı (kök görünüm haber verir; bırakma bu sekmenin dışında olabilir).
    pub fn end_resize(&mut self, cx: &mut Context<Self>) {
        if self.resizing {
            self.resizing = false;
            cx.notify();
        }
    }

    pub fn has_open_transaction(&self) -> bool {
        self.tx_open
    }

    fn set_auto_commit(&mut self, on: bool, cx: &mut Context<Self>) {
        // Açık işlem varken değiştirilmez: önce Commit ya da Rollback.
        if self.tx_open || matches!(self.outcome, Outcome::Running) {
            return;
        }
        self.auto_commit = on;
        cx.notify();
    }

    /// Commit / Rollback düğmeleri.
    fn finish_transaction(&mut self, commit: bool, cx: &mut Context<Self>) {
        if !self.tx_open || matches!(self.outcome, Outcome::Running) {
            return;
        }
        self.start(
            vec![if commit { "COMMIT" } else { "ROLLBACK" }.to_string()],
            cx,
        );
    }

    fn start(&mut self, statements: Vec<String>, cx: &mut Context<Self>) {
        let writes: Vec<&String> = statements
            .iter()
            .filter(|sql| crate::db::is_modifying(&self.config.kind, sql))
            .collect();
        // Salt okunur bağlantı: veriyi değiştiren ifade hiç çalıştırılmaz.
        if self.config.read_only && !writes.is_empty() && !matches!(self.outcome, Outcome::Running)
        {
            let sql = writes[0].clone();
            let outcome = Outcome::Failed(format!(
                "Bu bağlantı salt okunur: veriyi değiştiren ifade çalıştırılmadı.\n{}",
                sql.lines().next().unwrap_or_default()
            ));
            self.results = vec![RunResult {
                sql,
                set: 0,
                outcome: outcome.clone(),
            }];
            self.selected_result = 0;
            self.outcome = outcome;
            cx.notify();
            return;
        }
        // Prod: önce onay (sekmede kırmızı çubuk).
        if self.config.environment.is_production()
            && crate::settings::Settings::get(cx).confirm_production
            && !writes.is_empty()
            && !std::mem::take(&mut self.confirmed)
            && !matches!(self.outcome, Outcome::Running)
        {
            self.pending_confirm = Some(statements);
            cx.notify();
            return;
        }
        // BEGIN yazıldıysa elle işlem moduna geç.
        if self.auto_commit && statements.iter().any(|sql| classify(sql) == Step::Begin) {
            self.auto_commit = false;
        }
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
        let pool = Pool::global(cx);
        self.outcome = Outcome::Running;
        self.run_task = Some(cx.spawn(async move |this, cx| {
            for sql in statements {
                let step = classify(&sql);
                // Her ifadeden önce güncel durum: hangi bağlantı, işlem açılmalı mı?
                let Ok((key, manual, tx_open)) = this.update(cx, |this, _| {
                    (this.pool_key(), !this.auto_commit, this.tx_open)
                }) else {
                    break;
                };
                let (pool, config, query) = (pool.clone(), config.clone(), sql.clone());
                let (result, elapsed) = cx
                    .background_spawn(async move {
                        let started = Instant::now();
                        let message = |text: &str| Ok(QueryOutcome::Message(text.to_string()));
                        let operation = |driver: &mut dyn crate::db::DbDriver| match step {
                            Step::Begin if tx_open => message("İşlem zaten açık"),
                            Step::Begin => driver.begin().and_then(|_| message("İşlem başladı")),
                            Step::Commit if !tx_open => message("Açık işlem yok"),
                            Step::Commit => driver
                                .commit()
                                .and_then(|_| message("İşlem onaylandı (commit)")),
                            Step::Rollback if !tx_open => message("Açık işlem yok"),
                            Step::Rollback => driver
                                .rollback()
                                .and_then(|_| message("İşlem geri alındı (rollback)")),
                            Step::Sql => {
                                if manual && !tx_open {
                                    driver.begin()?;
                                }
                                driver.execute(&query, crate::settings::row_batch())
                            }
                        };
                        let result = if manual {
                            pool.run_once(key, &config, operation)
                        } else {
                            pool.run(key, &config, operation)
                        };
                        (result, started.elapsed())
                    })
                    .await;
                this.update(cx, |this, _cx| {
                    // MySQL'de CREATE / ALTER / DROP açık işlemi kendiliğinden onaylar:
                    // Commit beklenmez, Rollback da geri almaz.
                    let ddl_commits = this.config.kind == DbKind::MySql;
                    // T-SQL batch'i yarıda hata verse de önceki ifadeleri kalıcı olabilir.
                    let applied = result.is_ok() || this.config.kind == DbKind::MsSql;
                    match step {
                        Step::Sql
                            if applied && crate::db::may_change_schema(&this.config.kind, &sql) =>
                        {
                            this.schema_dirty = true;
                        }
                        Step::Rollback if !ddl_commits => this.schema_dirty = false,
                        _ => {}
                    }
                    match step {
                        Step::Commit | Step::Rollback => {
                            this.tx_open = false;
                            this.tx_count = 0;
                        }
                        Step::Begin => this.tx_open = true,
                        Step::Sql if manual => {
                            this.tx_open = true;
                            if result.is_ok() {
                                this.tx_count += 1;
                            }
                        }
                        Step::Sql => {}
                    }
                    // Bağlantı koptuysa işlem de gitti.
                    if let Err(error) = &result {
                        if error.0.starts_with("Bağlantı koptu") {
                            this.tx_open = false;
                            this.tx_count = 0;
                            this.schema_dirty &= !manual || ddl_commits;
                        }
                    }
                })
                .ok();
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
                // Script bitince tek haber: ifade başına bir yenileme gerekmez.
                if this.schema_dirty && (!this.tx_open || this.config.kind == DbKind::MySql) {
                    this.schema_dirty = false;
                    cx.emit(QueryTabEvent::SchemaChanged);
                }
                // Hata varsa onu, yoksa son ifadenin ilk sonucunu göster.
                this.selected_result = this
                    .results
                    .iter()
                    .position(|r| matches!(r.outcome, Outcome::Failed(_) | Outcome::Cancelled(_)))
                    .or_else(|| this.results.iter().rposition(|r| r.set == 0))
                    .unwrap_or(0);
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
        // Birden çok sonuç (T-SQL batch'i, prosedür): her biri ayrı sonuç sekmesi. Geçmişe ve
        // "devam edilsin mi" kararına tek ifade olarak girer.
        let (results, failed) = match result {
            Ok(QueryOutcome::Many(outcomes)) => (outcomes, None),
            Ok(outcome) => (vec![outcome], None),
            Err(error) => (Vec::new(), Some(error)),
        };
        let cancelled = self.cancel_requested;
        let mut last = match failed {
            Some(error) if cancelled => Some(Outcome::Cancelled(error.to_string())),
            Some(error) => Some(Outcome::Failed(error.to_string())),
            None => None,
        };
        if let Some(outcome) = &last {
            self.results.push(RunResult {
                sql: sql.clone(),
                set: 0,
                outcome: outcome.clone(),
            });
        }
        for (set, result) in results.into_iter().enumerate() {
            let outcome = self.show_outcome(&sql, set, result, cx);
            self.results.push(RunResult {
                sql: sql.clone(),
                set,
                outcome: outcome.clone(),
            });
            last = Some(outcome);
        }
        let outcome = last.unwrap_or(Outcome::Empty);
        let keep_going =
            !cancelled && !matches!(outcome, Outcome::Failed(_) | Outcome::Cancelled(_));
        self.record_history(&sql, &outcome, elapsed, cx);
        cx.notify();
        keep_going
    }

    /// Sürücünün tek bir sonucunu ekranda gösterilecek hale getirir. `set`: ifadenin kaçıncı
    /// sonucu ("devamını yükle" onu ister).
    fn show_outcome(
        &mut self,
        sql: &str,
        set: usize,
        outcome: QueryOutcome,
        cx: &mut Context<Self>,
    ) -> Outcome {
        match outcome {
            QueryOutcome::Rows { result, truncated } => {
                let quote = self.config.kind.quote_char();
                let grid = cx.new(|cx| {
                    DataGrid::new(result, truncated, cx).with_export_target("sonuc", quote)
                });
                let grid_sql = sql.to_string();
                self.grid_subscriptions
                    .push(
                        cx.subscribe(&grid, move |this, grid, event, cx| match event {
                            DataGridEvent::ValueEditorRequested { row, column } => {
                                this.view_value(&grid, *row, *column, cx);
                            }
                            DataGridEvent::LoadMore { offset } => {
                                this.more_task = Some(crate::data_grid::load_more_rows(
                                    grid,
                                    this.pool_key(),
                                    this.config.clone(),
                                    grid_sql.clone(),
                                    set,
                                    *offset,
                                    cx,
                                ));
                            }
                            // Sorgu sonucunda sütunun hangi tablodan geldiği bilinmez.
                            DataGridEvent::SortRequested(_) | DataGridEvent::FollowLink { .. } => {}
                        }),
                    );
                Outcome::Rows(grid)
            }
            QueryOutcome::Affected(count) => Outcome::Affected(count),
            QueryOutcome::Message(text) => Outcome::Message(text),
            // Sürücüler iç içe sonuç döndürmez.
            QueryOutcome::Many(_) => Outcome::Empty,
        }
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

    /// Prod onay çubuğu: "Çalıştır" ya da "Vazgeç".
    fn resolve_confirm(&mut self, run: bool, cx: &mut Context<Self>) {
        if let Some(statements) = self.pending_confirm.take() {
            if run {
                self.confirmed = true;
                self.start(statements, cx);
            }
        }
        cx.notify();
    }

    fn render_confirm(&self, cx: &Context<Self>) -> Option<impl IntoElement> {
        let statements = self.pending_confirm.as_ref()?;
        let writes: Vec<&String> = statements
            .iter()
            .filter(|sql| crate::db::is_modifying(&self.config.kind, sql))
            .collect();
        let first = writes
            .first()
            .and_then(|sql| sql.lines().next())
            .unwrap_or_default()
            .to_string();
        let danger = theme::environment(crate::connection::Environment::Production);
        Some(
            div()
                .flex_shrink_0()
                .px_3()
                .py_2()
                .flex()
                .flex_row()
                .items_center()
                .gap_3()
                .bg(theme::deleted_row())
                .border_b_1()
                .border_color(danger)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap_0p5()
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(danger)
                                .child(format!(
                                    "PROD: {} ifade veriyi değiştirecek. Çalıştırılsın mı?",
                                    writes.len()
                                )),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_xs()
                                .font_family(theme::DATA_FONT)
                                .text_color(theme::text_muted())
                                .child(first),
                        ),
                )
                .child(
                    div()
                        .id("confirm-run")
                        .h(px(26.))
                        .px_3()
                        .flex()
                        .items_center()
                        .rounded_md()
                        .bg(danger)
                        .text_color(theme::text_on_accent())
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, cx| this.resolve_confirm(true, cx)))
                        .child("Evet, çalıştır"),
                )
                .child(
                    div()
                        .id("confirm-cancel")
                        .h(px(26.))
                        .px_3()
                        .flex()
                        .items_center()
                        .rounded_md()
                        .border_1()
                        .border_color(theme::line_strong())
                        .text_xs()
                        .cursor_pointer()
                        .hover(|style| style.bg(theme::hover()))
                        .on_click(cx.listener(|this, _, _, cx| this.resolve_confirm(false, cx)))
                        .child("Vazgeç"),
                ),
        )
    }

    /// "Otomatik commit" anahtarı; kapalıyken işlem durumu ve Commit / Rollback.
    fn render_transaction_controls(&self, cx: &Context<Self>) -> impl IntoElement {
        let auto = self.auto_commit;
        let locked = self.tx_open;
        let small_button = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .h(px(24.))
                .px_2()
                .flex()
                .items_center()
                .rounded_md()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .cursor_pointer()
                .child(label)
        };
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .child(
                div()
                    .id("auto-commit")
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1p5()
                    .text_xs()
                    .text_color(theme::text_muted())
                    .when(!locked, |toggle| {
                        toggle.cursor_pointer().on_click(
                            cx.listener(move |this, _, _, cx| this.set_auto_commit(!auto, cx)),
                        )
                    })
                    .when(locked, |toggle| {
                        toggle.opacity(0.5).tooltip(crate::tooltip::text_tooltip(
                            "Açık işlem var: önce Commit ya da Rollback",
                        ))
                    })
                    .child(
                        div()
                            .size(px(12.))
                            .rounded_sm()
                            .border_1()
                            .border_color(if auto {
                                theme::accent()
                            } else {
                                theme::line_strong()
                            })
                            .when(auto, |check| check.bg(theme::accent())),
                    )
                    .child("Otomatik commit"),
            )
            .when(!auto && !locked, |row| {
                row.child(
                    div()
                        .text_xs()
                        .text_color(theme::text_faint())
                        .child("ilk ifadede işlem açılır"),
                )
            })
            .when(locked, |row| {
                row.child(
                    div()
                        .text_xs()
                        .text_color(theme::accent())
                        .child(format!("İşlem açık · {} ifade", self.tx_count)),
                )
                .child(
                    small_button("commit", "Commit")
                        .bg(theme::accent())
                        .text_color(theme::text_on_accent())
                        .hover(|style| style.bg(theme::accent_hover()))
                        .on_click(cx.listener(|this, _, _, cx| this.finish_transaction(true, cx))),
                )
                .child(
                    small_button("rollback", "Rollback")
                        .border_1()
                        .border_color(theme::danger())
                        .text_color(theme::danger())
                        .hover(|style| style.bg(theme::deleted_row()))
                        .on_click(cx.listener(|this, _, _, cx| this.finish_transaction(false, cx))),
                )
            })
    }

    /// Gösterilecek sonuç sayısı: bitenler ve varsa çalışan ifade.
    fn result_count(&self) -> usize {
        self.results.len() + usize::from(matches!(self.outcome, Outcome::Running))
    }

    /// Sonuçlar alt alta mı gösteriliyor (birden çok sonuç varken)?
    fn showing_stacked(&self) -> bool {
        self.stacked && self.result_count() >= 2
    }

    /// Bir sonucun kısa etiketi ve rengi: "12 satır", "hata"...
    fn result_label(outcome: &Outcome, cx: &App) -> (String, gpui::Rgba) {
        match outcome {
            Outcome::Rows(grid) => (
                format!("{} satır", grid.read(cx).row_count()),
                theme::text(),
            ),
            Outcome::Affected(count) => (format!("{count} etkilendi"), theme::text_muted()),
            Outcome::Failed(_) => ("hata".to_string(), theme::danger()),
            Outcome::Cancelled(_) => ("durduruldu".to_string(), theme::text_muted()),
            Outcome::Message(text) => (text.clone(), theme::text_muted()),
            Outcome::Running => ("çalışıyor…".to_string(), theme::text_faint()),
            Outcome::Empty => (String::new(), theme::text_muted()),
        }
    }

    /// Birden çok sonuç varsa üstte bir çubuk: sekmeler ("1 · 12 satır", "2 · hata"...) ya da
    /// alt alta görünümde sonuç sayısı; sağda görünüm düğmesi.
    fn render_result_bar(&self, cx: &Context<Self>) -> Option<impl IntoElement> {
        if self.result_count() < 2 {
            return None;
        }
        let running = matches!(self.outcome, Outcome::Running);
        let stacked = self.stacked;
        let tabs = div()
            .id("result-tabs")
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .overflow_x_scroll()
            .when(stacked, |bar| {
                bar.child(
                    div()
                        .px_1()
                        .text_xs()
                        .text_color(theme::text_muted())
                        .child(format!("{} sonuç", self.result_count())),
                )
            })
            .when(!stacked, |bar| {
                bar.children(self.results.iter().enumerate().map(|(ix, result)| {
                    let (label, color) = Self::result_label(&result.outcome, cx);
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
                })
            });
        let mode = |id: &'static str, label: &'static str, on: bool| {
            div()
                .id(id)
                .h(px(20.))
                .px_2()
                .flex()
                .items_center()
                .rounded_md()
                .text_xs()
                .cursor_pointer()
                .text_color(if on {
                    theme::text()
                } else {
                    theme::text_muted()
                })
                .when(on, |button| button.bg(theme::bg_raised()))
                .hover(|button| button.bg(theme::hover()))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.stacked = id == "layout-stacked";
                    cx.notify();
                }))
                .child(label)
        };
        Some(
            div()
                .flex_shrink_0()
                .h(px(30.))
                .px_2()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .border_b_1()
                .border_color(theme::line())
                .bg(theme::bg_panel())
                .child(tabs)
                .child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_0p5()
                        .child(mode("layout-tabs", "Sekmeler", !stacked))
                        .child(mode("layout-stacked", "Alt alta", stacked)),
                ),
        )
    }

    /// Tüm sonuçlar alt alta, her biri kendi başlığıyla. Alana sığarlarsa eşit bölüşürler;
    /// sığmazlarsa her panel sabit yükseklikte olur ve alan kendi içinde kayar.
    fn render_stacked(&self, cx: &Context<Self>) -> AnyElement {
        /// Bir panelin en az yüksekliği (başlık + birkaç satır).
        const MIN_PANEL: f32 = 240.;
        let running = matches!(self.outcome, Outcome::Running);
        let count = self.result_count();
        let area = self.body_bounds.get().size.height * (1. - self.editor_share) - px(34.);
        let fits = area / count as f32 >= px(MIN_PANEL);
        let panel = move |ix: usize| {
            div()
                .id(("result-panel", ix))
                .flex()
                .flex_col()
                .overflow_hidden()
                .when(ix + 1 < count, |panel| {
                    panel.border_b_1().border_color(theme::line())
                })
                .when(fits, |panel| panel.flex_1().min_h_0())
                .when(!fits, |panel| panel.h(px(MIN_PANEL)).flex_shrink_0())
        };
        let header = |ix: usize, label: String, color: gpui::Rgba, sql: &str| {
            let first_line = sql.lines().find(|line| !line.trim().is_empty()).unwrap_or("");
            div()
                .id(("result-panel-header", ix))
                .flex_shrink_0()
                .h(px(24.))
                .px_2()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .text_xs()
                .bg(theme::bg_panel())
                .border_b_1()
                .border_color(theme::line())
                .tooltip(crate::tooltip::text_tooltip(sql.to_string()))
                .child(
                    div()
                        .text_color(theme::text_faint())
                        .child(format!("{}", ix + 1)),
                )
                .child(div().flex_shrink_0().text_color(color).child(label))
                .child(
                    div()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .text_color(theme::text_faint())
                        .child(first_line.trim().to_string()),
                )
        };
        div()
            .id("stacked-results")
            .flex_1()
            .flex()
            .flex_col()
            .overflow_y_scroll()
            .children(self.results.iter().enumerate().map(|(ix, result)| {
                let (label, color) = Self::result_label(&result.outcome, cx);
                let body = div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .child(Self::render_outcome(&result.outcome, ix));
                // Tekerlek önce ızgarayı kaydırır; ızgara kenara dayanınca (ya da yana
                // kaydırılıyorsa hiç) dıştaki liste kaymaz / kayar.
                let body = match &result.outcome {
                    Outcome::Rows(grid) => {
                        let grid = grid.clone();
                        body.on_scroll(move |event, window, cx| {
                            let delta = event.delta.pixel_delta(window.line_height());
                            let sideways = delta.x.abs() > delta.y.abs();
                            if sideways || grid.read(cx).can_scroll_rows(delta.y < px(0.)) {
                                cx.stop_propagation();
                            }
                        })
                    }
                    _ => body,
                };
                panel(ix)
                    .child(header(ix, label, color, &result.sql))
                    .child(body)
            }))
            .when(running, |list| {
                let ix = self.results.len();
                list.child(
                    panel(ix)
                        .child(header(
                            ix,
                            "çalışıyor…".to_string(),
                            theme::text_faint(),
                            "",
                        ))
                        .child(Self::render_outcome(&Outcome::Running, ix)),
                )
            })
            .into_any_element()
    }

    pub fn file(&self) -> Option<&SqlFile> {
        self.file.as_ref()
    }

    pub fn set_file(&mut self, file: Option<SqlFile>, cx: &mut Context<Self>) {
        self.file = file;
        cx.notify();
    }

    /// Dosyaya yazılmamış değişiklik var mı? Dosyası olmayan sekmede her zaman `false`.
    pub fn has_unsaved_file(&self, cx: &App) -> bool {
        self.file
            .as_ref()
            .is_some_and(|file| file.is_dirty(self.editor.read(cx).text()))
    }

    pub fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editor
            .update(cx, |editor, cx| editor.open_find(window, cx));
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
                                .items_center()
                                .justify_between()
                                .text_xs()
                                .text_color(theme::text_muted())
                                .child(format!("Sorgu geçmişi ({total})"))
                                // Kapat düğmesi (klavyeden ⌘Y ya da Esc).
                                .child(
                                    div()
                                        .id("close-history")
                                        .size(px(22.))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .rounded_md()
                                        .text_sm()
                                        .text_color(theme::text_muted())
                                        .cursor_pointer()
                                        .hover(|style| {
                                            style.bg(theme::hover()).text_color(theme::text())
                                        })
                                        .tooltip(crate::tooltip::text_tooltip("Kapat (⌘Y, Esc)"))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.toggle_history(window, cx)
                                        }))
                                        .child("×"),
                                ),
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
        let key = self.pool_key();
        self.cancel_task = Some(cx.spawn(async move |this, cx| {
            let result = cx.background_spawn(async move { pool.cancel(key) }).await;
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
        let name = grid.column_names().get(column).cloned().unwrap_or_default();
        let viewer = match (grid.cell_value(row, column), grid.cell_bytes(row, column)) {
            (Some(value), _) => cx.new(|cx| ValueEditor::new(name, String::new(), value, true, cx)),
            (None, Some(bytes)) => cx.new(|cx| ValueEditor::bytes(name, String::new(), bytes, cx)),
            (None, None) => return,
        };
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
            .child(self.render_transaction_controls(cx))
            .children(self.cancel_error.clone().map(|error| {
                div()
                    .text_xs()
                    .child(error_message("copy-cancel-error", &error))
            }))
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
                            .path(icon::for_kind(&self.config.kind))
                            .size(px(14.))
                            .text_color(theme::icon_database()),
                    )
                    .child(self.config.name.clone())
                    .children(crate::badge::connection_badge(&self.config)),
            )
    }

    /// Tek bir sonucun gövdesi. `ix`: alt alta görünümde kaçıncı panel (öğe kimlikleri için).
    fn render_outcome(outcome: &Outcome, ix: usize) -> AnyElement {
        let message =
            |text: String, color| div().p_3().text_color(color).child(text).into_any_element();
        match outcome {
            Outcome::Empty => message(
                "Sonuçlar burada görünecek. Seçili metin varsa yalnızca o çalışır.".to_string(),
                theme::text_faint(),
            ),
            Outcome::Running => message("Sorgu çalışıyor...".to_string(), theme::text_muted()),
            Outcome::Affected(count) => {
                message(format!("{count} satır etkilendi."), theme::text_muted())
            }
            Outcome::Failed(error) => div()
                .p_3()
                .child(error_message(("copy-query-error", ix), error))
                .into_any_element(),
            Outcome::Message(text) => message(text.clone(), theme::text_muted()),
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
        // Sürükleme bittiyse vurgu da kalksın.
        if !cx.has_active_drag() {
            self.resizing = false;
        }
        let bounds = self.body_bounds.clone();
        div()
            .key_context(CONTEXT)
            .on_drag_move::<EditorSplitDrag>(cx.listener(
                move |this, event: &gpui::DragMoveEvent<EditorSplitDrag>, _, cx| {
                    let area = bounds.get();
                    if area.size.height > px(0.) {
                        let share = (event.event.position.y - area.top()) / area.size.height;
                        this.resizing = true;
                        this.editor_share = share.clamp(0.12, 0.88);
                        cx.notify();
                    }
                },
            ))
            .on_action(cx.listener(Self::cancel_action))
            .on_action(cx.listener(Self::toggle_history_action))
            .on_action(cx.listener(Self::run_all_action))
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(self.render_toolbar(cx))
            .children(self.render_confirm(cx))
            // Editör üstte, sonuçlar altta; aradaki çizgi sürüklenerek oran değişir.
            .child(
                div()
                    .flex_1()
                    .relative()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .child(crate::splitter::bounds_tracker(self.body_bounds.clone()))
                    .child(
                        div()
                            .h(relative(self.editor_share))
                            .flex_shrink_0()
                            .overflow_hidden()
                            .child(self.editor.clone()),
                    )
                    .child(crate::splitter::handle(
                        "editor-splitter",
                        crate::splitter::Axis::Horizontal,
                        self.resizing && cx.has_active_drag(),
                        EditorSplitDrag,
                    ))
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .overflow_hidden()
                            .children(self.render_result_bar(cx))
                            .child(if self.showing_stacked() {
                                self.render_stacked(cx)
                            } else {
                                Self::render_outcome(&self.outcome, 0)
                            }),
                    ),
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
