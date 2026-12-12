mod app_info;
mod assets;
mod code_editor;
mod connection;
mod data_grid;
mod db;
mod new_connection_dialog;
mod query_tab;
mod secrets;
mod sidebar;
mod storage;
mod text_input;
mod theme;

use data_grid::DataGrid;
use new_connection_dialog::{DialogEvent, NewConnectionDialog};
use sidebar::Sidebar;

use app_info::{APP_ID, APP_NAME, APP_VERSION};
use gpui::{
    AnyElement, App, Bounds, Context, Entity, Focusable, FontWeight, Subscription, Task,
    TitlebarOptions, Window, WindowBounds, WindowOptions, div, prelude::*, px, size, svg,
};
use gpui_platform::application;

use crate::{
    connection::ConnectionConfig,
    db::{QueryOutcome, ROW_LIMIT, pool::Pool},
    query_tab::QueryTab,
    sidebar::SidebarEvent,
};

enum TabState {
    Loading,
    Loaded(Entity<DataGrid>),
    Failed(String),
}

/// Sekmenin içeriği: bir tablonun verisi ya da bir SQL editörü.
enum TabKind {
    Table {
        schema: String,
        table: String,
        state: TabState,
        _load_task: Option<Task<()>>,
    },
    Query(Entity<QueryTab>),
}

/// İçerik tarafındaki bir sekme.
struct Tab {
    /// Sekmenin kendi kimliği; yükleme bitince sekmeyi bununla buluruz.
    id: usize,
    connection_id: usize,
    /// Tablo sekmesinde tablonun adı, sorgu sekmesinde "SQL 1" gibi.
    title: String,
    kind: TabKind,
}

/// Ana pencerenin kök görünümü: solda sidebar, sağda sekmeler.
struct RootView {
    sidebar: Entity<Sidebar>,
    _subscriptions: Vec<Subscription>,
    tabs: Vec<Tab>,
    /// Görünen sekmenin `tabs` içindeki sırası.
    active_tab: Option<usize>,
    next_tab_id: usize,
    /// Sorgu sekmelerine "SQL 1", "SQL 2"... diye ad vermek için.
    next_query_number: usize,
    dialog: Option<Entity<NewConnectionDialog>>,
    dialog_subscription: Option<Subscription>,
}

