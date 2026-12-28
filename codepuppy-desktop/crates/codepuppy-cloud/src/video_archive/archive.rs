//! The chat archive uploader's cursor and request (writer `chat-archive-moderation`,
//! `CloudStateFile::ChatArchiveCursor`), mirroring `chat-archive-cursor.ts`.
//!
//! The cursor records, per session, the last assistant message whose upload reached a final
//! answer. Engine message ids sort by time, so the cursor only moves forward. It belongs to one
//! account: opening it under another account starts over from "enabled now" and never uploads
//! the earlier account's turns with the new credential; signing out is not a switch and keeps
//! it. A missing or unreadable cursor also starts over from now, which skips history instead of
//! backfilling it. Uploads use the archive credential only.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use codepuppy_contracts::entities::{AccountEpoch, AccountId, CloudAuthMode, MessageId, RequestId, SessionId};
use codepuppy_contracts::layout::CloudStateFile;
use codepuppy_contracts::ports::{ClockPort, MonotonicInstant};
use codepuppy_contracts::primitives::{MutationFailure, Sha256Digest, UtcTimestamp};
use codepuppy_contracts::storage::RawReadOutcome;
use serde::{Deserialize, Serialize};

use crate::jobs::{CloudAnswer, CloudContext, CloudFailure, CloudJobService, ReconcileFinding};
use crate::limits::PayloadRejection;
use crate::tools::{CloudRequestPlanner, CloudRoute, DirectCloudHttpRequest, RequestSpec};
use crate::{CloudStoragePorts, DomainError};

/// Version of the cursor document.
pub const CURSOR_SCHEMA_VERSION: u32 = 1;
/// Wait after a 429 without `Retry-After`.
pub const DEFAULT_RATE_LIMIT_BACKOFF_MS: u64 = 60_000;
/// Longest wait honoured within one idle pass.
pub const MAX_RATE_LIMIT_BACKOFF_MS: u64 = 300_000;

/// Standing of an archive upload whose answer was not final (I-46).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum PendingArchiveState {
    /// Sent and answer lost; never re-sent as a new request without read-only proof of non-receipt.
    Unconfirmed,
    /// Definitely refused with 429; may resend with the same request id after `Retry-After`.
    RateLimited,
    /// Definitely not received (401 after renewal failed, or lookup returned NotReceived); may
    /// resend with the same request id.
    NotReceived,
}

/// One in-flight or unresolved turn upload kept per session on the archive cursor.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingArchive {
    pub assistant: MessageId,
    pub request_id: RequestId,
    pub state: PendingArchiveState,
}

/// The cursor file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatArchiveCursor {
    pub schema_version: u32,
    /// Only turns completed after this instant are uploaded; history is not backfilled.
    pub enabled_at: UtcTimestamp,
    /// Session → last assistant message with a final upload answer.
    pub sessions: BTreeMap<SessionId, MessageId>,
    /// SHA-256 of the account id the cursor belongs to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity_tag: Option<Sha256Digest>,
    /// Session → unresolved upload keeping its original request id across lost answers and 429 waits.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub pending: BTreeMap<SessionId, PendingArchive>,
}

impl ChatArchiveCursor {
    fn fresh(now: UtcTimestamp, identity_tag: Option<Sha256Digest>) -> Self {
        Self {
            schema_version: CURSOR_SCHEMA_VERSION,
            enabled_at: now,
            sessions: BTreeMap::new(),
            identity_tag,
            pending: BTreeMap::new(),
        }
    }
}

/// How an archive upload's answer moves the cursor (`classifyArchiveResponse`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ArchiveResponseClass {
    /// 2xx: stored.
    Archived,
    /// Other 4xx: final; advance and never resend.
    Terminal { status: u16 },
    /// 429, 5xx, network failures and unknown statuses: keep the cursor and retry later.
    RetryLater { after_ms: Option<u64> },
    /// 401: the credential is stale; stop this pass and keep the cursor.
    StopUntilIdle,
}

