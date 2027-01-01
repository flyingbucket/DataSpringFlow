use crate::registry::{Dataset, Find, Registry};
use askama::Template;
use askama_web::WebTemplate;
use dsf_api::{MetaDetailDto, ReferrerDto};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub(crate) use crate::web_wrapper::assets;

/// Datasets shown per request on the overview and in the workspace sidebar.
pub const LIST_PAGE: usize = 60;

/// One page of datasets, as overview cards or as sidebar entries.
#[derive(Template, WebTemplate)]
#[template(path = "components/dataset_list.html")]
pub struct DatasetList {
    pub items: Vec<Dataset>,
    pub total: usize,
    pub next: Option<usize>,
    pub sidebar: bool,
    pub active_id: Option<String>,
}
impl DatasetList {
    /// `text` lets a search look through descriptions and extra metadata.
    pub fn new(registry: &Registry, find: &Find, text: Option<&crate::search::Snapshot>) -> Self {
        let (items, total) = registry.page(find, LIST_PAGE, text);
        let end = find.offset + items.len();
        Self {
            items,
            total,
            next: (end < total).then_some(end),
            sidebar: find.sidebar,
            active_id: find.first.clone(),
        }
    }
}

#[derive(Template, WebTemplate)]
#[template(path = "index.html")]
pub struct IndexView {
    pub registry: std::sync::Arc<Registry>,
    pub list: DatasetList,
    /// Datasets held now, for the mark in the navigation. Every page has it.
    pub held: usize,
}
impl IndexView {
    pub fn new(registry: impl Into<std::sync::Arc<Registry>>) -> Self {
        let registry = registry.into();
        let list = DatasetList::new(&registry, &Find::default(), None);
        let held = registry.held();
        Self {
            registry,
            list,
            held,
        }
    }
}

#[derive(Template, WebTemplate)]
#[template(path = "graph.html")]
pub struct GraphView {
    pub held: usize,
    pub dataset_count: usize,
    pub links: usize,
    /// Nodes one graph shows at most.
    pub limit: usize,
}

// 工作台主视图
#[derive(Template, WebTemplate)]
#[template(path = "workspace.html")]
pub struct DatasetWorkspaceView {
    pub held: usize,
    pub dataset_count: usize,
    pub list: DatasetList,
    /// The dataset the address names, already rendered.
    pub panel: Option<DetailedPanelView>,
    /// Shown in its place when the dataset could not be shown.
    pub problem: Option<&'static str>,
}

// 核心详情面板视图（父视图）
#[derive(Template, WebTemplate)]
#[template(path = "components/detailed_panel.html", escape = "html")]
pub struct DetailedPanelView {
    pub global: bool,
    pub allow_full_verify: bool,
    pub description: crate::description::Preview,
    pub detail: MetaDetailDto,
    /// `None` when they could not be looked up.
    pub referrers: Option<ReferrersView>,
    /// The recorded lineage as JSON for the page script, which asks the
    /// server for it only when this is missing or after a verification.
    pub lineage: Option<String>,
}

// 详细基本元数据视图
#[derive(Template, WebTemplate)]
#[template(path = "components/detailed_meta.html", escape = "html")]
pub struct DetailedMetaView {
    pub detail: MetaDetailDto,
}
// 下游引用列表局部视图
#[derive(Template, WebTemplate)]
#[template(path = "components/referrer.html")]
pub struct ReferrersView {
    pub warning: Option<&'static str>,
    pub referrers: Vec<ReferrerDto>,
}

/// A hold this old is pointed out: a process that stopped without releasing
/// its dataset leaves the mark behind, and nothing clears it.
pub const LONG_HELD_SECS: i64 = 12 * 60 * 60;

pub struct Active {
    pub dataset: Dataset,
    pub long: bool,
}

/// What is running now: one row per dataset an operation holds.
#[derive(Template, WebTemplate)]
#[template(path = "components/activity_rows.html")]
pub struct ActivityRows {
    pub items: Vec<Active>,
}
impl ActivityRows {
    /// `now` is in Unix seconds, like the start of a hold.
    pub fn new(registry: &Registry, now: i64) -> Self {
        let items = registry
            .active()
            .into_iter()
            .map(|dataset| Active {
                long: dataset
                    .busy_since
                    .is_some_and(|since| now - since > LONG_HELD_SECS),
                dataset,
            })
            .collect();
        Self { items }
    }
}

#[derive(Template, WebTemplate)]
#[template(path = "activity.html")]
pub struct ActivityView {
    pub held: usize,
    pub rows: ActivityRows,
}
