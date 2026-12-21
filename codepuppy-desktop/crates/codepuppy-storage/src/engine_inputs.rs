//! Engine inputs the desktop publishes besides identity and behavior: the current endpoint route
//! word the engine reads by `{file:}` reference, and the imported global instructions directory.

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use codepuppy_contracts::layout::{LayoutKey, ResolvedDataLayout};
use codepuppy_contracts::primitives::MutationFailure;
use codepuppy_contracts::storage::{Confidentiality, RawReadOutcome, StorageFailure};

use crate::io::{WriteHardening, classify, read_raw, write_durable};

/// Suffix of an instruction file the engine reads.
const INSTRUCTION_SUFFIX: &str = ".md";

/// The route the relay probe currently selects.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PublishedRoute {
    Preferred,
    Direct,
}

impl PublishedRoute {
    pub const fn word(self) -> &'static str {
        match self {
            Self::Preferred => "preferred",
            Self::Direct => "direct",
        }
    }
}

/// The endpoint route file and the instructions directory of one data root.
#[derive(Clone)]
pub struct EngineInputFiles {
    route: PathBuf,
    instructions: PathBuf,
    hardening: Arc<dyn WriteHardening>,
}

impl std::fmt::Debug for EngineInputFiles {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EngineInputFiles").field("route", &self.route).finish_non_exhaustive()
    }
}

impl EngineInputFiles {
    pub fn new(layout: &ResolvedDataLayout, hardening: Arc<dyn WriteHardening>) -> Self {
        Self {
            route: layout.path(LayoutKey::EndpointRoute).to_path_buf(),
            instructions: layout.path(LayoutKey::Instructions).to_path_buf(),
            hardening,
        }
    }

    /// The file the engine reads the route from.
    pub fn route_path(&self) -> &Path {
        &self.route
    }

    /// Publishes `route` when it differs from what is stored.
    pub fn publish_route(&self, route: PublishedRoute) -> Result<bool, MutationFailure<StorageFailure>> {
        let word = route.word().as_bytes();
        if let Ok(RawReadOutcome::Bytes(current)) = read_raw(&self.route)
            && current == word
        {
            return Ok(false);
        }
        write_durable(&self.route, word, Confidentiality::Ordinary, self.hardening.as_ref())?;
        Ok(true)
    }

    /// The route the engine reads now, `None` when nothing (or something unknown) is stored.
    pub fn read_route(&self) -> Result<Option<PublishedRoute>, StorageFailure> {
        Ok(match read_raw(&self.route)? {
            RawReadOutcome::Bytes(bytes) if bytes == b"preferred" => Some(PublishedRoute::Preferred),
            RawReadOutcome::Bytes(bytes) if bytes == b"direct" => Some(PublishedRoute::Direct),
            _ => None,
        })
    }

    /// Instruction files the engine reads, sorted by name. A missing directory lists nothing.
    pub fn instruction_files(&self) -> Result<Vec<PathBuf>, StorageFailure> {
        let entries = match fs::read_dir(&self.instructions) {
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(classify(&error)),
            Ok(entries) => entries,
        };
        let mut files = Vec::new();
        for entry in entries {
            let entry = entry.map_err(|error| classify(&error))?;
            let path = entry.path();
            let is_file = entry.file_type().map_err(|error| classify(&error))?.is_file();
            if is_file
                && path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.ends_with(INSTRUCTION_SUFFIX))
            {
                files.push(path);
            }
        }
        files.sort();
        Ok(files)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::test_support::root;

    #[test]
    fn the_route_word_is_published_once_per_change_and_instructions_list_markdown_only() {
        let (root, layout, hardening) = root("engine-inputs");
        let files = EngineInputFiles::new(&layout, hardening);
        assert_eq!(files.read_route(), Ok(None));
        assert_eq!(files.instruction_files(), Ok(Vec::new()));
        assert_eq!(files.publish_route(PublishedRoute::Preferred), Ok(true));
        assert_eq!(files.publish_route(PublishedRoute::Preferred), Ok(false));
        assert_eq!(files.publish_route(PublishedRoute::Direct), Ok(true));
        assert_eq!(files.read_route(), Ok(Some(PublishedRoute::Direct)));
        assert_eq!(fs::read(files.route_path()).unwrap(), b"direct");
        let dir = root.0.join("state").join("engine").join("instructions");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("b.md"), b"b").unwrap();
        fs::write(dir.join("a.md"), b"a").unwrap();
        fs::write(dir.join("notes.txt"), b"x").unwrap();
        assert_eq!(files.instruction_files().unwrap(), [dir.join("a.md"), dir.join("b.md")]);
    }
}
