//! Chunked integrity verification (AC-10).
//!
//! Bytes arrive in order, chunk by chunk. Each chunk is checked against its recorded digest when
//! the source records one, the running length against the declared size and the hard ceiling, and
//! the whole content against the final digest. Any deviation is a mismatch: the caller discards
//! what it received and shows nothing. A source without any recorded digest is reported as
//! unverified, never as verified.

use codepuppy_contracts::primitives::{Sha256Digest, Sha256Hasher};

use crate::DomainError;

/// Largest byte resource a preview reads (the cloud artifact ceiling).
pub const MAX_PREVIEW_BYTES: u64 = 100 * 1024 * 1024;

/// What the source records about the bytes it serves.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExpectedIntegrity {
    /// Declared size in bytes.
    pub total_bytes: Option<u64>,
    /// Digest of the whole content.
    pub final_digest: Option<Sha256Digest>,
    /// Digest of each chunk, in order; empty when the source records none.
    pub chunk_digests: Vec<Sha256Digest>,
}

impl ExpectedIntegrity {
    /// True when the bytes can be proven to be the recorded ones.
    pub fn is_recorded(&self) -> bool {
        self.final_digest.is_some() || !self.chunk_digests.is_empty()
    }
}

/// Whether shown content was proven against a recorded digest.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum IntegrityStatus {
    Verified,
    /// The source records no digest; the content is shown but not claimed as verified.
    Unverified,
}

/// How much of a resource has arrived.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ChunkProgress {
    pub received_bytes: u64,
    pub total_bytes: Option<u64>,
    pub chunks: u32,
}

impl ChunkProgress {
    /// Whole percent received, when the size is declared.
    pub fn percent(&self) -> Option<u8> {
        let total = self.total_bytes?;
        if total == 0 {
            return Some(100);
        }
        let percent = self.received_bytes.saturating_mul(100) / total;
        Some(u8::try_from(percent.min(100)).unwrap_or(100))
    }
}

/// Content whose bytes passed every recorded check.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct VerifiedContent {
    /// Digest of exactly the bytes received.
    pub digest: Sha256Digest,
    pub byte_len: u64,
    pub status: IntegrityStatus,
    /// Whole-file filesystem revision stamp captured from the open file handle, when available.
    pub file_revision: Option<Sha256Digest>,
}

/// Streaming verifier of one read.
#[derive(Clone, Debug)]
pub struct IntegrityVerifier {
    expected: ExpectedIntegrity,
    ceiling: u64,
    hasher: Sha256Hasher,
    progress: ChunkProgress,
}

impl IntegrityVerifier {
    /// A verifier that accepts at most `ceiling` bytes (never more than [`MAX_PREVIEW_BYTES`]).
    pub fn new(expected: ExpectedIntegrity, ceiling: u64) -> Result<Self, DomainError> {
        let ceiling = ceiling.min(MAX_PREVIEW_BYTES);
        if expected.total_bytes.is_some_and(|total| total > ceiling) {
            return Err(DomainError::TooLarge);
        }
        let progress = ChunkProgress { total_bytes: expected.total_bytes, ..ChunkProgress::default() };
        Ok(Self { expected, ceiling, hasher: Sha256Hasher::new(), progress })
    }

    pub const fn progress(&self) -> ChunkProgress {
        self.progress
    }

    /// Accepts chunk `index`, which must be the next one.
    pub fn accept(&mut self, index: u32, bytes: &[u8]) -> Result<(), DomainError> {
        if index != self.progress.chunks {
            return Err(DomainError::IntegrityMismatch);
        }
        let length = u64::try_from(bytes.len()).map_err(|_| DomainError::TooLarge)?;
        let received = self.progress.received_bytes.checked_add(length).ok_or(DomainError::TooLarge)?;
        if received > self.ceiling {
            return Err(DomainError::TooLarge);
        }
        if self.expected.total_bytes.is_some_and(|total| received > total) {
            return Err(DomainError::IntegrityMismatch);
        }
        if !self.expected.chunk_digests.is_empty() {
            let recorded = usize::try_from(index).ok().and_then(|slot| self.expected.chunk_digests.get(slot));
            if recorded != Some(&Sha256Digest::hash_bytes(bytes)) {
                return Err(DomainError::IntegrityMismatch);
            }
        }
        self.hasher.update(bytes);
        self.progress.received_bytes = received;
        self.progress.chunks = self.progress.chunks.saturating_add(1);
        Ok(())
    }

    /// Ends the read; the content is accepted only when it matches everything recorded.
    pub fn finish(self) -> Result<VerifiedContent, DomainError> {
        let Self { expected, hasher, progress, .. } = self;
        if expected.total_bytes.is_some_and(|total| total != progress.received_bytes) {
            return Err(DomainError::IntegrityMismatch);
        }
        if !expected.chunk_digests.is_empty()
            && usize::try_from(progress.chunks).ok() != Some(expected.chunk_digests.len())
        {
            return Err(DomainError::IntegrityMismatch);
        }
        let digest = hasher.finalize();
        if expected.final_digest.is_some_and(|recorded| recorded != digest) {
            return Err(DomainError::IntegrityMismatch);
        }
        let status = if expected.is_recorded() { IntegrityStatus::Verified } else { IntegrityStatus::Unverified };
        Ok(VerifiedContent { digest, byte_len: progress.received_bytes, status, file_revision: None })
    }
}
