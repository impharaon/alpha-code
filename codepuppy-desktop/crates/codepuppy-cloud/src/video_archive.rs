//! Video job recovery (writer `video-cloud-recovery`), the chat archive cursor and moderation
//! keywords (writer `chat-archive-moderation`), and the wallet session ticket with its ledger
//! pages (#233).
//!
//! - [`video`]: resumes in-flight video understanding jobs after a restart, looks up unconfirmed
//!   requests by request id instead of sending new ones, and caches finished transcripts per
//!   account by source content digest and question, so no answer is paid for twice.
//! - [`request`]: a video question of an engine's tool call, started, followed and stopped by its
//!   request id.
//! - [`archive`]: the per-account, per-session monotonic upload cursor and the archive upload,
//!   which uses the archive credential and never the platform one.
//! - [`moderation`]: the synced keyword list, matched exactly as the server matches it, and the
//!   honest classification of content-policy blocks for chat and unattended automation runs.
//! - [`transcripts`]: the transcripts of attached videos on their way, and what is done for each next.
//! - [`wallet`]: the short-lived wallet session grant bound to one account epoch, and ledger
//!   pages decoded into integer money.
//! - [`spend`]: what the charges of a ledger page were for, and what each of the last days cost.

pub mod archive;
pub mod moderation;
pub mod request;
pub mod spend;
pub mod transcripts;
pub mod video;
pub mod wallet;

pub use archive::{
    ArchiveAttachment, ArchiveAttachmentKind, ArchiveMessage, ArchiveMime, ArchivePass, ArchiveQueue,
    ArchiveResponseClass, ArchiveTurnOutcome, ChatArchiveCoordinator, ChatArchiveCursor, ChatArchiveTurn, CursorStep,
    PendingArchive, PendingArchiveState, QueuedTurn, classify_archive_response,
};
pub use moderation::{
    ContentBlockSource, KeywordHit, ModerationKeyword, ModerationKeywordStore, ModerationKeywordsSnapshot,
    ModerationRefresh, ModerationVerdict, classify_content, decode_keywords_response, match_keywords,
};
pub use request::{CutClip, EndedVideo, VideoAction, VideoAsk, VideoFailure, VideoStanding, VideoState};
pub use spend::{DaySpend, SpendSource, daily_spend, spend_sources};
pub use transcripts::{NoTranscript, TranscriptNews, TranscriptState, TranscriptWork, Transcripts};
pub use video::{
    ClipRequest, MAX_CLIP_BYTES, ResumableVideoJob, SourceRange, VideoAnswer, VideoCloudRecovery, VideoPlan,
    VideoSource, VideoTranscript, decode_video_result,
};
pub use wallet::{
    LedgerAmount, LedgerCursor, LedgerDomain, LedgerKind, LedgerPage, LedgerTransaction, WalletSessionGrant,
    WalletTicketExchange, decode_ledger_page,
};