impl RootView {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let sidebar = cx.new(|_| Sidebar::new());
        // `subscribe_in`: olay işleyicisine `window` da gelir (editöre odaklanmak için gerekli).
        let subscription = cx.subscribe_in(
            &sidebar,
            window,
            |this, _sidebar, event, window, cx| match event {
                SidebarEvent::QueryEditorRequested { id, config } => {
                    this.open_query(*id, config.clone(), window, cx)
                }
                SidebarEvent::AddConnectionRequested => this.open_dialog(None, cx),
                SidebarEvent::EditConnectionRequested { id, config } => {
                    this.open_dialog(Some((*id, config.clone())), cx)
                }
                SidebarEvent::ConnectionRemoved { id } => this.close_connection_tabs(*id, cx),
                SidebarEvent::TableSelected {
                    connection_id,
                    config,
                    schema,
                    table,
                } => this.open_table(
                    *connection_id,
                    config.clone(),
                    schema.clone(),
                    table.clone(),
                    cx,
                ),
            },
        );
        Self {
            sidebar,
            _subscriptions: vec![subscription],
            tabs: Vec::new(),
            active_tab: None,
            next_tab_id: 0,
            next_query_number: 1,
            dialog: None,
            dialog_subscription: None,
        }
    }

    /// `editing` doluysa var olan bağlantıyı düzenleme modunda, boşsa yeni bağlantı için açar.
    fn open_dialog(&mut self, editing: Option<(usize, ConnectionConfig)>, cx: &mut Context<Self>) {
        let dialog = cx.new(|cx| match editing {
            Some((id, config)) => NewConnectionDialog::edit(id, &config, cx),
            None => NewConnectionDialog::new(cx),
        });
        let subscription = cx.subscribe(&dialog, |this, _dialog, event, cx| match event {
            DialogEvent::Cancelled => this.close_dialog(cx),
            DialogEvent::Created(config) => {
                let config = config.clone();
                this.sidebar
                    .update(cx, |sidebar, cx| sidebar.add_connection(config, cx));
                this.close_dialog(cx);
            }
            DialogEvent::Updated { id, config } => {
                let (id, config) = (*id, config.clone());
                this.sidebar
                    .update(cx, |sidebar, cx| sidebar.update_connection(id, config, cx));
                // Açık sekmeler eski ayara göre yüklendi; kapat.
                this.close_connection_tabs(id, cx);
                this.close_dialog(cx);
            }
        });
        self.dialog = Some(dialog);
        self.dialog_subscription = Some(subscription);
        cx.notify();
    }

    fn close_dialog(&mut self, cx: &mut Context<Self>) {
        self.dialog = None;
        self.dialog_subscription = None;
        cx.notify();
    }

    // ---- Sekmeler ----

    /// Tablo zaten bir sekmede açıksa ona geçer; değilse yeni sekme açıp veriyi yükler.
    fn open_table(
        &mut self,
        connection_id: usize,
        config: ConnectionConfig,
        schema: String,
        table: String,
        cx: &mut Context<Self>,
    ) {
        if let Some(ix) = self.tabs.iter().position(|tab| {
            tab.connection_id == connection_id
                && matches!(&tab.kind, TabKind::Table { schema: s, table: t, .. }
                    if *s == schema && *t == table)
        }) {
            self.active_tab = Some(ix);
            cx.notify();
            return;
        }

        let tab_id = self.next_tab_id;
        self.next_tab_id += 1;
        let (schema_name, table_name) = (schema.clone(), table.clone());
        let pool = Pool::global(cx);
        let task = cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    pool.run(connection_id, &config, |driver| {
                        // Adların nasıl tırnaklanacağını sürücü bilir.
                        let sql = driver.preview_sql(&schema_name, &table_name);
                        driver.execute(&sql, ROW_LIMIT)
                    })
                })
                .await;
            this.update(cx, |this, cx| {
                // Beklerken sekme kapatılmış olabilir: id ile ara.
                let Some(TabKind::Table { state, .. }) = this
                    .tabs
                    .iter_mut()
                    .find(|tab| tab.id == tab_id)
                    .map(|tab| &mut tab.kind)
                else {
                    return;
                };
                *state = match result {
                    Ok(QueryOutcome::Rows { result, truncated }) => {
                        TabState::Loaded(cx.new(|cx| DataGrid::new(result, truncated, cx)))
                    }
                    Ok(QueryOutcome::Affected(_)) => {
                        TabState::Failed("Tablo sorgusu satır döndürmedi.".to_string())
                    }
                    Err(error) => TabState::Failed(error.to_string()),
                };
                cx.notify();
            })
            .ok();
        });
        // Varsayılan şemadaki tablolar yalın adla, diğerleri `şema.tablo` olarak görünür.
        let title = if schema == "public" || schema == "main" {
            table.clone()
        } else {
            format!("{schema}.{table}")
        };
        self.tabs.push(Tab {
            id: tab_id,
            connection_id,
            title,
            kind: TabKind::Table {
                schema,
                table,
                state: TabState::Loading,
                _load_task: Some(task),
            },
        });
        self.active_tab = Some(self.tabs.len() - 1);
        cx.notify();
    }

    /// Bağlantı için yeni bir SQL editörü sekmesi açar ve editöre odaklanır.
    fn open_query(
        &mut self,
        connection_id: usize,
        config: ConnectionConfig,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let query = cx.new(|cx| QueryTab::new(connection_id, config, cx));
        query.focus_handle(cx).focus(window, cx);
        let id = self.next_tab_id;
        self.next_tab_id += 1;
        let title = format!("SQL {}", self.next_query_number);
        self.next_query_number += 1;
        self.tabs.push(Tab {
            id,
            connection_id,
            title,
            kind: TabKind::Query(query),
        });
        self.active_tab = Some(self.tabs.len() - 1);
        cx.notify();
    }

    fn close_tab(&mut self, ix: usize, cx: &mut Context<Self>) {
        if ix >= self.tabs.len() {
            return;
        }
        self.tabs.remove(ix);
        self.active_tab = match self.active_tab {
            _ if self.tabs.is_empty() => None,
            // Kapanan sekme görünen sekmeden önceyse, görünen bir sola kaydı.
            Some(active) if active > ix => Some(active - 1),
            // Görünen sekme kapandıysa aynı yerdekine (ya da sonuncuya) geç.
            Some(active) if active == ix => Some(ix.min(self.tabs.len() - 1)),
            other => other,
        };
        cx.notify();
    }

    fn close_connection_tabs(&mut self, connection_id: usize, cx: &mut Context<Self>) {
        while let Some(ix) = self
            .tabs
            .iter()
            .position(|tab| tab.connection_id == connection_id)
        {
            self.close_tab(ix, cx);
        }
    }

    fn render_tab_bar(&self, cx: &Context<Self>) -> impl IntoElement {
        div()
            .id("tab-bar")
            .flex()
            .flex_row()
            .flex_shrink_0()
            .h(px(36.))
            .overflow_x_scroll()
            .bg(theme::bg_panel())
            .border_b_1()
            .border_color(theme::line())
            .children(self.tabs.iter().enumerate().map(|(ix, tab)| {
                let active = self.active_tab == Some(ix);
                div()
                    .id(("tab", tab.id))
                    .relative()
                    .flex()
                    .flex_row()
                    .items_center()
                    .flex_shrink_0()
                    .gap_2()
                    .pl_3()
                    .pr_1p5()
                    .border_r_1()
                    .border_color(theme::line())
                    .cursor_pointer()
                    .child({
                        let (path, color) = match &tab.kind {
                            TabKind::Table { .. } => (assets::icon::TABLE, theme::icon_table()),
                            TabKind::Query(_) => (assets::icon::QUERY, theme::icon_query()),
                        };
                        svg().path(path).size(px(13.)).text_color(if active {
                            color
                        } else {
                            theme::text_faint()
                        })
                    })
                    // Aktif sekme: zeminle birleşir ve altında amber bir çizgi olur.
                    .when(active, |tab| {
                        tab.bg(theme::bg_app()).child(
                            div()
                                .absolute()
                                .left_0()
                                .right_0()
                                .bottom_0()
                                .h(px(2.))
                                .bg(theme::accent()),
                        )
                    })
                    .when(!active, |tab| {
                        tab.text_color(theme::text_muted())
                            .hover(|style| style.bg(theme::hover()))
                    })
                    .on_click(cx.listener(move |this, _event, _window, cx| {
                        this.active_tab = Some(ix);
                        cx.notify();
                    }))
                    .child(tab.title.clone())
                    .child(
                        div()
                            .id(("close-tab", tab.id))
                            .size(px(18.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_sm()
                            .text_color(theme::text_faint())
                            .hover(|style| style.bg(theme::line()).text_color(theme::text()))
                            .child("×")
                            .on_click(cx.listener(move |this, _event, _window, cx| {
                                cx.stop_propagation();
                                this.close_tab(ix, cx);
                            })),
                    )
            }))
    }

    fn render_active_tab(&self) -> AnyElement {
        let Some(tab) = self.active_tab.and_then(|ix| self.tabs.get(ix)) else {
            return div()
                .flex_1()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap_2()
                .child(
                    svg()
                        .path(assets::icon::TABLE)
                        .size(px(36.))
                        .text_color(theme::line_strong()),
                )
                .child(
                    div()
                        .text_color(theme::text_muted())
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("Bir tablo açın"),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(theme::text_faint())
                        .child("Soldaki ağaçta bir bağlantıyı açıp tablosuna tıklayın."),
                )
                .into_any_element();
        };
        let state = match &tab.kind {
            TabKind::Query(query) => {
                return div()
                    .flex_1()
                    .overflow_hidden()
                    .child(query.clone())
                    .into_any_element();
            }
            TabKind::Table { state, .. } => state,
        };
        match state {
            TabState::Loading => div()
                .p_3()
                .text_color(theme::text_muted())
                .child("Veri yükleniyor...")
                .into_any_element(),
            TabState::Failed(error) => div()
                .p_3()
                .text_color(theme::danger())
                .child(error.clone())
                .into_any_element(),
            TabState::Loaded(grid) => div()
                .flex_1()
                .overflow_hidden()
                .child(grid.clone())
                .into_any_element(),
        }
    }
}

impl Render for RootView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .bg(theme::bg_app())
            .text_color(theme::text())
            .text_size(px(13.))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_1()
                    // Bir kaydırma kabının üstündeki her flex_1 ata `overflow_hidden` olmalı;
                    // yoksa içerik kendi boyutu kadar büyür ve hiçbir şey kaymaz.
                    .overflow_hidden()
                    .child(self.sidebar.clone())
                    .child(
                        div()
                            .flex_1()
                            .overflow_hidden()
                            .flex()
                            .flex_col()
                            .when(!self.tabs.is_empty(), |content| {
                                content.child(self.render_tab_bar(cx))
                            })
                            .child(self.render_active_tab()),
                    ),
            )
            .child(
                div()
                    .h(px(24.))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px_3()
                    .bg(theme::bg_panel())
                    .border_color(theme::line())
                    .border_t_1()
                    .text_xs()
                    .text_color(theme::text_faint())
                    .child(format!("{APP_NAME} {APP_VERSION}"))
                    .when(!self.tabs.is_empty(), |bar| {
                        bar.child(format!("{} sekme açık", self.tabs.len()))
                    }),
            )
            .when_some(self.dialog.clone(), |root, dialog| {
                root.child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(theme::overlay())
                        .occlude()
                        .child(dialog),
                )
            })
    }
}

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    application()
        .with_assets(assets::Assets)
        .run(|cx: &mut App| {
            text_input::bind_keys(cx);
            data_grid::bind_keys(cx);
            code_editor::bind_keys(cx);
            let bounds = Bounds::centered(None, size(px(1200.), px(800.)), cx);
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    titlebar: Some(TitlebarOptions {
                        title: Some(APP_NAME.into()),
                        ..Default::default()
                    }),
                    app_id: Some(APP_ID.to_string()),
                    ..Default::default()
                },
                |window, cx| cx.new(|cx| RootView::new(window, cx)),
            )
            .detach_and_log_err(cx);
            cx.activate(true);
        });
}
