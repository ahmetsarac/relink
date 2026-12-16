use std::collections::HashMap;

use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, AppContext, ClickEvent, Context, Div, ElementId, Entity, EventEmitter,
    FontWeight, IntoElement, MouseButton, MouseDownEvent, ParentElement, Pixels, Point,
    PromptButton, PromptLevel, Render, Rgba, Stateful, Styled, Subscription, Task, Window,
    anchored, deferred, div, px, svg,
};
use gpui::{InteractiveElement, StatefulInteractiveElement};

use crate::assets::icon;
use crate::connection::ConnectionConfig;
use crate::db::pool::Pool;
use crate::db::{ObjectKind, TableDetails};
use crate::storage;
use crate::text_input::{TextInput, TextInputEvent};
use crate::theme;

/// Ağaçta bir dalın içeriğinin yüklenme durumu.
enum LoadState<T> {
    NotLoaded,
    Loading,
    Loaded(T),
    Failed(String),
}

impl<T> LoadState<T> {
    /// Henüz yüklenmedi ya da hata aldı: açılınca (yeniden) yüklenmeli.
    fn needs_load(&self) -> bool {
        matches!(self, LoadState::NotLoaded | LoadState::Failed(_))
    }
}

/// Tablonun altındaki bölümler.
#[derive(Clone, Copy, PartialEq, Debug)]
enum TableSection {
    Columns,
    Indexes,
    ForeignKeys,
    Constraints,
}

impl TableSection {
    const ALL: [TableSection; 4] = [
        TableSection::Columns,
        TableSection::Indexes,
        TableSection::ForeignKeys,
        TableSection::Constraints,
    ];

    fn label(self) -> &'static str {
        match self {
            TableSection::Columns => "Columns",
            TableSection::Indexes => "Indexes",
            TableSection::ForeignKeys => "Foreign Keys",
            TableSection::Constraints => "Constraints",
        }
    }
}

/// Klasördeki bir nesne. Tablolar açılabilir: yapıları (sütunlar, index'ler, yabancı
/// anahtarlar) ilk açılışta yüklenir.
struct ItemNode {
    name: String,
    expanded: bool,
    details: LoadState<TableDetails>,
    /// Hangi bölüm (Columns / Indexes / Foreign Keys) açık.
    open_sections: Vec<TableSection>,
    load_task: Option<Task<()>>,
}

impl ItemNode {
    fn new(name: String) -> Self {
        Self {
            name,
            expanded: false,
            details: LoadState::NotLoaded,
            // Sütunlar en çok bakılan bölüm: açık gelsin.
            open_sections: vec![TableSection::Columns],
            load_task: None,
        }
    }
}

/// Şemanın altındaki klasör: "Tables", "Views"... İçeriği ilk açılışta yüklenir.
struct FolderNode {
    kind: ObjectKind,
    expanded: bool,
    items: LoadState<Vec<ItemNode>>,
    load_task: Option<Task<()>>,
}

/// Bağlantının altındaki şema (Postgres: `public`, `sales`...; SQLite: `main`).
struct SchemaNode {
    name: String,
    expanded: bool,
    folders: Vec<FolderNode>,
}

impl SchemaNode {
    /// `kinds`: bu veritabanında hangi klasörler var (sürücü söyler).
    fn new(name: String, kinds: &[ObjectKind]) -> Self {
        Self {
            name,
            expanded: false,
            folders: kinds
                .iter()
                .copied()
                .map(|kind| FolderNode {
                    kind,
                    expanded: false,
                    items: LoadState::NotLoaded,
                    load_task: None,
                })
                .collect(),
        }
    }

    /// Klasörün öğeleri, yüklendiyse.
    fn items(&self, kind: ObjectKind) -> Option<&Vec<ItemNode>> {
        let folder = self.folders.iter().find(|folder| folder.kind == kind)?;
        match &folder.items {
            LoadState::Loaded(items) => Some(items),
            _ => None,
        }
    }
}

/// Seçili satırın adları: şema, klasör, öğe.
type SelectedPath = (String, Option<ObjectKind>, Option<String>);

/// Veritabanından yeniden okunan yapı (`refresh_structure`).
#[derive(Default)]
struct Structure {
    schemas: Vec<String>,
    kinds: Vec<ObjectKind>,
    folders: Vec<(String, ObjectKind, Vec<String>)>,
    /// (şema, tablo) → yapısı.
    details: HashMap<(String, String), TableDetails>,
}

/// Eski ağacı yeni okunan adlarla birleştirir: kalan dallar açık/kapalı durumunu korur,
/// yeniler eklenir, silinenler gider.
fn merge_schemas(old: Vec<SchemaNode>, mut fresh: Structure) -> Vec<SchemaNode> {
    let mut old: HashMap<String, SchemaNode> = old
        .into_iter()
        .map(|schema| (schema.name.clone(), schema))
        .collect();
    let mut schemas: Vec<SchemaNode> = fresh
        .schemas
        .into_iter()
        .map(|name| {
            old.remove(&name)
                .unwrap_or_else(|| SchemaNode::new(name, &fresh.kinds))
        })
        .collect();
    for (schema, kind, names) in fresh.folders {
        let folder = schemas
            .iter_mut()
            .find(|node| node.name == schema)
            .and_then(|node| node.folders.iter_mut().find(|folder| folder.kind == kind));
        let Some(folder) = folder else { continue };
        // Bu arada elle yenilenmiş olabilir; o yükleme kendi sonucunu yazar.
        let LoadState::Loaded(items) = &mut folder.items else {
            continue;
        };
        let mut old: HashMap<String, ItemNode> = std::mem::take(items)
            .into_iter()
            .map(|item| (item.name.clone(), item))
            .collect();
        *items = names
            .into_iter()
            .map(|name| {
                let Some(mut item) = old.remove(&name) else {
                    return ItemNode::new(name);
                };
                if matches!(item.details, LoadState::Loaded(_)) {
                    if let Some(details) = fresh.details.remove(&(schema.clone(), name)) {
                        item.details = LoadState::Loaded(details);
                    } else if !item.expanded {
                        // Kapalı tablo: sütunları değişmiş olabilir, açılınca yeniden okunsun.
                        item.details = LoadState::NotLoaded;
                    }
                }
                item
            })
            .collect();
    }
    schemas
}

struct ConnectionNode {
    id: usize,
    config: ConnectionConfig,
    expanded: bool,
    /// Şemalar bağlantı ilk açıldığında yüklenir.
    schemas: LoadState<Vec<SchemaNode>>,
    load_task: Option<Task<()>>,
    /// Yenilemeden önce hangi şema/klasörler açıktı: yeni liste gelince geri açılır.
    restore: Option<Vec<(String, bool, Vec<ObjectKind>)>>,
    /// Son ölçülen gecikme (`SELECT 1` gidiş-dönüşü); bağlantı satırında rozet.
    latency: Option<std::time::Duration>,
}

