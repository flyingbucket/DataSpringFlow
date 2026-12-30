use crate::backend::{BackendResult, DatasetBackend};
use crate::core::DataSetBusyStatus;
use serde::{Deserialize, Serialize};

pub struct RemoteBackend {}

impl RemoteBackend {
    pub fn reachable(&self) -> bool {
        false
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RemoteConfig {}
impl DatasetBackend for RemoteBackend {
    fn get_metadata(&self, _id: &str) -> BackendResult<crate::core::MetaData> {
        Err(super::unsupported())
    }

    fn mark_status(&self, _id: &str, _status: DataSetBusyStatus) -> BackendResult<()> {
        Err(super::unsupported())
    }
    fn save_metadata(&self, _metadata: &crate::core::MetaData) -> BackendResult<()> {
        Err(super::unsupported())
    }

    fn check_is_referenced(&self, _target_id: &str) -> BackendResult<Vec<String>> {
        Err(super::unsupported())
    }

    fn list_all_metadata(&self) -> BackendResult<Vec<crate::core::MetaData>> {
        Err(super::unsupported())
    }

    fn delete_metadata(&self, _id: &str) -> BackendResult<()> {
        Err(super::unsupported())
    }
}
