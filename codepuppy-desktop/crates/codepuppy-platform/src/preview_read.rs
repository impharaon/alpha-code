//! Bounded, cancellable background preview reads over real workspace files.
//!
//! Containment is checked on the background thread (never on the UI frame) against the attached
//! canonical root: internal symlinks inside the root stay readable, while replacing the root
//! itself with a symlink to another folder or linking outside the root is refused. Unrecorded
//! text previews pass an explicit `limit` and stop reading as soon as that excerpt is filled.

use std::fs::File;
use std::io::{ErrorKind, Read};
use std::path::Path;

use codepuppy_preview::{
    CancellationToken, MAX_PREVIEW_BYTES, PreviewReadError, PreviewReadPort, ReadGrant, ReadLimit, ReadPart,
};

use crate::filesystem::DEFAULT_PREVIEW_CHUNK_BYTES;
use crate::fs_identity::{
    ContainmentError, canonical_path, open_contained_file, resolve_contained_file, stat_revision,
};

/// Reads granted workspace files in chunks, supporting early cancellation and bounded text excerpts.
#[derive(Clone, Copy, Debug)]
pub struct PlatformPreviewReader {
    chunk_bytes: usize,
    ceiling: u64,
}

impl Default for PlatformPreviewReader {
    fn default() -> Self {
        Self::new(DEFAULT_PREVIEW_CHUNK_BYTES)
    }
}

impl PlatformPreviewReader {
    /// A reader delivering `chunk_bytes` per chunk (at least one byte) up to [`MAX_PREVIEW_BYTES`].
    pub const fn new(chunk_bytes: usize) -> Self {
        Self { chunk_bytes: if chunk_bytes == 0 { 1 } else { chunk_bytes }, ceiling: MAX_PREVIEW_BYTES }
    }

    /// Lowers the largest file this reader opens when no excerpt limit is given; never above [`MAX_PREVIEW_BYTES`].
    pub const fn with_ceiling(mut self, ceiling: u64) -> Self {
        self.ceiling = if ceiling < MAX_PREVIEW_BYTES { ceiling } else { MAX_PREVIEW_BYTES };
        self
    }

    pub const fn ceiling(&self) -> u64 {
        self.ceiling
    }

    /// Reads `file`, which is open at `path`, through `reads` and names the version of it that was read. What was
    /// written to meanwhile is none: it may be of two.
    fn read_open(
        &self,
        path: &Path,
        file: &File,
        mut reads: impl Read,
        limit: Option<u64>,
        cancel: &CancellationToken,
    ) -> Result<Option<ReadPart>, PreviewReadError> {
        let version = || stat_revision(path, &file.metadata().ok()?).ok();
        let before = version();
        let part = self.read_loop(&mut reads, limit, cancel)?;
        let file_revision = before.filter(|before| version().as_ref() == Some(before));
        Ok(part.map(|part| ReadPart { file_revision, ..part }))
    }

    fn read_loop(
        &self,
        file: &mut impl Read,
        limit: Option<u64>,
        cancel: &CancellationToken,
    ) -> Result<Option<ReadPart>, PreviewReadError> {
        let mut chunks = Vec::new();
        let mut total: u64 = 0;
        loop {
            if cancel.is_cancelled() {
                return Ok(None);
            }
            if let Some(max) = limit
                && total >= max
            {
                let mut probe = [0_u8; 1];
                loop {
                    if cancel.is_cancelled() {
                        return Ok(None);
                    }
                    match file.read(&mut probe) {
                        Ok(0) => return Ok(Some(ReadPart { chunks, more: false, ..ReadPart::default() })),
                        Ok(_) => return Ok(Some(ReadPart { chunks, more: true, ..ReadPart::default() })),
                        Err(error) if error.kind() == ErrorKind::Interrupted => {}
                        Err(error) => return Err(unread(error)),
                    }
                }
            }
            let want = match limit {
                Some(max) => usize::try_from(max.saturating_sub(total)).unwrap_or(usize::MAX).min(self.chunk_bytes),
                None => self.chunk_bytes,
            };
            let mut chunk = vec![0_u8; want];
            let mut filled = 0;
            while filled < chunk.len() {
                if cancel.is_cancelled() {
                    return Ok(None);
                }
                match file.read(&mut chunk[filled..]) {
                    Ok(0) => break,
                    Ok(read) => filled += read,
                    Err(error) if error.kind() == ErrorKind::Interrupted => {}
                    Err(error) => return Err(unread(error)),
                }
            }
            if filled == 0 {
                return Ok(Some(ReadPart { chunks, more: false, ..ReadPart::default() }));
            }
            total = total.saturating_add(filled as u64);
            if limit.is_none() && total > self.ceiling {
                return Err(PreviewReadError::TooLarge);
            }
            chunk.truncate(filled);
            chunks.push(chunk);
        }
    }
}