impl ConnectionNode {
    fn new(id: usize, config: ConnectionConfig) -> Self {
        Self {
            id,
            config,
            expanded: false,
            schemas: LoadState::NotLoaded,
            load_task: None,
            restore: None,
            latency: None,
        }
    }
}

/// Ağaçtaki bir satırın kimliği. Seçili satırı işaretlemek için kullanılır.
/// Bağlantıyı sıra numarasıyla değil id ile tuttuğumuz için liste değişse de doğru kalır.
/// Şema, nesne ve öğeler o dalın içindeki sıralarıyla tutulur.
#[derive(Clone, Copy, PartialEq)]
enum TreeKey {
    Connection(usize),
    Schema(usize, usize),
    Folder(usize, usize, ObjectKind),
    Item(usize, usize, ObjectKind, usize),
}

/// Sağ tıkla açılan menü: hangi bağlantı için ve ekranın neresinde.
struct ContextMenu {
    node_id: usize,
    position: Point<Pixels>,
}

pub struct Sidebar {
    nodes: Vec<ConnectionNode>,
    selected: Option<TreeKey>,
    next_id: usize,
    context_menu: Option<ContextMenu>,
    /// Ağaçta arama kutusu: doluysa yalnızca adı eşleşen nesneler görünür.
    search: Entity<TextInput>,
    _subscriptions: Vec<Subscription>,
}

pub enum SidebarEvent {
    TableSelected {
        connection_id: usize,
        config: ConnectionConfig,
        schema: String,
        table: String,
    },
    ConnectionRemoved {
        id: usize,
    },
    AddConnectionRequested,
    SettingsRequested,
    QueryEditorRequested {
        id: usize,
        config: ConnectionConfig,
    },
    EditConnectionRequested {
        id: usize,
        config: ConnectionConfig,
    },
    /// Fonksiyon / sequence / tip / index / trigger tanımını bir SQL sekmesinde göster.
    DefinitionRequested {
        connection_id: usize,
        config: ConnectionConfig,
        schema: String,
        name: String,
        kind: ObjectKind,
    },
}

impl EventEmitter<SidebarEvent> for Sidebar {}

