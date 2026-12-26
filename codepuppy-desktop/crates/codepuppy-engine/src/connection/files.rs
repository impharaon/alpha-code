//! The files of a folder, by their name.

use codepuppy_contracts::entities::CanonicalDirectory;

use super::EngineConnectionHandle;
use super::history::{EngineReadError, at, read_list};
use crate::client::EngineRequest;
use crate::session_shapes::text;

/// How many files a search brings.
const FILES_FOUND: &str = "20";

impl EngineConnectionHandle {
    /// The files of `directory` whose path fits `query`, the best first, by their paths in it. Folders are not
    /// among them.
    pub fn files_named(&self, directory: &CanonicalDirectory, query: &str) -> Result<Vec<String>, EngineReadError> {
        let folder = self.directories().to_engine(directory).map_err(|_| EngineReadError::Refused)?;
        let find = EngineRequest::get(&["api", "fs", "find"]).query("query", query).query("type", "file");
        let found = read_list(self, &at(find.query("limit", FILES_FOUND), Some(&folder)))?;
        Ok(found.iter().filter_map(|entry| Some(text(entry, "path")?.to_owned())).collect())
    }
}
