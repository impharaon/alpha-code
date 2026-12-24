//! Where a document that cannot be used is kept before something else takes its place.

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use codepuppy_contracts::primitives::MutationFailure;
use codepuppy_contracts::storage::{Confidentiality, StorageFailure};

use crate::io::{WriteHardening, classify, write_durable};

/// Middle part of a kept copy's name: `<document stem>.corrupt-<seq>.bak`.
const INFIX: &str = ".corrupt-";
const SUFFIX: &str = ".bak";

/// The kept copies of one document, in the backups folder of its data root.
#[derive(Clone, Debug)]
pub(crate) struct Quarantine {
    backups: PathBuf,
    prefix: String,
}

impl Quarantine {
    pub(crate) fn new(backups: &Path, document: &Path) -> Self {
        let stem = document.file_stem().and_then(|stem| stem.to_str()).unwrap_or_default();
        Self { backups: backups.to_path_buf(), prefix: format!("{stem}{INFIX}") }
    }

    /// The copies in sequence order.
    pub(crate) fn copies(&self) -> Result<Vec<PathBuf>, StorageFailure> {
        let mut copies = self.copies_with_seq()?;
        copies.sort_by_key(|(seq, _)| *seq);
        Ok(copies.into_iter().map(|(_, path)| path).collect())
    }

    fn copies_with_seq(&self) -> Result<Vec<(u64, PathBuf)>, StorageFailure> {
        let entries = match fs::read_dir(&self.backups) {
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(classify(&error)),
            Ok(entries) => entries,
        };
        let mut copies = Vec::new();
        for entry in entries {
            let entry = entry.map_err(|error| classify(&error))?;
            let name = entry.file_name();
            let seq = name
                .to_str()
                .and_then(|name| name.strip_prefix(self.prefix.as_str()))
                .and_then(|rest| rest.strip_suffix(SUFFIX))
                .and_then(|digits| digits.parse::<u64>().ok());
            if let Some(seq) = seq {
                copies.push((seq, entry.path()));
            }
        }
        Ok(copies)
    }

    /// Writes `raw` durably and owner-only as the next copy. Only a confirmed one lets the caller
    /// replace the document; an unconfirmed one refuses, so the original bytes are never the only
    /// casualty.
    pub(crate) fn keep(&self, raw: &[u8], hardening: &dyn WriteHardening) -> Result<(), StorageFailure> {
        let last = self.copies_with_seq()?.iter().map(|(seq, _)| *seq).max();
        let next = last.map_or(Some(1), |last| last.checked_add(1)).ok_or(StorageFailure::Other)?;
        let path = self.backups.join(format!("{}{next}{SUFFIX}", self.prefix));
        match write_durable(&path, raw, Confidentiality::OwnerOnly, hardening) {
            Ok(()) => Ok(()),
            Err(MutationFailure::Definite { error }) => Err(error),
            Err(MutationFailure::Ambiguous { .. }) => Err(StorageFailure::Other),
        }
    }
}