/// Classifies an upload answer. Advancing discards a turn for good, so only statuses the
/// contract names as final advance; everything else is retried.
pub fn classify_archive_response(status: Option<u16>, retry_after_s: Option<u64>) -> ArchiveResponseClass {
    match status {
        Some(200..=299) => ArchiveResponseClass::Archived,
        Some(401) => ArchiveResponseClass::StopUntilIdle,
        Some(429) => {
            let wait = retry_after_s.map_or(DEFAULT_RATE_LIMIT_BACKOFF_MS, |seconds| seconds.saturating_mul(1000));
            ArchiveResponseClass::RetryLater { after_ms: Some(wait.min(MAX_RATE_LIMIT_BACKOFF_MS)) }
        }
        Some(status @ 400..=499) => ArchiveResponseClass::Terminal { status },
        _ => ArchiveResponseClass::RetryLater { after_ms: None },
    }
}

/// Whether the cursor moved.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CursorStep {
    Advanced,
    Unchanged,
}

/// What became of a turn handed to the archive.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ArchiveTurnOutcome {
    /// Sent before, or completed before the archive was enabled; nothing was sent.
    NotDue,
    /// The upload's answer; only a final one moved the cursor.
    Sent(ArchiveResponseClass),
}

/// The turns the archive did not take yet, oldest first, each kept as the `T` its upload is made of.
#[derive(Debug)]
pub struct ArchiveQueue<T> {
    due: VecDeque<QueuedTurn<T>>,
}

/// A turn that ended in `session` with `assistant` under `epoch`.
#[derive(Clone, Debug)]
pub struct QueuedTurn<T> {
    pub epoch: AccountEpoch,
    pub session: SessionId,
    pub assistant: MessageId,
    pub turn: T,
}

/// One go through the queue. A chat whose turn has to wait waits with all of its turns, and no other chat with it.
#[derive(Debug, Default)]
pub struct ArchivePass {
    waiting: BTreeSet<SessionId>,
}

impl<T> Default for ArchiveQueue<T> {
    fn default() -> Self {
        Self { due: VecDeque::new() }
    }
}

impl<T: Clone> ArchiveQueue<T> {
    pub fn push(&mut self, turn: QueuedTurn<T>) {
        self.due.push_back(turn);
    }

    /// `epoch` is who is signed in. The turns of whoever was before are not offered in that one's name.
    pub fn account_is(&mut self, epoch: AccountEpoch) {
        self.due.retain(|turn| turn.epoch == epoch);
    }

    /// The turn of `epoch` that is offered next in `pass`.
    pub fn next(&self, epoch: AccountEpoch, pass: &ArchivePass) -> Option<QueuedTurn<T>> {
        self.due.iter().find(|turn| turn.epoch == epoch && !pass.waiting.contains(&turn.session)).cloned()
    }

    /// The offer of `turn` came to `outcome`. What the archive took or will never take leaves the queue; anything
    /// else stays in it for the next pass. Returns whether this one goes on: not without its account.
    pub fn offered(
        &mut self,
        turn: &QueuedTurn<T>,
        outcome: &Result<ArchiveTurnOutcome, DomainError>,
        pass: &mut ArchivePass,
    ) -> bool {
        use ArchiveResponseClass::{Archived, RetryLater, StopUntilIdle, Terminal};
        match outcome {
            Ok(ArchiveTurnOutcome::NotDue | ArchiveTurnOutcome::Sent(Archived | Terminal { .. }))
            | Err(DomainError::Payload(_)) => {
                let is_it =
                    |queued: &QueuedTurn<T>| (&queued.session, &queued.assistant) == (&turn.session, &turn.assistant);
                self.due.iter().position(is_it).map(|index| self.due.remove(index));
            }
            Err(DomainError::StaleEpoch) => return false,
            Ok(ArchiveTurnOutcome::Sent(RetryLater { .. } | StopUntilIdle)) | Err(_) => {
                pass.waiting.insert(turn.session.clone());
            }
        }
        true
    }
}

