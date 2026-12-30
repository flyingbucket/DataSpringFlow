use crate::registry::{Dataset, Registry};
use askama::Template;
use askama_web::WebTemplate;
use dsf_api::{MetaDetailDto, ReferrerDto};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Template, WebTemplate)]
#[template(path = "index.html")]
pub struct IndexView {
    pub registry: Registry,
}

#[derive(Template, WebTemplate)]
#[template(path = "graph.html")]
pub struct GraphView {
    pub datasets_json: String,
    pub dataset_count: usize,
    pub links: usize,
}

// 工作台主视图
#[derive(Template, WebTemplate)]
#[template(path = "workspace.html")]
pub struct DatasetWorkspaceView {
    pub global: bool,
    pub datasets: Vec<Dataset>,
    pub active_id: Option<String>,
}

// 核心详情面板视图（父视图）
#[derive(Template, WebTemplate)]
#[template(path = "components/detailed_panel.html", escape = "html")]
pub struct DetailedPanelView {
    pub global: bool,
    pub allow_full_verify: bool,
    pub description: crate::description::Preview,
    pub detail: MetaDetailDto,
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