impl Sidebar {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let connections = match storage::load_connections() {
            Ok(mut list) => {
                // Kimliği olmayan (eski) bağlantılara kimlik ver ve kaydet.
                let mut changed = false;
                for config in &mut list {
                    if config.uid.is_empty() {
                        config.uid = uuid::Uuid::new_v4().to_string();
                        changed = true;
                    }
                }
                if changed {
                    if let Err(error) = storage::save_connections(&list) {
                        log::error!("bağlantılar kaydedilemedi: {error}");
                    }
                }
                list
            }
            Err(error) => {
                log::error!("bağlantılar okunamadı: {error}");
                Vec::new()
            }
        };
        let nodes: Vec<ConnectionNode> = connections
            .into_iter()
            .enumerate()
            .map(|(id, config)| ConnectionNode::new(id, config))
            .collect();
        let next_id = nodes.len();
        let search = cx.new(|cx| TextInput::new("Tablo ara", cx).compact());
        let subscriptions = vec![
            // Her harfte yeniden süz; arama başlayınca gerekli klasörleri yükle.
            cx.observe(&search, |this, _search, cx| {
                this.load_for_search(cx);
                cx.notify();
            }),
            cx.subscribe(&search, |_this, search, event, cx| {
                if let TextInputEvent::Cancel = event {
                    search.update(cx, |search, cx| search.set_text("", cx));
                }
            }),
        ];
        Self {
            nodes,
            selected: None,
            next_id,
            context_menu: None,
            search,
            _subscriptions: subscriptions,
        }
    }

    /// Arama metni (küçük harfle); boşsa `None`.
    fn search_text(&self, cx: &App) -> Option<String> {
        let text = self.search.read(cx).text().trim().to_lowercase();
        (!text.is_empty()).then_some(text)
    }

    /// Arama yapılırken açık bağlantılardaki Tables ve Views klasörlerini (yüklenmemişse)
    /// yükle: aranan tablo kapalı bir klasörde olabilir.
    fn load_for_search(&mut self, cx: &mut Context<Self>) {
        if self.search_text(cx).is_none() {
            return;
        }
        let mut wanted = Vec::new();
        for node in &self.nodes {
            if let (true, LoadState::Loaded(schemas)) = (node.expanded, &node.schemas) {
                for schema in schemas {
                    for folder in &schema.folders {
                        if matches!(folder.kind, ObjectKind::Table | ObjectKind::View)
                            && matches!(folder.items, LoadState::NotLoaded)
                        {
                            wanted.push((node.id, schema.name.clone(), folder.kind));
                        }
                    }
                }
            }
        }
        for (id, schema, kind) in wanted {
            self.load_folder(id, schema, kind, cx);
        }
    }

    /// Bağlantının şemalarını ve açık klasörlerini yeniden yükler; açık dallar açık kalır.
    pub fn refresh_connection(&mut self, id: usize, cx: &mut Context<Self>) {
        let Some(node) = self.node_mut(id) else {
            return;
        };
        if let LoadState::Loaded(schemas) = &node.schemas {
            node.restore = Some(
                schemas
                    .iter()
                    .map(|schema| {
                        let open = schema
                            .folders
                            .iter()
                            .filter(|folder| folder.expanded)
                            .map(|folder| folder.kind)
                            .collect();
                        (schema.name.clone(), schema.expanded, open)
                    })
                    .collect(),
            );
        }
        node.expanded = true;
        self.load_schemas(id, cx);
        cx.notify();
    }

    /// Yapı değişti (bir SQL sekmesinde CREATE, DROP...): yüklü dalları arka planda yeniden
    /// okur ve yerinde günceller. `refresh_connection`'dan farkı: ağaç "yükleniyor" durumuna
    /// düşmez, açık tablolar ve seçim korunur. Bağlantı ağaçta hiç açılmadıysa iş yoktur.
    pub fn refresh_structure(&mut self, id: usize, cx: &mut Context<Self>) {
        let Some(node) = self.node_mut(id) else {
            return;
        };
        let LoadState::Loaded(schemas) = &node.schemas else {
            return;
        };
        // Okunacaklar: içeriği yüklü klasörler ve yapısı açık duran tablolar.
        let mut folders = Vec::new();
        let mut tables = Vec::new();
        for schema in schemas {
            for folder in &schema.folders {
                let LoadState::Loaded(items) = &folder.items else {
                    continue;
                };
                folders.push((schema.name.clone(), folder.kind));
                for item in items {
                    if item.expanded && matches!(item.details, LoadState::Loaded(_)) {
                        tables.push((schema.name.clone(), item.name.clone()));
                    }
                }
            }
        }
        let config = node.config.clone();
        let pool = Pool::global(cx);
        let task = cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    pool.run(id, &config, |driver| {
                        let mut fresh = Structure {
                            schemas: driver.list_schemas()?,
                            kinds: driver.object_kinds(),
                            ..Default::default()
                        };
                        for (schema, kind) in &folders {
                            if fresh.schemas.contains(schema) {
                                let names = driver.list_objects(schema, *kind)?;
                                fresh.folders.push((schema.clone(), *kind, names));
                            }
                        }
                        for (schema, table) in &tables {
                            // Tablo silinmiş olabilir: hata, yenilemeyi durdurmasın.
                            if let Ok(details) = driver.describe_table(schema, table) {
                                fresh
                                    .details
                                    .insert((schema.clone(), table.clone()), details);
                            }
                        }
                        Ok(fresh)
                    })
                })
                .await;
            this.update(cx, |this, cx| match result {
                Ok(fresh) => {
                    this.apply_structure(id, fresh);
                    cx.notify();
                }
                Err(error) => log::warn!("ağaç yenilenemedi: {error}"),
            })
            .ok();
        });
        if let Some(node) = self.node_mut(id) {
            node.load_task = Some(task);
        }
    }

    /// Yeni okunan yapıyı ağaca işler. Seçim sıra numarasıyla tutulduğu için, araya yeni bir
    /// tablo girince başka satıra kaymasın diye adıyla yeniden bulunur.
    fn apply_structure(&mut self, id: usize, fresh: Structure) {
        let selected = self.selected_path(id);
        if let Some(node) = self.node_mut(id)
            && let LoadState::Loaded(schemas) = &mut node.schemas
        {
            *schemas = merge_schemas(std::mem::take(schemas), fresh);
        }
        if let Some(path) = selected {
            self.selected = self.find_path(id, &path);
        }
    }

    /// Seçili satır `id` bağlantısının içindeyse adları: şema, klasör, öğe.
    fn selected_path(&self, id: usize) -> Option<SelectedPath> {
        let (sx, kind, ix) = match self.selected? {
            TreeKey::Schema(node, sx) if node == id => (sx, None, None),
            TreeKey::Folder(node, sx, kind) if node == id => (sx, Some(kind), None),
            TreeKey::Item(node, sx, kind, ix) if node == id => (sx, Some(kind), Some(ix)),
            _ => return None,
        };
        let node = self.nodes.iter().find(|node| node.id == id)?;
        let LoadState::Loaded(schemas) = &node.schemas else {
            return None;
        };
        let schema = schemas.get(sx)?;
        let item = match (kind, ix) {
            (Some(kind), Some(ix)) => Some(schema.items(kind)?.get(ix)?.name.clone()),
            _ => None,
        };
        Some((schema.name.clone(), kind, item))
    }

    /// `selected_path`'in tersi. Satır artık yoksa (tablo silindi) `None`.
    fn find_path(&self, id: usize, (schema, kind, item): &SelectedPath) -> Option<TreeKey> {
        let node = self.nodes.iter().find(|node| node.id == id)?;
        let LoadState::Loaded(schemas) = &node.schemas else {
            return None;
        };
        let sx = schemas.iter().position(|node| node.name == *schema)?;
        Some(match (kind, item) {
            (Some(kind), Some(item)) => {
                let items = schemas[sx].items(*kind)?;
                let ix = items.iter().position(|node| node.name == *item)?;
                TreeKey::Item(id, sx, *kind, ix)
            }
            (Some(kind), None) => TreeKey::Folder(id, sx, *kind),
            _ => TreeKey::Schema(id, sx),
        })
    }

    /// Başlıktaki yenile düğmesi: seçili bağlantı, yoksa açık olanların hepsi.
    fn refresh_selected(&mut self, cx: &mut Context<Self>) {
        let selected = self.selected.as_ref().map(|key| match key {
            TreeKey::Connection(id)
            | TreeKey::Schema(id, _)
            | TreeKey::Folder(id, _, _)
            | TreeKey::Item(id, _, _, _) => *id,
        });
        let ids: Vec<usize> = match selected {
            Some(id) => vec![id],
            None => self
                .nodes
                .iter()
                .filter(|node| node.expanded)
                .map(|node| node.id)
                .collect(),
        };
        for id in ids {
            self.refresh_connection(id, cx);
        }
    }

    fn node_mut(&mut self, id: usize) -> Option<&mut ConnectionNode> {
        self.nodes.iter_mut().find(|node| node.id == id)
    }

    /// `id` bağlantısının `sx` sıradaki şeması (şemalar yüklendiyse).
    fn schema_at(&mut self, id: usize, sx: usize) -> Option<&mut SchemaNode> {
        match &mut self.node_mut(id)?.schemas {
            LoadState::Loaded(schemas) => schemas.get_mut(sx),
            _ => None,
        }
    }

    /// Şemayı adıyla bulur: arka plan yüklemesi bittiğinde sıra değişmiş olabilir.
    fn folder_mut(&mut self, id: usize, schema: &str, kind: ObjectKind) -> Option<&mut FolderNode> {
        let LoadState::Loaded(schemas) = &mut self.node_mut(id)?.schemas else {
            return None;
        };
        schemas
            .iter_mut()
            .find(|node| node.name == schema)?
            .folders
            .iter_mut()
            .find(|folder| folder.kind == kind)
    }

    // ---- Tıklamalar ----

    fn click_connection(&mut self, id: usize, cx: &mut Context<Self>) {
        self.selected = Some(TreeKey::Connection(id));
        let Some(node) = self.node_mut(id) else {
            return;
        };
        node.expanded = !node.expanded;
        if node.expanded && node.schemas.needs_load() {
            self.load_schemas(id, cx);
        }
        cx.notify();
    }

    fn click_schema(&mut self, id: usize, sx: usize, cx: &mut Context<Self>) {
        self.selected = Some(TreeKey::Schema(id, sx));
        if let Some(schema) = self.schema_at(id, sx) {
            schema.expanded = !schema.expanded;
        }
        cx.notify();
    }

    fn click_folder(&mut self, id: usize, sx: usize, kind: ObjectKind, cx: &mut Context<Self>) {
        self.selected = Some(TreeKey::Folder(id, sx, kind));
        let Some(schema) = self.schema_at(id, sx) else {
            return;
        };
        let schema_name = schema.name.clone();
        let Some(folder) = schema.folders.iter_mut().find(|folder| folder.kind == kind) else {
            return;
        };
        folder.expanded = !folder.expanded;
        if folder.expanded && folder.items.needs_load() {
            self.load_folder(id, schema_name, kind, cx);
        }
        cx.notify();
    }

    fn click_item(
        &mut self,
        id: usize,
        sx: usize,
        kind: ObjectKind,
        ix: usize,
        cx: &mut Context<Self>,
    ) {
        self.selected = Some(TreeKey::Item(id, sx, kind, ix));
        if !kind.has_data() {
            // Veri yok: tanımını (CREATE ...) bir SQL sekmesinde göster.
            let Some(config) = self.node_mut(id).map(|node| node.config.clone()) else {
                return;
            };
            let Some(schema) = self.schema_at(id, sx) else {
                return;
            };
            let schema_name = schema.name.clone();
            let name = schema
                .folders
                .iter()
                .find(|folder| folder.kind == kind)
                .and_then(|folder| match &folder.items {
                    LoadState::Loaded(items) => items.get(ix).map(|item| item.name.clone()),
                    _ => None,
                });
            if let Some(name) = name {
                cx.emit(SidebarEvent::DefinitionRequested {
                    connection_id: id,
                    config,
                    schema: schema_name,
                    name,
                    kind,
                });
            }
        } else {
            let Some(config) = self.node_mut(id).map(|node| node.config.clone()) else {
                return;
            };
            let Some(schema) = self.schema_at(id, sx) else {
                return;
            };
            let schema_name = schema.name.clone();
            let table = schema
                .folders
                .iter()
                .find(|folder| folder.kind == kind)
                .and_then(|folder| match &folder.items {
                    LoadState::Loaded(items) => items.get(ix).map(|item| item.name.clone()),
                    _ => None,
                });
            if let Some(table) = table {
                cx.emit(SidebarEvent::TableSelected {
                    connection_id: id,
                    config,
                    schema: schema_name,
                    table,
                });
            }
        }
        cx.notify();
    }

    /// `sx` şemasının Tables klasöründeki `ix` sıradaki tablo.
    fn table_at(&mut self, id: usize, sx: usize, ix: usize) -> Option<&mut ItemNode> {
        let folder = self
            .schema_at(id, sx)?
            .folders
            .iter_mut()
            .find(|folder| folder.kind == ObjectKind::Table)?;
        match &mut folder.items {
            LoadState::Loaded(items) => items.get_mut(ix),
            _ => None,
        }
    }

    /// Tabloyu adıyla bulur: arka plan yüklemesi bittiğinde liste değişmiş olabilir.
    fn table_mut(&mut self, id: usize, schema: &str, table: &str) -> Option<&mut ItemNode> {
        match &mut self.folder_mut(id, schema, ObjectKind::Table)?.items {
            LoadState::Loaded(items) => items.iter_mut().find(|item| item.name == table),
            _ => None,
        }
    }

    /// Tablonun yapısını aç/kapat; ilk açılışta yükle.
    fn toggle_table(&mut self, id: usize, sx: usize, ix: usize, cx: &mut Context<Self>) {
        let Some(schema) = self.schema_at(id, sx).map(|schema| schema.name.clone()) else {
            return;
        };
        let Some(item) = self.table_at(id, sx, ix) else {
            return;
        };
        item.expanded = !item.expanded;
        if item.expanded && item.details.needs_load() {
            let table = item.name.clone();
            self.load_details(id, schema, table, cx);
        }
        cx.notify();
    }

    fn toggle_section(
        &mut self,
        id: usize,
        sx: usize,
        ix: usize,
        section: TableSection,
        cx: &mut Context<Self>,
    ) {
        if let Some(item) = self.table_at(id, sx, ix) {
            if let Some(position) = item.open_sections.iter().position(|open| *open == section) {
                item.open_sections.remove(position);
            } else {
                item.open_sections.push(section);
            }
        }
        cx.notify();
    }

    // ---- Yükleme ----

    fn load_details(&mut self, id: usize, schema: String, table: String, cx: &mut Context<Self>) {
        let Some(node) = self.node_mut(id) else {
            return;
        };
        let config = node.config.clone();
        let pool = Pool::global(cx);
        let (query_schema, query_table) = (schema.clone(), table.clone());
        let (update_schema, update_table) = (schema.clone(), table.clone());
        let task = cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    pool.run(id, &config, |driver| {
                        driver.describe_table(&query_schema, &query_table)
                    })
                })
                .await;
            this.update(cx, |this, cx| {
                if let Some(item) = this.table_mut(id, &update_schema, &update_table) {
                    item.details = match result {
                        Ok(details) => LoadState::Loaded(details),
                        Err(error) => LoadState::Failed(error.to_string()),
                    };
                }
                cx.notify();
            })
            .ok();
        });
        if let Some(item) = self.table_mut(id, &schema, &table) {
            item.details = LoadState::Loading;
            item.load_task = Some(task);
        }
    }

    fn load_schemas(&mut self, id: usize, cx: &mut Context<Self>) {
        let Some(node) = self.node_mut(id) else {
            return;
        };
        let config = node.config.clone();
        let pool = Pool::global(cx);
        let task = cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    pool.run(id, &config, |driver| {
                        let schemas = driver.list_schemas()?;
                        let kinds = driver.object_kinds();
                        // Gecikmeyi ölç: bağlantı açıkken tek bir küçük sorgunun süresi.
                        let started = std::time::Instant::now();
                        let latency = driver
                            .execute("SELECT 1", 1)
                            .ok()
                            .map(|_| started.elapsed());
                        Ok((schemas, latency, kinds))
                    })
                })
                .await;
            this.update(cx, |this, cx| {
                // Beklerken bağlantı silinmiş olabilir: id ile ara.
                // Yenilemeden sonra yeniden açılacak klasörler.
                let mut reopen = Vec::new();
                if let Some(node) = this.node_mut(id) {
                    let restore = node.restore.take();
                    node.schemas = match result {
                        Ok((names, latency, kinds)) => {
                            node.latency = latency;
                            let mut schemas: Vec<SchemaNode> = names
                                .into_iter()
                                .map(|name| SchemaNode::new(name, &kinds))
                                .collect();
                            // Tek şema varsa (SQLite'ta genelde `main`) kullanıcı bir tık daha
                            // atmasın: kendiliğinden açık gelsin.
                            if let [only] = schemas.as_mut_slice() {
                                only.expanded = true;
                            }
                            for (name, expanded, open) in restore.into_iter().flatten() {
                                if let Some(schema) = schemas.iter_mut().find(|s| s.name == name) {
                                    schema.expanded |= expanded;
                                    for folder in &mut schema.folders {
                                        if open.contains(&folder.kind) {
                                            folder.expanded = true;
                                            reopen.push((name.clone(), folder.kind));
                                        }
                                    }
                                }
                            }
                            LoadState::Loaded(schemas)
                        }
                        Err(error) => LoadState::Failed(error.to_string()),
                    };
                }
                for (schema, kind) in reopen {
                    this.load_folder(id, schema, kind, cx);
                }
                this.load_for_search(cx);
                cx.notify();
            })
            .ok();
        });
        if let Some(node) = self.node_mut(id) {
            node.schemas = LoadState::Loading;
            node.load_task = Some(task);
        }
    }

    fn load_folder(&mut self, id: usize, schema: String, kind: ObjectKind, cx: &mut Context<Self>) {
        let Some(node) = self.node_mut(id) else {
            return;
        };
        let config = node.config.clone();
        let pool = Pool::global(cx);
        // İki kopya: biri arka planda sorguya, biri sonucu yerine yazarken aramaya.
        // `schema`'nın kendisi bu fonksiyonun sonunda klasörü bulmak için lazım.
        let schema_for_query = schema.clone();
        let schema_for_update = schema.clone();
        let task = cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    pool.run(id, &config, |driver| {
                        driver.list_objects(&schema_for_query, kind)
                    })
                })
                .await;
            this.update(cx, |this, cx| {
                // Beklerken bağlantı silinmiş olabilir: id ve şema adıyla ara.
                if let Some(folder) = this.folder_mut(id, &schema_for_update, kind) {
                    folder.items = match result {
                        Ok(names) => {
                            LoadState::Loaded(names.into_iter().map(ItemNode::new).collect())
                        }
                        Err(error) => LoadState::Failed(error.to_string()),
                    };
                }
                cx.notify();
            })
            .ok();
        });
        if let Some(folder) = self.folder_mut(id, &schema, kind) {
            folder.items = LoadState::Loading;
            folder.load_task = Some(task);
        }
    }

    // ---- Bağlantı ekle / düzenle / sil ----

    fn save(&self) {
        let configs: Vec<ConnectionConfig> =
            self.nodes.iter().map(|node| node.config.clone()).collect();
        if let Err(error) = storage::save_connections(&configs) {
            log::error!("bağlantılar kaydedilemedi: {error}");
        }
    }

    /// Yeni bir bağlantıyı listenin sonuna ekler ve diske kaydeder.
    /// Tüm bağlantılar (karşılama ekranı için).
    pub fn connections(&self) -> Vec<(usize, ConnectionConfig)> {
        self.nodes
            .iter()
            .map(|node| (node.id, node.config.clone()))
            .collect()
    }

    /// Ağaçta açılmış (şemaları yüklenmiş) bağlantılar.
    pub fn is_open(&self, id: usize) -> bool {
        self.nodes
            .iter()
            .any(|node| node.id == id && matches!(node.schemas, LoadState::Loaded(_)))
    }

    /// Kalıcı kimliğiyle bir bağlantı (açık sekmeleri geri yüklerken).
    pub fn connection_by_uid(&self, uid: &str) -> Option<(usize, ConnectionConfig)> {
        self.nodes
            .iter()
            .find(|node| node.config.uid == uid)
            .map(|node| (node.id, node.config.clone()))
    }

    /// ⌘T için bağlantı: ağaçta seçili olanın bağlantısı, yoksa ilk bağlantı.
    pub fn current_connection(&self) -> Option<(usize, ConnectionConfig)> {
        let selected = self.selected.as_ref().map(|key| match key {
            TreeKey::Connection(id)
            | TreeKey::Schema(id, _)
            | TreeKey::Folder(id, _, _)
            | TreeKey::Item(id, _, _, _) => *id,
        });
        selected
            .and_then(|id| self.nodes.iter().find(|node| node.id == id))
            .or(self.nodes.first())
            .map(|node| (node.id, node.config.clone()))
    }

    pub fn add_connection(&mut self, mut config: ConnectionConfig, cx: &mut Context<Self>) {
        if config.uid.is_empty() {
            config.uid = uuid::Uuid::new_v4().to_string();
        }
        let id = self.next_id;
        self.next_id += 1;
        self.nodes.push(ConnectionNode::new(id, config));
        self.save();
        cx.notify();
    }

    /// Var olan bir bağlantının ayarlarını değiştirir. Klasörler eski ayara göre yüklendiği
    /// için sıfırlanır; bağlantı kapanır, açılınca yeniden yüklenir.
    pub fn update_connection(
        &mut self,
        id: usize,
        mut config: ConnectionConfig,
        cx: &mut Context<Self>,
    ) {
        let Some(node) = self.node_mut(id) else {
            return;
        };
        // Düzenleme formu kimliği bilmez: eskisini koru (geçmiş ve sekmeler bağlı kalsın).
        config.uid = node.config.uid.clone();
        *node = ConnectionNode::new(id, config);
        // Açık bağlantı eski ayarlarla kurulmuştu: kapat, bir sonraki işlem yenisini açar.
        Pool::global(cx).forget(id);
        self.save();
        cx.notify();
    }

    fn confirm_remove(&mut self, id: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(node) = self.nodes.iter().find(|node| node.id == id) else {
            return;
        };
        let message = format!("\"{}\" bağlantısı silinsin mi?", node.config.name);

        let answer = window.prompt(
            PromptLevel::Warning,
            &message,
            Some("Yalnızca bağlantı kaydı silinir, veritabanının kendisine dokunulmaz."),
            &[PromptButton::ok("Sil"), PromptButton::cancel("Vazgeç")],
            cx,
        );

        cx.spawn(async move |this, cx| {
            if matches!(answer.await, Ok(0)) {
                this.update(cx, |this, cx| this.remove_connection(id, cx))
                    .ok();
            }
        })
        .detach();
    }

    fn remove_connection(&mut self, id: usize, cx: &mut Context<Self>) {
        Pool::global(cx).forget(id);
        // Bağlantının Keychain'deki şifresi de gitsin; arkada sahipsiz kayıt kalmasın.
        if let Some(secret_id) = self
            .nodes
            .iter()
            .find(|node| node.id == id)
            .and_then(|node| node.config.secret_id.clone())
        {
            crate::secrets::delete_password(&secret_id);
        }
        self.nodes.retain(|node| node.id != id);
        self.selected = None;
        self.save();
        cx.emit(SidebarEvent::ConnectionRemoved { id });
        cx.notify();
    }

    // ---- Çizim ----

    /// Ağacı düz bir satır listesine çevirir: yalnızca açık olan dalların çocukları eklenir.
    fn render_rows(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let mut rows = Vec::new();
        let search = self.search_text(cx);

        for node in &self.nodes {
            let id = node.id;
            rows.push(
                tree_row(
                    format!("c{id}"),
                    0,
                    Some(node.expanded),
                    (icon::for_kind(&node.config.kind), theme::icon_database()),
                    format!("{} ({})", node.config.name, node.config.kind),
                    self.selected == Some(TreeKey::Connection(id)),
                    Some(Box::new(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.click_connection(id, cx)
                    }))),
                )
                .when_some(
                    crate::badge::connection_badge(&node.config),
                    |row, badge| row.child(badge),
                )
                // Gecikme rozeti: "<1 ms", "12 ms"... (yeşil hızlı, sarı orta, kırmızı yavaş).
                .when_some(node.latency, |row, latency| {
                    let ms = latency.as_secs_f64() * 1000.;
                    let (text, color) = match ms {
                        ms if ms < 1. => ("<1 ms".to_string(), theme::success()),
                        ms if ms < 50. => (format!("{ms:.0} ms"), theme::success()),
                        ms if ms < 200. => (format!("{ms:.0} ms"), theme::accent()),
                        ms => (format!("{ms:.0} ms"), theme::danger()),
                    };
                    row.child(div().flex_1()).child(
                        div()
                            .flex_shrink_0()
                            .text_xs()
                            .text_color(color)
                            .opacity(0.8)
                            .child(text),
                    )
                })
                // Tek tık seçer, çift tık açar/kapatır.
                .on_click(cx.listener(move |this, event: &ClickEvent, _window, cx| {
                    if event.click_count() >= 2 {
                        this.click_connection(id, cx);
                    } else {
                        this.selected = Some(TreeKey::Connection(id));
                        cx.notify();
                    }
                }))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, event: &MouseDownEvent, _window, cx| {
                        this.context_menu = Some(ContextMenu {
                            node_id: id,
                            position: event.position,
                        });
                        cx.notify();
                    }),
                )
                .into_any_element(),
            );
            if !node.expanded {
                continue;
            }

            let schemas = match &node.schemas {
                LoadState::NotLoaded => continue,
                LoadState::Loading => {
                    rows.push(message_row(1, "Bağlanılıyor...", false));
                    continue;
                }
                LoadState::Failed(error) => {
                    rows.push(message_row(1, error, true));
                    continue;
                }
                LoadState::Loaded(schemas) => schemas,
            };
            let before = rows.len();
            for (sx, schema) in schemas.iter().enumerate() {
                self.render_schema(id, sx, schema, search.as_deref(), &mut rows, cx);
            }
            if search.is_some() && rows.len() == before {
                rows.push(message_row(1, "Eşleşen nesne yok", false));
            }
        }
        rows
    }

    /// Açılmış bir tablonun altındaki Columns / Indexes / Foreign Keys bölümleri.
    fn render_table_details(
        &self,
        id: usize,
        sx: usize,
        ix: usize,
        item: &ItemNode,
        rows: &mut Vec<AnyElement>,
        cx: &Context<Self>,
    ) {
        let details = match &item.details {
            LoadState::NotLoaded => return,
            LoadState::Loading => {
                rows.push(message_row(4, "Yükleniyor...", false));
                return;
            }
            LoadState::Failed(error) => {
                rows.push(message_row(4, error, true));
                return;
            }
            LoadState::Loaded(details) => details,
        };

        for section in TableSection::ALL {
            // Her bölümün satırları: (ikon, ad, ayrıntı).
            let entries: Vec<((&'static str, Rgba), String, String)> = match section {
                TableSection::Columns => details
                    .columns
                    .iter()
                    .map(|column| {
                        let icon = if column.primary_key {
                            (icon::INDEX, theme::accent())
                        } else {
                            (icon::COLUMN, theme::icon_table())
                        };
                        let mut detail = column.data_type.clone();
                        if !column.nullable && !column.primary_key {
                            detail.push_str(", not null");
                        }
                        if let Some(default) = &column.default {
                            detail.push_str(&format!(" = {default}"));
                        }
                        (icon, column.name.clone(), detail)
                    })
                    .collect(),
                TableSection::Indexes => details
                    .indexes
                    .iter()
                    .map(|index| {
                        let detail = if index.unique {
                            format!("({}) unique", index.columns)
                        } else {
                            format!("({})", index.columns)
                        };
                        (
                            (icon::INDEX, theme::icon_index()),
                            index.name.clone(),
                            detail,
                        )
                    })
                    .collect(),
                TableSection::ForeignKeys => details
                    .foreign_keys
                    .iter()
                    .map(|key| {
                        (
                            (icon::LINK, theme::icon_view()),
                            key.name.clone(),
                            format!("{} → {}", key.columns, key.references),
                        )
                    })
                    .collect(),
                TableSection::Constraints => details
                    .constraints
                    .iter()
                    .map(|constraint| {
                        (
                            (icon::INDEX, theme::accent()),
                            constraint.name.clone(),
                            format!("{} {}", constraint.kind, constraint.definition),
                        )
                    })
                    .collect(),
            };
            let open = item.open_sections.contains(&section);
            rows.push(
                tree_row(
                    format!("t{id}-{sx}-{ix}-{section:?}"),
                    4,
                    Some(open),
                    (icon::FOLDER, theme::icon_folder()),
                    format!("{} ({})", section.label(), entries.len()),
                    false,
                    Some(Box::new(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.toggle_section(id, sx, ix, section, cx)
                    }))),
                )
                .on_click(cx.listener(move |this, event: &ClickEvent, _window, cx| {
                    if event.click_count() >= 2 {
                        this.toggle_section(id, sx, ix, section, cx)
                    }
                }))
                .into_any_element(),
            );
            if !open {
                continue;
            }
            if entries.is_empty() {
                rows.push(message_row(5, "(boş)", false));
            }
            for (ex, (icon, name, detail)) in entries.into_iter().enumerate() {
                rows.push(detail_row(
                    format!("e{id}-{sx}-{ix}-{section:?}-{ex}"),
                    5,
                    icon,
                    name,
                    detail,
                ));
            }
        }
    }

    fn render_schema(
        &self,
        id: usize,
        sx: usize,
        schema: &SchemaNode,
        search: Option<&str>,
        rows: &mut Vec<AnyElement>,
        cx: &Context<Self>,
    ) {
        // Aramada: eşleşen nesnesi olan klasörler (ve onların şeması) açık görünür, gerisi gizli.
        let matches = |folder: &FolderNode| -> Vec<usize> {
            match (&folder.items, search) {
                (LoadState::Loaded(items), Some(needle)) => items
                    .iter()
                    .enumerate()
                    .filter(|(_, item)| item.name.to_lowercase().contains(needle))
                    .map(|(ix, _)| ix)
                    .collect(),
                _ => Vec::new(),
            }
        };
        if search.is_some()
            && schema
                .folders
                .iter()
                .all(|folder| matches(folder).is_empty())
        {
            return;
        }
        let schema_open = schema.expanded || search.is_some();
        rows.push(
            tree_row(
                format!("s{id}-{sx}"),
                1,
                Some(schema_open),
                (icon::SCHEMA, theme::icon_schema()),
                schema.name.clone(),
                self.selected == Some(TreeKey::Schema(id, sx)),
                Some(Box::new(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.click_schema(id, sx, cx)
                }))),
            )
            .on_click(cx.listener(move |this, event: &ClickEvent, _window, cx| {
                if event.click_count() >= 2 {
                    this.click_schema(id, sx, cx);
                } else {
                    this.selected = Some(TreeKey::Schema(id, sx));
                    cx.notify();
                }
            }))
            .into_any_element(),
        );
        if !schema_open {
            return;
        }

        for folder in &schema.folders {
            let kind = folder.kind;
            let found = matches(folder);
            if search.is_some() && found.is_empty() {
                continue;
            }
            let folder_open = folder.expanded || search.is_some();
            let label = match &folder.items {
                LoadState::Loaded(items) if search.is_some() => {
                    format!("{} ({}/{})", kind.label(), found.len(), items.len())
                }
                LoadState::Loaded(items) => format!("{} ({})", kind.label(), items.len()),
                _ => kind.label().to_string(),
            };
            rows.push(
                tree_row(
                    format!("f{id}-{sx}-{kind:?}"),
                    2,
                    Some(folder_open),
                    (icon::FOLDER, theme::icon_folder()),
                    label,
                    self.selected == Some(TreeKey::Folder(id, sx, kind)),
                    Some(Box::new(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.click_folder(id, sx, kind, cx)
                    }))),
                )
                .on_click(cx.listener(move |this, event: &ClickEvent, _window, cx| {
                    if event.click_count() >= 2 {
                        this.click_folder(id, sx, kind, cx);
                    } else {
                        this.selected = Some(TreeKey::Folder(id, sx, kind));
                        cx.notify();
                    }
                }))
                .into_any_element(),
            );
            if !folder_open {
                continue;
            }

            match &folder.items {
                LoadState::NotLoaded => {}
                LoadState::Loading => rows.push(message_row(3, "Yükleniyor...", false)),
                LoadState::Failed(error) => rows.push(message_row(3, error, true)),
                LoadState::Loaded(items) if items.is_empty() => {
                    rows.push(message_row(3, "(boş)", false))
                }
                LoadState::Loaded(items) => {
                    for (ix, item) in items.iter().enumerate() {
                        if search.is_some() && !found.contains(&ix) {
                            continue;
                        }
                        let is_table = kind == ObjectKind::Table;
                        rows.push(
                            tree_row(
                                format!("i{id}-{sx}-{kind:?}-{ix}"),
                                3,
                                is_table.then_some(item.expanded),
                                item_icon(kind),
                                item.name.clone(),
                                self.selected == Some(TreeKey::Item(id, sx, kind, ix)),
                                // Tablonun yapısı (sütunlar...) yalnızca okla açılır.
                                is_table.then(|| {
                                    Box::new(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                        this.toggle_table(id, sx, ix, cx)
                                    }))
                                        as Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>
                                }),
                            )
                            // Tek tık seçer; çift tık açar (tablo/görünüm: veri, diğerleri: tanım).
                            .on_click(cx.listener(move |this, event: &ClickEvent, _window, cx| {
                                this.selected = Some(TreeKey::Item(id, sx, kind, ix));
                                if event.click_count() >= 2 {
                                    this.click_item(id, sx, kind, ix, cx);
                                }
                                cx.notify();
                            }))
                            .into_any_element(),
                        );
                        if is_table && item.expanded {
                            self.render_table_details(id, sx, ix, item, rows, cx);
                        }
                    }
                }
            }
        }
    }
}