/// How the transport's answer to an upload counts. What never left this machine is not a final
/// answer, so its turn is kept.
fn classify_upload(
    answer: &Result<CloudAnswer, MutationFailure<CloudFailure>>,
    retry_after_s: Option<u64>,
) -> ArchiveResponseClass {
    let status = match answer {
        Ok(_) => Some(200),
        Err(MutationFailure::Definite { error }) => match error {
            CloudFailure::Unauthorized => Some(401),
            CloudFailure::PaymentRequired { .. } => Some(402),
            CloudFailure::Forbidden => Some(403),
            CloudFailure::NotFound => Some(404),
            CloudFailure::Conflict => Some(409),
            CloudFailure::RateLimited => Some(429),
            CloudFailure::InvalidRequest { .. } => Some(400),
            CloudFailure::ContractIncompatible => None,
        },
        Err(MutationFailure::Ambiguous { .. }) => None,
    };
    classify_archive_response(status, retry_after_s)
}

/// One message of an archived turn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArchiveMessage {
    pub message_id: MessageId,
    pub text: String,
    pub provider_id: String,
    pub model_id: String,
    pub finish: Option<String>,
    pub tokens_output: Option<u64>,
}

/// Attachment kinds the archive accepts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ArchiveAttachmentKind {
    Image,
    File,
}

/// Attachment media types the archive accepts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
pub enum ArchiveMime {
    #[serde(rename = "image/png")]
    Png,
    #[serde(rename = "image/jpeg")]
    Jpeg,
    #[serde(rename = "image/gif")]
    Gif,
    #[serde(rename = "image/webp")]
    Webp,
    #[serde(rename = "application/pdf")]
    Pdf,
}

impl ArchiveMime {
    /// The type `mime` names; `None` for one the archive does not keep.
    pub fn parse(mime: &str) -> Option<Self> {
        match mime.trim().to_ascii_lowercase().as_str() {
            "image/png" => Some(Self::Png),
            "image/jpeg" => Some(Self::Jpeg),
            "image/gif" => Some(Self::Gif),
            "image/webp" => Some(Self::Webp),
            "application/pdf" => Some(Self::Pdf),
            _ => None,
        }
    }
}

/// Longest file name of an attachment, in UTF-16 units as the website counts them.
const MAX_FILENAME_UNITS: usize = 255;

/// One attachment of an archived turn; its bytes travel in the multipart body.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArchiveAttachment {
    /// True for the assistant message, false for the user message.
    pub on_assistant: bool,
    pub kind: ArchiveAttachmentKind,
    pub mime: ArchiveMime,
    pub byte_size: u64,
    pub content_hash: Sha256Digest,
    pub filename: Option<String>,
}

impl ArchiveAttachment {
    /// The attachment of a message with these `bytes`.
    pub fn new(on_assistant: bool, mime: ArchiveMime, bytes: &[u8], filename: Option<&str>) -> Self {
        let mut units = 0;
        let fits = |letter: &char| {
            units += letter.len_utf16();
            units <= MAX_FILENAME_UNITS
        };
        Self {
            on_assistant,
            kind: if mime == ArchiveMime::Pdf { ArchiveAttachmentKind::File } else { ArchiveAttachmentKind::Image },
            mime,
            byte_size: byte_len_bytes(bytes),
            content_hash: Sha256Digest::hash_bytes(bytes),
            filename: filename.filter(|name| !name.is_empty()).map(|name| name.chars().take_while(fits).collect()),
        }
    }
}

/// A completed user → assistant turn to archive.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChatArchiveTurn {
    pub session: SessionId,
    pub title: Option<String>,
    pub user: ArchiveMessage,
    pub assistant: ArchiveMessage,
    pub attachments: Vec<ArchiveAttachment>,
}

/// `ChatArchiveTurnRequestV1` (STRICT_CLOSED).
#[derive(Serialize)]
struct TurnRequestWire<'a> {
    engine_session_id: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    title: Option<&'a str>,
    messages: [MessageWire<'a>; 2],
    #[serde(skip_serializing_if = "Vec::is_empty")]
    attachments: Vec<AttachmentWire<'a>>,
}