fn unread(error: std::io::Error) -> PreviewReadError {
    ContainmentError::from(error).into()
}

impl PreviewReadPort for PlatformPreviewReader {
    fn read_chunks(&self, grant: &ReadGrant) -> Result<Vec<Vec<u8>>, PreviewReadError> {
        self.read_bounded(grant, ReadLimit::Whole, &CancellationToken::new())?
            .map(|part| part.chunks)
            .ok_or(PreviewReadError::Io)
    }

    fn read_bounded(
        &self,
        grant: &ReadGrant,
        limit: ReadLimit,
        cancel: &CancellationToken,
    ) -> Result<Option<ReadPart>, PreviewReadError> {
        if cancel.is_cancelled() {
            return Ok(None);
        }
        // Only a workspace file carries a location; any other grant names no root to read below.
        let location = grant.location.as_ref().ok_or(PreviewReadError::NotContained)?;
        let root = Path::new(location.root.as_str());
        let authorised = Path::new(&location.real_path);
        let relative = authorised.strip_prefix(root).map_err(|_| PreviewReadError::NotContained)?;
        // The authorised root was a real path. If it now leads elsewhere (e.g. replaced by a symlink
        // to another folder), containment in that other directory proves nothing.
        if canonical_path(root).map_err(unread)? != root {
            return Err(PreviewReadError::NotContained);
        }
        let contained = resolve_contained_file(root, relative)?;
        if contained.root != root {
            return Err(PreviewReadError::NotContained);
        }
        let resolved_name = contained.file.file_name().map(|name| name.to_string_lossy().into_owned());
        let effective_limit = match resolved_name.as_deref() {
            Some(name) => match limit.for_name(name) {
                Some(max) => max,
                None => {
                    return Ok(Some(ReadPart { chunks: Vec::new(), more: false, resolved_name, file_revision: None }));
                }
            },
            None => match limit {
                ReadLimit::Whole => None,
                ReadLimit::AtMost(max) => Some(max),
                ReadLimit::ByResolvedName { .. } => return Ok(Some(ReadPart::default())),
            },
        };
        if effective_limit.is_none() && contained.bytes > self.ceiling {
            return Err(PreviewReadError::TooLarge);
        }
        if cancel.is_cancelled() {
            return Ok(None);
        }
        let (file, opened) = open_contained_file(&contained)?;
        if effective_limit.is_none() && opened.len() > self.ceiling {
            return Err(PreviewReadError::TooLarge);
        }
        let part = self.read_open(&contained.file, &file, &file, effective_limit, cancel)?;
        Ok(part.map(|part| ReadPart { resolved_name, ..part }))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::io::Write;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    use codepuppy_contracts::entities::{
        AccountEpoch, CanonicalDirectory, EngineGeneration, PreviewResourceRef, WorkspaceId,
    };
    use codepuppy_contracts::primitives::EpochFence;
    use codepuppy_preview::ResolvedLocation;

    use super::*;

    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(1);
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!("cp-preview-read-{name}-{}-{id}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(canonical_path(&dir).unwrap())
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn grant(root: &Path, relative: &str) -> ReadGrant {
        let canonical_root = CanonicalDirectory::new(root.to_string_lossy().into_owned()).unwrap();
        let workspace_id = WorkspaceId::new("ws_preview_read").unwrap();
        ReadGrant {
            resource: PreviewResourceRef::WorkspaceFile {
                workspace_id: workspace_id.clone(),
                relative_path: relative.to_owned(),
            },
            fence: EpochFence {
                account_epoch: AccountEpoch::new(1),
                engine_generation: EngineGeneration::new(1),
                workspace_id: Some(workspace_id),
            },
            location: Some(ResolvedLocation {
                root: canonical_root,
                real_path: root.join(relative).to_string_lossy().into_owned(),
            }),
        }
    }

    #[test]
    fn bounded_read_stops_at_excerpt_limit_even_above_ceiling_and_respects_cancellation() {
        let scratch = Scratch::new("bounded");
        let big = scratch.0.join("big.txt");
        std::fs::write(&big, vec![b'a'; 10_000]).unwrap();
        let reader = PlatformPreviewReader::new(256).with_ceiling(4_096);
        let read_grant = grant(&scratch.0, "big.txt");

        assert_eq!(reader.read_chunks(&read_grant), Err(PreviewReadError::TooLarge));
        let part =
            reader.read_bounded(&read_grant, ReadLimit::AtMost(1_024), &CancellationToken::new()).unwrap().unwrap();
        let bytes: usize = part.chunks.iter().map(Vec::len).sum();
        assert_eq!((bytes, part.more), (1_024, true));
        assert_eq!(part.resolved_name.as_deref(), Some("big.txt"));
        assert!(part.file_revision.is_some());

        let exact = scratch.0.join("exact.txt");
        std::fs::write(&exact, vec![b'b'; 1_024]).unwrap();
        let exact_part = reader
            .read_bounded(&grant(&scratch.0, "exact.txt"), ReadLimit::AtMost(1_024), &CancellationToken::new())
            .unwrap()
            .unwrap();
        assert_eq!((exact_part.chunks.iter().map(Vec::len).sum::<usize>(), exact_part.more), (1_024, false));

        let cancelled = CancellationToken::new();
        cancelled.cancel();
        assert_eq!(reader.read_bounded(&read_grant, ReadLimit::AtMost(1_024), &cancelled).unwrap(), None);
    }

    /// The page says "Saved" of a part by the version it was read with: what is written while it is read has none.
    #[test]
    fn a_file_that_is_written_to_while_it_is_read_has_no_version() {
        struct Reads<'a> {
            file: &'a File,
            /// What another program does once the first piece was read.
            meanwhile: Option<&'a dyn Fn()>,
        }

        impl Read for Reads<'_> {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                let read = self.file.read(buf)?;
                self.meanwhile.take().inspect(|act| act());
                Ok(read)
            }
        }