impl Render for Sidebar {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(theme::bg_panel())
            .border_color(theme::line())
            .border_r_1()
            .child(
                div()
                    .h(px(36.))
                    .flex_shrink_0()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .pl_3()
                    .pr_2()
                    .text_color(theme::text_muted())
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(div().flex_1().child("Bağlantılar"))
                    .child(
                        div()
                            .id("refresh-tree")
                            .size(px(22.))
                            .tooltip(crate::tooltip::text_tooltip("Bağlantıyı yenile"))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_md()
                            .cursor_pointer()
                            .hover(|style| style.bg(theme::hover()))
                            .child(
                                svg()
                                    .path(icon::REFRESH)
                                    .size(px(13.))
                                    .text_color(theme::text_muted()),
                            )
                            .on_click(
                                cx.listener(|this, _event, _window, cx| this.refresh_selected(cx)),
                            ),
                    )
                    .child(
                        div()
                            .id("add-connection")
                            .size(px(22.))
                            .tooltip(crate::tooltip::text_tooltip("Yeni bağlantı (⌘N)"))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_md()
                            .cursor_pointer()
                            .text_color(theme::text_muted())
                            .hover(|style| style.bg(theme::hover()).text_color(theme::text()))
                            .child("+")
                            .on_click(cx.listener(|_this, _event, _window, cx| {
                                cx.emit(SidebarEvent::AddConnectionRequested);
                            })),
                    ),
            )
            .child(
                div()
                    .px_2()
                    .pb_2()
                    .flex_shrink_0()
                    .child(self.search.clone()),
            )
            // Satırlar ayrı bir kapta: başlık sabit kalır, ağaç uzarsa yalnızca bu kısım kayar.
            .child(
                div()
                    .id("sidebar-tree")
                    .flex_1()
                    .px_1()
                    .pb_2()
                    .overflow_y_scroll()
                    .restrict_scroll_to_axis()
                    .children(self.render_rows(cx)),
            )
            // En altta, bağlantılardan ayrı: uygulamanın genel ayarları.
            .child(
                div()
                    .flex_shrink_0()
                    .p_1()
                    .border_t_1()
                    .border_color(theme::line())
                    .child(
                        div()
                            .id("open-settings")
                            .h(px(28.))
                            .px_2()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .rounded_md()
                            .cursor_pointer()
                            .text_color(theme::text_muted())
                            .hover(|style| style.bg(theme::hover()).text_color(theme::text()))
                            .child(
                                svg()
                                    .path(icon::SETTINGS)
                                    .size(px(14.))
                                    .text_color(theme::text_faint()),
                            )
                            .child(div().flex_1().child("Ayarlar"))
                            .child(div().text_xs().text_color(theme::text_faint()).child("⌘,"))
                            .on_click(cx.listener(|_this, _event, _window, cx| {
                                cx.emit(SidebarEvent::SettingsRequested)
                            })),
                    ),
            )
            .when_some(
                self.context_menu
                    .as_ref()
                    .map(|menu| (menu.node_id, menu.position)),
                |sidebar, (node_id, position)| {
                    // `deferred`: diğer her şeyden SONRA, en üstte çizilir.
                    // `anchored`: farenin olduğu noktaya yerleşir, pencereden taşmaz.
                    sidebar.child(
                        deferred(
                            anchored()
                                .position(position)
                                .snap_to_window()
                                .child(render_context_menu(node_id, cx)),
                        )
                        .with_priority(1),
                    )
                },
            )
    }
}