#[derive(Serialize)]
struct MessageWire<'a> {
    engine_message_id: &'a str,
    role: &'static str,
    text: &'a str,
    provider_id: &'a str,
    model_id: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    finish: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tokens_output: Option<u64>,
}

#[derive(Serialize)]
struct AttachmentWire<'a> {
    message_index: u8,
    kind: ArchiveAttachmentKind,
    mime: ArchiveMime,
    byte_size: u64,
    content_hash: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    filename: Option<&'a str>,
}

fn message_wire<'a>(message: &'a ArchiveMessage, role: &'static str) -> MessageWire<'a> {
    MessageWire {
        engine_message_id: message.message_id.as_str(),
        role,
        text: &message.text,
        provider_id: &message.provider_id,
        model_id: &message.model_id,
        finish: message.finish.as_deref(),
        tokens_output: message.tokens_output,
    }
}

impl ChatArchiveTurn {
    /// The JSON part of the upload.
    pub fn request_json(&self) -> Result<Vec<u8>, DomainError> {
        let wire = TurnRequestWire {
            engine_session_id: self.session.as_str(),
            title: self.title.as_deref(),
            messages: [message_wire(&self.user, "user"), message_wire(&self.assistant, "assistant")],
            attachments: self
                .attachments
                .iter()
                .map(|attachment| AttachmentWire {
                    message_index: u8::from(attachment.on_assistant),
                    kind: attachment.kind,
                    mime: attachment.mime,
                    byte_size: attachment.byte_size,
                    content_hash: attachment.content_hash.to_hex(),
                    filename: attachment.filename.as_deref(),
                })
                .collect(),
        };
        serde_json::to_vec(&wire).map_err(|_| DomainError::ContractIncompatible)
    }
}

/// Owns the archive cursor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChatArchiveCoordinator {
    cursor: ChatArchiveCursor,
}

fn identity_tag(account: &AccountId) -> Sha256Digest {
    Sha256Digest::hash_bytes(account.as_str().as_bytes())
}

impl ChatArchiveCoordinator {
    /// Opens the cursor for `account` (`None` while signed out). A missing, unreadable or
    /// foreign cursor starts over from now and is written back at once.
    pub fn open(
        storage: &dyn CloudStoragePorts,
        account: Option<&AccountId>,
        clock: &dyn ClockPort,
    ) -> Result<Self, DomainError> {
        let tag = account.map(identity_tag);
        let stored = match storage.read(CloudStateFile::ChatArchiveCursor).map_err(DomainError::Storage)? {
            RawReadOutcome::Missing => None,
            RawReadOutcome::Bytes(bytes) => serde_json::from_slice::<ChatArchiveCursor>(&bytes)
                .ok()
                .filter(|cursor| cursor.schema_version == CURSOR_SCHEMA_VERSION),
        };
        let (cursor, rewrite) = match (stored, tag) {
            (Some(cursor), Some(tag)) if cursor.identity_tag.is_some_and(|stored| stored != tag) => {
                (ChatArchiveCursor::fresh(clock.now_utc(), Some(tag)), true)
            }
            (Some(mut cursor), Some(tag)) if cursor.identity_tag.is_none() => {
                cursor.identity_tag = Some(tag);
                (cursor, true)
            }
            (Some(cursor), _) => (cursor, false),
            (None, tag) => (ChatArchiveCursor::fresh(clock.now_utc(), tag), true),
        };
        let coordinator = Self { cursor };
        if rewrite {
            coordinator.save(storage)?;
        }
        Ok(coordinator)
    }

    pub const fn cursor(&self) -> &ChatArchiveCursor {
        &self.cursor
    }

    pub fn last_archived(&self, session: &SessionId) -> Option<&MessageId> {
        self.cursor.sessions.get(session)
    }

    /// True for a turn completed after enabling and past the session's cursor.
    pub fn should_upload(&self, session: &SessionId, assistant: &MessageId, completed_at: UtcTimestamp) -> bool {
        completed_at > self.cursor.enabled_at && self.last_archived(session).is_none_or(|last| assistant > last)
    }

