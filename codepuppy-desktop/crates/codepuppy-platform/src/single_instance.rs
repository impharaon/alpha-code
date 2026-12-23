//! One process per data root.

use serde::{Deserialize, Serialize};

/// What a later launch asks of the process that runs already.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct HandedLaunch {
    /// The folder it was told to open, as it was named.
    pub workspace: Option<String>,
    /// The links it was opened with, in order.
    pub deep_links: Vec<String>,
}

/// The place of this process as the one of its data root.
#[derive(Debug, Default)]
pub struct RunningInstance;

impl RunningInstance {
    /// The launches that arrived since, in order.
    pub fn take_launches(&self) -> Vec<HandedLaunch> {
        Vec::new()
    }
}

/// What became of a launch.
#[derive(Debug)]
pub enum InstanceClaim {
    /// No other process runs on the data root.
    First(RunningInstance),
    /// The process that runs on it took the launch.
    HandedOver,
    /// One runs on it and does not answer.
    Unanswered,
}