        let scratch = Scratch::new("written-to");
        let path = scratch.0.join("big.txt");
        std::fs::write(&path, "mine mine mine").unwrap();
        // Whatever step the clock of the volume has, a write is later than this.
        File::options().write(true).open(&path).unwrap().set_modified(std::time::UNIX_EPOCH).unwrap();
        let read = |meanwhile: Option<&dyn Fn()>| {
            let (file, reader) = (File::open(&path).unwrap(), PlatformPreviewReader::new(5));
            let reads = Reads { file: &file, meanwhile };
            let part = reader.read_open(&path, &file, reads, Some(10), &CancellationToken::new()).unwrap().unwrap();
            (String::from_utf8(part.chunks.concat()).unwrap(), part.file_revision)
        };
        let (text, version) = read(None);
        assert_eq!((text.as_str(), version.is_some()), ("mine mine ", true));
        // In place and as long as before: only the time tells.
        let theirs = || File::options().write(true).open(&path).unwrap().write_all(b"them them them").unwrap();
        assert_eq!(read(Some(&theirs)), (String::from("mine them "), None));
    }

    #[cfg(unix)]
    #[test]
    fn internal_symlinks_open_while_root_swap_and_escape_links_are_refused() {
        let folder_a = Scratch::new("root-a");
        let folder_b = Scratch::new("root-b");
        std::fs::write(folder_a.0.join("note.txt"), b"from A").unwrap();
        std::fs::write(folder_b.0.join("note.txt"), b"from B").unwrap();
        std::os::unix::fs::symlink("note.txt", folder_a.0.join("inside.txt")).unwrap();
        std::os::unix::fs::symlink(folder_b.0.join("note.txt"), folder_a.0.join("escape.txt")).unwrap();

        let reader = PlatformPreviewReader::default();
        let inside = reader.read_chunks(&grant(&folder_a.0, "inside.txt")).unwrap();
        assert_eq!(inside.concat(), b"from A");
        assert_eq!(reader.read_chunks(&grant(&folder_a.0, "escape.txt")), Err(PreviewReadError::NotContained));

        // Replace folder A with a symlink to folder B: the grant still names A's canonical path.
        let archived = folder_a.0.with_extension("moved");
        std::fs::rename(&folder_a.0, &archived).unwrap();
        std::os::unix::fs::symlink(&folder_b.0, &folder_a.0).unwrap();
        let swapped = reader.read_chunks(&grant(&folder_a.0, "note.txt"));
        std::fs::remove_file(&folder_a.0).unwrap();
        std::fs::rename(&archived, &folder_a.0).unwrap();
        assert_eq!(swapped, Err(PreviewReadError::NotContained));
    }

    #[test]
    fn cancelling_mid_read_stops_between_chunks_and_mid_chunk() {
        struct CancellingFile {
            file: std::fs::File,
            max_per_read: usize,
            cancel_after: usize,
            reads: usize,
            cancel: CancellationToken,
        }

        impl Read for CancellingFile {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                self.reads += 1;
                let cap = buf.len().min(self.max_per_read);
                let n = self.file.read(&mut buf[..cap])?;
                if self.reads == self.cancel_after {
                    self.cancel.cancel();
                }
                Ok(n)
            }
        }

        let scratch = Scratch::new("mid-cancel");
        let path = scratch.0.join("large.txt");
        std::fs::write(&path, vec![b'z'; 16_384]).unwrap();
        let reader = PlatformPreviewReader::new(256);

        // 1) Cancel right after finishing chunk 1 (between chunks): must stop before chunk 2.
        let cancel = CancellationToken::new();
        let mut between = CancellingFile {
            file: std::fs::File::open(&path).unwrap(),
            max_per_read: 256,
            cancel_after: 1,
            reads: 0,
            cancel: cancel.clone(),
        };
        assert_eq!(reader.read_loop(&mut between, None, &cancel).unwrap(), None);
        assert_eq!(between.reads, 1, "between-chunks cancel must stop without reading chunk 2");

        // 2) Cancel right after a short partial read inside chunk 1 (mid-chunk): must stop before next read.
        let cancel = CancellationToken::new();
        let mut mid_chunk = CancellingFile {
            file: std::fs::File::open(&path).unwrap(),
            max_per_read: 64,
            cancel_after: 1,
            reads: 0,
            cancel: cancel.clone(),
        };
        assert_eq!(reader.read_loop(&mut mid_chunk, None, &cancel).unwrap(), None);
        assert_eq!(mid_chunk.reads, 1, "mid-chunk cancel must stop without completing the chunk");

        // 3) Cancel at exact excerpt limit before probing for trailing bytes: must stop without probing.
        let cancel = CancellationToken::new();
        let mut before_probe = CancellingFile {
            file: std::fs::File::open(&path).unwrap(),
            max_per_read: 256,
            cancel_after: 1,
            reads: 0,
            cancel: cancel.clone(),
        };
        assert_eq!(reader.read_loop(&mut before_probe, Some(256), &cancel).unwrap(), None);
        assert_eq!(before_probe.reads, 1, "cancel at excerpt limit must stop before the trailing probe read");
    }

    #[cfg(unix)]
    #[test]
    fn resolved_name_controls_read_limit_through_symlinks() {
        let scratch = Scratch::new("resolved-limit");
        std::fs::write(scratch.0.join("notes.md"), vec![b'a'; 2_000]).unwrap();
        std::fs::write(scratch.0.join("report.pdf"), vec![b'%'; 2_000]).unwrap();
        std::fs::write(scratch.0.join("opaque"), vec![b'0'; 2_000]).unwrap();
        std::os::unix::fs::symlink("notes.md", scratch.0.join("current")).unwrap();
        std::os::unix::fs::symlink("report.pdf", scratch.0.join("latest")).unwrap();
        std::os::unix::fs::symlink("opaque", scratch.0.join("no_ending")).unwrap();

        let reader = PlatformPreviewReader::new(256);
        let policy = ReadLimit::ByResolvedName { text_excerpt: Some(512) };
        let md =
            reader.read_bounded(&grant(&scratch.0, "current"), policy, &CancellationToken::new()).unwrap().unwrap();
        assert_eq!(md.resolved_name.as_deref(), Some("notes.md"));
        assert_eq!((md.chunks.iter().map(Vec::len).sum::<usize>(), md.more), (512, true));

        let pdf =
            reader.read_bounded(&grant(&scratch.0, "latest"), policy, &CancellationToken::new()).unwrap().unwrap();
        assert_eq!(pdf.resolved_name.as_deref(), Some("report.pdf"));
        assert_eq!((pdf.chunks.iter().map(Vec::len).sum::<usize>(), pdf.more), (2_000, false));

        let unknown =
            reader.read_bounded(&grant(&scratch.0, "no_ending"), policy, &CancellationToken::new()).unwrap().unwrap();
        assert_eq!(unknown.resolved_name.as_deref(), Some("opaque"));
        assert!(unknown.chunks.is_empty() && !unknown.more, "unsupported target reads zero bytes");
    }
}