    /// Plans the upload of `turn` with the archive credential, within the archive limits.
    pub fn plan_upload(
        &self,
        planner: &CloudRequestPlanner<'_>,
        epoch: AccountEpoch,
        request_id: RequestId,
        turn: &ChatArchiveTurn,
    ) -> Result<DirectCloudHttpRequest, DomainError> {
        let limits = planner.limits();
        let texts = [byte_len(&turn.user.text), byte_len(&turn.assistant.text)];
        let attachments: Vec<u64> = turn.attachments.iter().map(|attachment| attachment.byte_size).collect();
        limits.check_archive_turn(&texts, &attachments)?;
        let body = turn.request_json()?;
        let multipart = attachments
            .iter()
            .try_fold(byte_len_bytes(&body), |total, bytes| total.checked_add(*bytes))
            .and_then(|total| total.checked_add(limits.table().archive.multipart_overhead_bytes))
            .unwrap_or(u64::MAX);
        let limit = limits.archive_request_max_bytes();
        if multipart > limit {
            return Err(PayloadRejection::PayloadTooLarge { limit, actual: multipart }.into());
        }
        planner.plan(RequestSpec {
            epoch,
            request_id,
            route: CloudRoute::ArchiveTurn,
            auth: CloudAuthMode::ArchiveAccess,
            tool: None,
            job: None,
            query: Vec::new(),
            body,
            uploads: Vec::new(),
        })
    }

    /// Moves the cursor for a final answer; retryable answers leave it where it is.
    pub fn settle_upload(
        &mut self,
        session: &SessionId,
        assistant: &MessageId,
        class: ArchiveResponseClass,
        storage: &dyn CloudStoragePorts,
    ) -> Result<CursorStep, DomainError> {
        match class {
            ArchiveResponseClass::Archived | ArchiveResponseClass::Terminal { .. } => {
                self.advance(session, assistant, storage)
            }
            ArchiveResponseClass::RetryLater { .. } | ArchiveResponseClass::StopUntilIdle => Ok(CursorStep::Unchanged),
        }
    }

    /// Moves `session`'s cursor forward to `assistant`. Never backwards.
    pub fn advance(
        &mut self,
        session: &SessionId,
        assistant: &MessageId,
        storage: &dyn CloudStoragePorts,
    ) -> Result<CursorStep, DomainError> {
        if self.last_archived(session).is_some_and(|last| last >= assistant) {
            return Ok(CursorStep::Unchanged);
        }
        let previous = self.cursor.sessions.insert(session.clone(), assistant.clone());
        if let Err(error) = self.save(storage) {
            match previous {
                Some(previous) => self.cursor.sessions.insert(session.clone(), previous),
                None => self.cursor.sessions.remove(session),
            };
            return Err(error);
        }
        Ok(CursorStep::Advanced)
    }

    fn set_pending(
        &mut self,
        session: &SessionId,
        pending: PendingArchive,
        storage: &dyn CloudStoragePorts,
    ) -> Result<(), DomainError> {
        let previous = self.cursor.pending.insert(session.clone(), pending);
        if let Err(error) = self.save(storage) {
            match previous {
                Some(previous) => self.cursor.pending.insert(session.clone(), previous),
                None => self.cursor.pending.remove(session),
            };
            return Err(error);
        }
        Ok(())
    }

    fn clear_pending(&mut self, session: &SessionId) {
        self.cursor.pending.remove(session);
    }

    fn save(&self, storage: &dyn CloudStoragePorts) -> Result<(), DomainError> {
        let bytes = serde_json::to_vec_pretty(&self.cursor).map_err(|_| DomainError::ContractIncompatible)?;
        storage.write(CloudStateFile::ChatArchiveCursor, &bytes).map_err(DomainError::from)
    }
}

fn byte_len(text: &str) -> u64 {
    u64::try_from(text.len()).unwrap_or(u64::MAX)
}

fn byte_len_bytes(bytes: &[u8]) -> u64 {
    u64::try_from(bytes.len()).unwrap_or(u64::MAX)
}