/// Her seviyede bu kadar içeri girer.
const INDENT: f32 = 14.;

/// Ağacın tek bir satırı. `expanded`: `Some(açık mı)` ise ok gösterir, `None` ise
/// yaprak satırdır (ok yerine boşluk, hizalama bozulmasın diye).
/// `toggle`: oka tıklanınca çağrılır (açar/kapatır). Satırın kendisine tek tık yalnızca
/// seçer; bunu çağıran taraf `on_click` ile ekler.
fn tree_row(
    id: String,
    depth: usize,
    expanded: Option<bool>,
    (icon_path, icon_color): (&'static str, Rgba),
    label: String,
    selected: bool,
    toggle: Option<Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>>,
) -> Stateful<Div> {
    let chevron = match expanded {
        Some(true) => Some(icon::CHEVRON_DOWN),
        Some(false) => Some(icon::CHEVRON_RIGHT),
        None => None,
    };
    div()
        .id(gpui::SharedString::from(id.clone()))
        .flex()
        .flex_row()
        .items_center()
        .gap_1p5()
        .h(px(26.))
        .rounded_md()
        .pl(px(6. + depth as f32 * INDENT))
        .pr_2()
        .cursor_pointer()
        .when(selected, |row| row.bg(theme::selection()))
        .when(!selected, |row| row.hover(|style| style.bg(theme::hover())))
        // Ok yoksa (yaprak satır) aynı genişlikte boş bir kutu: ikonlar hizalı kalsın.
        // Ok kendi tıklamasını alır ve satıra iletmez (açma/kapama ile seçme ayrı).
        .child(
            div()
                .id(gpui::SharedString::from(format!("{id}-toggle")))
                .size(px(16.))
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_center()
                .rounded_sm()
                .when_some(chevron, |slot, path| {
                    slot.hover(|style| style.bg(theme::line_strong())).child(
                        svg()
                            .path(path)
                            .size(px(12.))
                            .text_color(theme::text_muted()),
                    )
                })
                .when_some(toggle, |slot, toggle| {
                    slot.on_click(move |event, window, cx| {
                        cx.stop_propagation();
                        toggle(event, window, cx);
                    })
                }),
        )
        .child(
            svg()
                .path(icon_path)
                .size(px(14.))
                .flex_shrink_0()
                .text_color(icon_color),
        )
        // Uzun adlar kesilir; tamamı ipucunda.
        .when(label.chars().count() > 28, |row| {
            row.tooltip(crate::tooltip::text_tooltip(label.clone()))
        })
        .child(div().truncate().child(label))
}

/// Tıklanmayan, ayrıntılı bir yaprak satır: solda ad, yanında soluk renkte ayrıntı
/// (sütun tipi, index sütunları...).
fn detail_row(
    id: impl Into<ElementId>,
    depth: usize,
    (icon_path, icon_color): (&'static str, Rgba),
    label: String,
    detail: String,
) -> AnyElement {
    div()
        .id(id)
        .flex()
        .flex_row()
        .items_center()
        .gap_1p5()
        .h(px(24.))
        .rounded_md()
        // 16 px'lik boş ok kutusu yerine doğrudan girinti: hizalama tree_row ile aynı.
        .pl(px(6. + depth as f32 * INDENT + 16. + 6.))
        .pr_2()
        .hover(|style| style.bg(theme::hover()))
        .child(
            svg()
                .path(icon_path)
                .size(px(13.))
                .flex_shrink_0()
                .text_color(icon_color),
        )
        .child(div().flex_shrink_0().child(label))
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_xs()
                .text_color(theme::text_faint())
                .child(detail),
        )
        .into_any_element()
}

/// Bir klasörün içindeki nesnelerin ikonu ve rengi.
fn item_icon(kind: ObjectKind) -> (&'static str, Rgba) {
    match kind {
        ObjectKind::Table => (icon::TABLE, theme::icon_table()),
        ObjectKind::View => (icon::VIEW, theme::icon_view()),
        ObjectKind::Index => (icon::INDEX, theme::icon_index()),
        ObjectKind::Trigger => (icon::TRIGGER, theme::icon_trigger()),
        ObjectKind::Sequence => (icon::INDEX, theme::syntax_number()),
        ObjectKind::Function => (icon::QUERY, theme::syntax_keyword()),
        ObjectKind::DataType => (icon::COLUMN, theme::icon_schema()),
    }
}

/// Tıklanamayan bilgi satırı: "Yükleniyor...", hata mesajı, "(boş)".
fn message_row(depth: usize, text: &str, is_error: bool) -> AnyElement {
    div()
        // 22 = ok kutusu (16) + boşluk (6); ikonun bulunduğu yerden başlar.
        .pl(px(6. + depth as f32 * INDENT + 22.))
        .pr_2()
        .py(px(4.))
        .text_xs()
        .text_color(if is_error {
            theme::danger()
        } else {
            theme::text_faint()
        })
        .child(text.to_string())
        .into_any_element()
}

fn render_context_menu(node_id: usize, cx: &Context<Sidebar>) -> Stateful<Div> {
    div()
        .id("connection-menu")
        .min_w(px(170.))
        .p_1()
        .bg(theme::bg_raised())
        .border_1()
        .border_color(theme::line_strong())
        .rounded_lg()
        .shadow_lg()
        // Menünün dışına tıklanınca kapan.
        .on_mouse_down_out(cx.listener(|this, _event, _window, cx| {
            this.context_menu = None;
            cx.notify();
        }))
        .child(
            menu_item("menu-query", "Yeni SQL editörü", false).on_click(cx.listener(
                move |this, _event, _window, cx| {
                    this.context_menu = None;
                    if let Some(node) = this.nodes.iter().find(|node| node.id == node_id) {
                        cx.emit(SidebarEvent::QueryEditorRequested {
                            id: node.id,
                            config: node.config.clone(),
                        });
                    }
                    cx.notify();
                },
            )),
        )
        .child(
            menu_item("menu-refresh", "Yenile", false).on_click(cx.listener(
                move |this, _event, _window, cx| {
                    this.context_menu = None;
                    this.refresh_connection(node_id, cx);
                },
            )),
        )
        .child(
            menu_item("menu-edit", "Düzenle", false).on_click(cx.listener(
                move |this, _event, _window, cx| {
                    this.context_menu = None;
                    if let Some(node) = this.nodes.iter().find(|node| node.id == node_id) {
                        cx.emit(SidebarEvent::EditConnectionRequested {
                            id: node.id,
                            config: node.config.clone(),
                        });
                    }
                    cx.notify();
                },
            )),
        )
        .child(menu_item("menu-delete", "Sil", true).on_click(cx.listener(
            move |this, _event, window, cx| {
                this.context_menu = None;
                this.confirm_remove(node_id, window, cx);
                cx.notify();
            },
        )))
}

fn menu_item(id: &'static str, label: &'static str, danger: bool) -> Stateful<Div> {
    div()
        .id(id)
        .px_2()
        .h(px(26.))
        .flex()
        .items_center()
        .rounded_md()
        .cursor_pointer()
        .when(danger, |item| item.text_color(theme::danger()))
        .hover(|style| style.bg(theme::hover()))
        .child(label)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(name: &str, expanded: bool) -> ItemNode {
        ItemNode {
            expanded,
            details: LoadState::Loaded(TableDetails::default()),
            ..ItemNode::new(name.to_string())
        }
    }

    #[test]
    fn merge_keeps_open_branches() {
        let mut main = SchemaNode::new("main".into(), &[ObjectKind::Table, ObjectKind::View]);
        main.expanded = true;
        main.folders[0].expanded = true;
        main.folders[0].items = LoadState::Loaded(vec![
            table("acik", true),
            table("kapali", false),
            table("silinen", true),
        ]);
        let fresh = Structure {
            schemas: vec!["ek".into(), "main".into()],
            kinds: vec![ObjectKind::Table],
            folders: vec![(
                "main".into(),
                ObjectKind::Table,
                vec!["aaa".into(), "acik".into(), "kapali".into()],
            )],
            ..Default::default()
        };
        let merged = merge_schemas(vec![main], fresh);
        assert_eq!(merged[0].name, "ek");
        assert!(merged[1].expanded && merged[1].folders[0].expanded);
        let items = merged[1].items(ObjectKind::Table).unwrap();
        let names: Vec<&str> = items.iter().map(|item| item.name.as_str()).collect();
        assert_eq!(names, ["aaa", "acik", "kapali"]);
        assert!(items[1].expanded && matches!(items[1].details, LoadState::Loaded(_)));
        assert!(items[2].details.needs_load());
        // Hiç açılmamış klasöre dokunulmaz.
        assert!(merged[1].items(ObjectKind::View).is_none());
    }
}