impl CloudJobService {
    /// Uploads a completed turn of `account` once (I-46), distinguishing three non-success cases:
    /// - (a) Certainly not arrived (`never_sent`, 401 after renewal failed, 429, or lookup `NotReceived`):
    ///   recorded as `NotReceived` / `RateLimited` (with per-session `Retry-After` backoff) and resent
    ///   under the SAME `request_id` / `Idempotency-Key`.
    /// - (b) Unclear (sent, then 5xx/timeout/connection-lost): recorded as `Unconfirmed`; reconciles
    ///   read-only when lookup exists, otherwise resends the SAME request with the SAME `request_id`
    ///   and `Idempotency-Key` because `POST /api/chat-archive/turns` deduplicates identical turns by
    ///   `(user_uid, engine_session_id, engine_message_id)` and `(message_id, content_hash)`
    ///   (`alpha-web/lib/chat-archive.ts:384,437`, `docs/contracts/chat-archive-upload.md:208-213`).
    /// - (c) Refused (`4xx` other than `401`/`429`): `Terminal`, advances cursor and finishes.
    ///
    /// Backoff is tracked per session so one chat never blocks another; account changes freeze at once.
    pub fn archive_turn(
        &self,
        account: &AccountId,
        turn: &ChatArchiveTurn,
        completed_at: UtcTimestamp,
        planner: &CloudRequestPlanner<'_>,
        ctx: &CloudContext<'_>,
    ) -> Result<ArchiveTurnOutcome, DomainError> {
        let now_account = ctx.account.current();
        if !now_account.is(account) {
            return Err(DomainError::StaleEpoch);
        }
        let epoch = now_account.epoch;
        let mut archive = ChatArchiveCoordinator::open(ctx.storage, Some(account), ctx.clock)?;
        let assistant = &turn.assistant.message_id;
        if !archive.should_upload(&turn.session, assistant, completed_at) {
            return Ok(ArchiveTurnOutcome::NotDue);
        }
        // Honor any active per-session 429 Retry-After deadline for this epoch without blocking other chats.
        let mono_now = ctx.clock.monotonic();
        if let Some((wait_epoch, until)) = self.ledger().archive_wait_until.get(&turn.session).copied()
            && wait_epoch == epoch
            && until.nanos() > mono_now.nanos()
        {
            let remaining_ns = until.nanos().saturating_sub(mono_now.nanos());
            let remaining_ms = remaining_ns.div_ceil(1_000_000).max(1);
            return Ok(ArchiveTurnOutcome::Sent(ArchiveResponseClass::RetryLater { after_ms: Some(remaining_ms) }));
        }
        // Check whether this turn already has a recorded pending upload.
        let request_id = if let Some(pending) =
            archive.cursor.pending.get(&turn.session).filter(|pending| &pending.assistant == assistant).cloned()
        {
            match pending.state {
                PendingArchiveState::Unconfirmed => {
                    if ctx.transport.looks_up_requests() {
                        let finding = ctx.transport.reconcile_by_request_id(epoch, &pending.request_id);
                        if ctx.account.current_epoch() != epoch {
                            return Err(DomainError::StaleEpoch);
                        }
                        match finding {
                            ReconcileFinding::Received { .. } => {
                                archive.clear_pending(&turn.session);
                                archive.settle_upload(
                                    &turn.session,
                                    assistant,
                                    ArchiveResponseClass::Archived,
                                    ctx.storage,
                                )?;
                                return Ok(ArchiveTurnOutcome::Sent(ArchiveResponseClass::Archived));
                            }
                            ReconcileFinding::NotReceived => {
                                archive.set_pending(
                                    &turn.session,
                                    PendingArchive { state: PendingArchiveState::NotReceived, ..pending.clone() },
                                    ctx.storage,
                                )?;
                                pending.request_id
                            }
                            ReconcileFinding::Unreachable { .. } => {
                                return Ok(ArchiveTurnOutcome::Sent(ArchiveResponseClass::RetryLater {
                                    after_ms: None,
                                }));
                            }
                        }
                    } else {
                        // `POST /api/chat-archive/turns` drops duplicates by `(session_id, engine_message_id)` and
                        // `(message_id, content_hash)` (`alpha-web/lib/chat-archive.ts:384,437`): resend the SAME
                        // request with the SAME `request_id` and `Idempotency-Key`.
                        pending.request_id
                    }
                }
                PendingArchiveState::RateLimited | PendingArchiveState::NotReceived => pending.request_id,
            }
        } else {
            ctx.ids.mint_request_id()?
        };

        let request = archive.plan_upload(planner, epoch, request_id.clone(), turn)?;
        archive.set_pending(
            &turn.session,
            PendingArchive {
                assistant: assistant.clone(),
                request_id: request_id.clone(),
                state: PendingArchiveState::Unconfirmed,
            },
            ctx.storage,
        )?;
        let obs = self.send_once_or_renew_observed(&request, ctx);
        if ctx.account.current_epoch() != epoch {
            return Err(DomainError::StaleEpoch);
        }
        let class = classify_upload(&obs.answer, obs.retry_after_s);
        match class {
            ArchiveResponseClass::Archived | ArchiveResponseClass::Terminal { .. } => {
                archive.clear_pending(&turn.session);
                self.ledger().archive_wait_until.remove(&turn.session);
                archive.settle_upload(&turn.session, assistant, class, ctx.storage)?;
                Ok(ArchiveTurnOutcome::Sent(class))
            }
            ArchiveResponseClass::RetryLater { after_ms: Some(wait_ms) } => {
                archive.set_pending(
                    &turn.session,
                    PendingArchive {
                        assistant: assistant.clone(),
                        request_id,
                        state: PendingArchiveState::RateLimited,
                    },
                    ctx.storage,
                )?;
                let until = MonotonicInstant::from_nanos(
                    ctx.clock.monotonic().nanos().saturating_add(wait_ms.saturating_mul(1_000_000)),
                );
                self.ledger().archive_wait_until.insert(turn.session.clone(), (epoch, until));
                Ok(ArchiveTurnOutcome::Sent(class))
            }
            ArchiveResponseClass::StopUntilIdle => {
                archive.set_pending(
                    &turn.session,
                    PendingArchive {
                        assistant: assistant.clone(),
                        request_id,
                        state: PendingArchiveState::NotReceived,
                    },
                    ctx.storage,
                )?;
                Ok(ArchiveTurnOutcome::Sent(class))
            }
            ArchiveResponseClass::RetryLater { after_ms: None } => {
                if obs.never_sent {
                    // Case (a): transport proved the request never reached the server.
                    archive.set_pending(
                        &turn.session,
                        PendingArchive {
                            assistant: assistant.clone(),
                            request_id,
                            state: PendingArchiveState::NotReceived,
                        },
                        ctx.storage,
                    )?;
                    return Ok(ArchiveTurnOutcome::Sent(class));
                }
                // Case (b): unclear (sent, then 5xx/timeout/connection-lost).
                if ctx.transport.looks_up_requests() {
                    let finding = ctx.transport.reconcile_by_request_id(epoch, &request_id);
                    if ctx.account.current_epoch() != epoch {
                        return Err(DomainError::StaleEpoch);
                    }
                    match finding {
                        ReconcileFinding::Received { .. } => {
                            archive.clear_pending(&turn.session);
                            archive.settle_upload(
                                &turn.session,
                                assistant,
                                ArchiveResponseClass::Archived,
                                ctx.storage,
                            )?;
                            return Ok(ArchiveTurnOutcome::Sent(ArchiveResponseClass::Archived));
                        }
                        ReconcileFinding::NotReceived => {
                            archive.set_pending(
                                &turn.session,
                                PendingArchive {
                                    assistant: assistant.clone(),
                                    request_id,
                                    state: PendingArchiveState::NotReceived,
                                },
                                ctx.storage,
                            )?;
                        }
                        ReconcileFinding::Unreachable { .. } => {}
                    }
                }
                Ok(ArchiveTurnOutcome::Sent(class))
            }
        }
    }
}
