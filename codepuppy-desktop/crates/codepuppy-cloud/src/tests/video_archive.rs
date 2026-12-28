//! Video job recovery, the chat archive cursor, moderation keywords and the wallet ticket.

use codepuppy_contracts::entities::{AccountId, CloudAuthMode, MessageId, RequestId, SessionId, WebSurfaceProfile};
use codepuppy_contracts::layout::CloudStateFile;
use codepuppy_contracts::ports::ClockPort;
use codepuppy_contracts::primitives::{CurrencyCode, MoneyMinor, Redacted, Sha256Digest, UtcTimestamp};

use super::{FakeAccount, Harness, account, epoch, job};
use crate::DomainError;
use crate::jobs::{CloudAnswer, CloudJobService, DispatchOutcome, ReconcileFinding};
use crate::limits::{CheckedLimits, PayloadRejection};
use crate::tools::{
    CloudRequestPlanner, CloudRoute, CloudToolCall, FirstPartyCloudTool, IdempotencyKey, UploadConsentLedger,
    UploadIntent,
};
use crate::video_archive::{
    ArchiveAttachment, ArchiveAttachmentKind, ArchiveMessage, ArchiveMime, ArchivePass, ArchiveQueue,
    ArchiveResponseClass, ArchiveTurnOutcome, ChatArchiveCoordinator, ChatArchiveTurn, ContentBlockSource, CursorStep,
    KeywordHit, LedgerAmount, LedgerCursor, LedgerKind, LedgerTransaction, ModerationKeyword, ModerationKeywordStore,
    ModerationRefresh, ModerationVerdict, QueuedTurn, SourceRange, SpendSource, VideoCloudRecovery, VideoPlan,
    VideoSource, WalletTicketExchange, classify_archive_response, classify_content, daily_spend,
    decode_keywords_response, decode_ledger_page, match_keywords, spend_sources,
};

/// `vendor/alpha-platform/contracts/v1/fixtures/video-understanding/result.json` (`value`).
const VIDEO_RESULT: &str = r#"{
  "schema_version": 1,
  "model": "gemini",
  "model_revision": "a1d9bb3c1e8bbe73bc0454fd7e4016d4e8c5124e5d8b26b3ca7b2e3196b84b89",
  "source_range": { "start_ms": 0, "end_ms": 3000 },
  "usage": { "input_tokens": 0, "output_tokens": 0 },
  "text": "仅用于平台 wire 序列化校验"
}"#;

/// `vendor/alpha-web/contracts/web-chat-archive/fixtures/consumers/alpha-code/keywords-response.json`.
const KEYWORDS_RESPONSE: &str =
    r#"{ "keywords": [ { "category_code": "prohibited_gambling", "keyword": "合成词" } ] }"#;

/// `vendor/alpha-web/contracts/web-chat-archive/fixtures/consumers/alpha-code/turn-upload-request.json`.
const TURN_REQUEST: &str = r#"{
  "engine_session_id": "eng_ses_1",
  "title": "第一轮",
  "messages": [
    { "engine_message_id": "eng_msg_u1", "role": "user", "text": "帮我看看这段代码", "provider_id": "codepuppy", "model_id": "claude-opus" },
    { "engine_message_id": "eng_msg_a1", "role": "assistant", "text": "好的", "provider_id": "codepuppy", "model_id": "claude-opus", "finish": "stop", "tokens_output": 12 }
  ],
  "attachments": [
    { "message_index": 0, "kind": "image", "mime": "image/png", "byte_size": 10, "content_hash": "d2735d4586d629be8b2bec27fb924d95dbdaebc8bf7fcde09363605a1c7fd3a5", "filename": "shot.png" }
  ]
}"#;

/// `vendor/alpha-platform/contracts/v1/fixtures/producer/ledger-page.json` (`value`).
const LEDGER_PAGE: &str = r#"{
  "schema_version": 1,
  "transactions": [
    { "schema_version": 1, "seq": 42, "op_id": "reservation_fixture", "kind": "usage_settled", "domain": "wallet", "amount": -12, "reservation_id": "reservation_fixture", "external_ref": "key_fixture", "created_at": 1784678400000 },
    { "schema_version": 1, "seq": 41, "op_id": "reservation_fixture", "kind": "allowance_consumed", "domain": "allowance", "amount": -12, "reservation_id": "reservation_fixture", "window_id": "5h:1784660400000", "created_at": 1784678400000 },
    { "schema_version": 1, "seq": 40, "op_id": "wx_fixture_order", "kind": "payment_credited", "domain": "wallet", "amount": 10000, "external_ref": "4200000000000000000000000001", "created_at": 1784592000000 }
  ]
}"#;

fn clip() -> VideoSource {
    VideoSource { digest: Sha256Digest::hash_bytes(b"clip.mp4"), range: SourceRange::new(0, 3000).unwrap() }
}

fn video_call(source: VideoSource) -> CloudToolCall {
    let mut call = CloudToolCall::new(FirstPartyCloudTool::VideoUnderstand, br#"{"question":"q"}"#.to_vec());
    call.uploads.push(UploadIntent { digest: source.digest, byte_size: 1024 });
    call.video = Some(source);
    call
}

#[test]
fn video_jobs_resume_after_a_restart_and_finished_footage_is_not_paid_for_twice() {
    let h = Harness::new(1);
    let limits = CheckedLimits::locked().unwrap();
    let mut consents = UploadConsentLedger::new();
    consents.grant(epoch(1), clip().digest);
    let planner = CloudRequestPlanner::new(&limits, &consents);
    let jobs = CloudJobService::load(h.storage.as_ref()).unwrap();
    h.transport.answer(Ok(CloudAnswer::Accepted { job: job("job_video") }));
    let outcome = jobs.dispatch(&video_call(clip()), &planner, &h.ctx()).unwrap();
    assert!(matches!(outcome, DispatchOutcome::Accepted { .. }));

    let mut recovery = VideoCloudRecovery::new(8);
    let restarted = CloudJobService::load(h.storage.as_ref()).unwrap();
    let resumable = recovery.resumable(&restarted, &account(1));
    assert_eq!(resumable.len(), 1);
    assert_eq!((resumable[0].job.clone(), resumable[0].source), (job("job_video"), clip()));
    assert_eq!(recovery.plan(&restarted, &account(1), &clip()), VideoPlan::AttachInflight { job: job("job_video") });

    let other_range = VideoSource { range: SourceRange::new(0, 1000).unwrap(), ..clip() };
    let mismatched = VIDEO_RESULT.replace("\"end_ms\": 3000", "\"end_ms\": 1000");
    assert_eq!(
        recovery.complete(&restarted, &job("job_video"), mismatched.as_bytes(), &h.ctx()),
        Err(DomainError::ContractIncompatible)
    );
    assert_eq!(restarted.runs().len(), 1, "a result for another range does not settle the run");

    let transcript = recovery.complete(&restarted, &job("job_video"), VIDEO_RESULT.as_bytes(), &h.ctx()).unwrap();
    assert_eq!(transcript.text, "仅用于平台 wire 序列化校验");
    assert!(restarted.runs().is_empty());
    assert_eq!(recovery.plan(&restarted, &account(1), &clip()), VideoPlan::UseCached(transcript));
    assert_eq!(recovery.plan(&restarted, &account(1), &other_range), VideoPlan::Dispatch);
    assert_eq!(h.transport.send_count(), 1);
}

#[test]
fn another_accounts_video_job_is_never_resumed() {
    let h = Harness::new(1);
    let limits = CheckedLimits::locked().unwrap();
    let mut consents = UploadConsentLedger::new();
    consents.grant(epoch(1), clip().digest);
    let planner = CloudRequestPlanner::new(&limits, &consents);
    let jobs = CloudJobService::load(h.storage.as_ref()).unwrap();
    h.transport.answer(Ok(CloudAnswer::Accepted { job: job("job_video") }));
    jobs.dispatch(&video_call(clip()), &planner, &h.ctx()).unwrap();
    h.account.switch_to(2);
    let mut recovery = VideoCloudRecovery::new(1);
    let restarted = CloudJobService::load(h.storage.as_ref()).unwrap();
    restarted.recover_on_startup(&h.ctx());
    assert!(recovery.resumable(&restarted, &account(2)).is_empty());
    assert_eq!(recovery.plan(&restarted, &account(2), &clip()), VideoPlan::Dispatch);
    assert_eq!(
        recovery.complete(&restarted, &job("job_video"), VIDEO_RESULT.as_bytes(), &h.ctx()),
        Err(DomainError::StaleEpoch)
    );
    assert!(recovery.cached(&account(1), &clip()).is_none());
    assert!(recovery.cached(&account(2), &clip()).is_none());
}

fn ambiguous_timeout() -> Result<CloudAnswer, codepuppy_contracts::primitives::MutationFailure<crate::CloudFailure>> {
    Err(codepuppy_contracts::primitives::MutationFailure::Ambiguous {
        correlation_id: String::from("video"),
        cause: codepuppy_contracts::primitives::AmbiguousCause::Timeout,
    })
}

#[test]
fn an_unconfirmed_video_request_is_looked_up_by_its_request_id_and_never_dispatched_again() {
    let h = Harness::new(1);
    let limits = CheckedLimits::locked().unwrap();
    let mut consents = UploadConsentLedger::new();
    consents.grant(epoch(1), clip().digest);
    let planner = CloudRequestPlanner::new(&limits, &consents);
    let jobs = CloudJobService::load(h.storage.as_ref()).unwrap();
    // The submission and the lookup after it both time out: the platform may hold the request.
    h.transport.answer(ambiguous_timeout());
    h.transport.find(ReconcileFinding::Unreachable { cause: codepuppy_contracts::primitives::AmbiguousCause::Timeout });
    let outcome = jobs.dispatch(&video_call(clip()), &planner, &h.ctx()).unwrap();
    assert!(matches!(outcome, DispatchOutcome::Unconfirmed { .. }), "{outcome:?}");
    let first = h.transport.sent(0);
    let request_id = first.request_id().clone();
    let idempotency_key = IdempotencyKey::for_request(&request_id);
    assert_eq!(first.idempotency_key(), Some(&idempotency_key));
    let reconcile =
        VideoPlan::ReconcileByRequestId { request_id: request_id.clone(), idempotency_key: idempotency_key.clone() };

    let recovery = VideoCloudRecovery::new(8);
    assert_eq!(recovery.plan(&jobs, &account(1), &clip()), reconcile, "asking again never mints a billable request");
    let restarted = CloudJobService::load(h.storage.as_ref()).unwrap();
    assert_eq!(VideoCloudRecovery::new(8).plan(&restarted, &account(1), &clip()), reconcile, "nor after a restart");
    let other_range = VideoSource { range: SourceRange::new(0, 1000).unwrap(), ..clip() };
    assert_eq!(recovery.plan(&restarted, &account(1), &other_range), VideoPlan::Dispatch);
    assert_eq!(
        recovery.plan(&restarted, &account(2), &clip()),
        VideoPlan::Dispatch,
        "another account owns nothing here"
    );

    // Only a read-only lookup proving the platform never received the request allows a resend,
    // and the resend keeps the request id and the idempotency key.
    h.transport.find(ReconcileFinding::NotReceived);
    assert_eq!(
        restarted.reconcile(&request_id, &h.ctx()).unwrap(),
        DispatchOutcome::NotReceived { request_id: request_id.clone() }
    );
    assert_eq!(
        recovery.plan(&restarted, &account(1), &clip()),
        VideoPlan::ResendNotReceived { request_id: request_id.clone(), idempotency_key: idempotency_key.clone() }
    );
    h.transport.answer(Ok(CloudAnswer::Accepted { job: job("job_video") }));
    restarted.send_again(&request_id, &video_call(clip()), &planner, &h.ctx()).unwrap();
    let resent = h.transport.sent(1);
    assert_eq!((resent.request_id(), resent.idempotency_key()), (&request_id, Some(&idempotency_key)));
    assert_eq!(recovery.plan(&restarted, &account(1), &clip()), VideoPlan::AttachInflight { job: job("job_video") });
    assert_eq!(h.transport.send_count(), 2);
    assert_eq!(h.transport.lookup_count(), 2);
}

#[test]
fn a_video_request_ledgered_before_a_crash_is_looked_up_not_dispatched() {
    use crate::jobs::{PendingRun, PendingRunsDocument, PendingState};
    let h = Harness::new(1);
    let request_id = RequestId::new("req_video").unwrap();
    let document = PendingRunsDocument {
        runs: vec![PendingRun {
            request_id: request_id.clone(),
            account: account(1),
            tool: FirstPartyCloudTool::VideoUnderstand,
            idempotency_key: IdempotencyKey::for_request(&request_id),
            created_at: UtcTimestamp::from_epoch_millis(1),
            body_digest: Sha256Digest::hash_bytes(br#"{"question":"q"}"#),
            state: PendingState::PreCommitted,
            video: Some(clip()),
            asked_by: Vec::new(),
            order: None,
            stop_wanted: false,
            caller: None,
            extra_callers: Vec::new(),
            attempts: 0,
            awaiting_handover: false,
            request_body: None,
            save_to: None,
            save_over: None,
            saved_file: None,
            local_failure: None,
            delivery_failed: false,
        }],
        ..PendingRunsDocument::default()
    };
    h.storage.put(CloudStateFile::PendingRuns, &serde_json::to_vec(&document).unwrap());
    let jobs = CloudJobService::load(h.storage.as_ref()).unwrap();
    assert_eq!(
        VideoCloudRecovery::new(1).plan(&jobs, &account(1), &clip()),
        VideoPlan::ReconcileByRequestId {
            request_id: request_id.clone(),
            idempotency_key: IdempotencyKey::for_request(&request_id)
        }
    );
}

#[test]
fn a_transcript_is_only_served_to_the_account_that_paid_for_it() {
    let h = Harness::new(1);
    let limits = CheckedLimits::locked().unwrap();
    let mut consents = UploadConsentLedger::new();
    consents.grant(epoch(1), clip().digest);
    let planner = CloudRequestPlanner::new(&limits, &consents);
    let jobs = CloudJobService::load(h.storage.as_ref()).unwrap();
    h.transport.answer(Ok(CloudAnswer::Accepted { job: job("job_video") }));
    jobs.dispatch(&video_call(clip()), &planner, &h.ctx()).unwrap();
    let mut recovery = VideoCloudRecovery::new(8);
    let transcript = recovery.complete(&jobs, &job("job_video"), VIDEO_RESULT.as_bytes(), &h.ctx()).unwrap();

    assert_eq!(recovery.plan(&jobs, &account(1), &clip()), VideoPlan::UseCached(transcript.clone()));
    assert_eq!(
        recovery.plan(&jobs, &account(2), &clip()),
        VideoPlan::Dispatch,
        "account B never sees account A's footage"
    );
    assert!(recovery.cached(&account(2), &clip()).is_none());
    assert_eq!(recovery.cached(&account(1), &clip()), Some(&transcript));
}

fn turn(text: &str) -> ChatArchiveTurn {
    let message = |id: &str, text: &str, finish: Option<&str>, tokens: Option<u64>| ArchiveMessage {
        message_id: MessageId::new(id).unwrap(),
        text: text.to_owned(),
        provider_id: String::from("codepuppy"),
        model_id: String::from("claude-opus"),
        finish: finish.map(str::to_owned),
        tokens_output: tokens,
    };
    ChatArchiveTurn {
        session: SessionId::new("eng_ses_1").unwrap(),
        title: Some(String::from("第一轮")),
        user: message("eng_msg_u1", text, None, None),
        assistant: message("eng_msg_a1", "好的", Some("stop"), Some(12)),
        attachments: vec![ArchiveAttachment {
            on_assistant: false,
            kind: ArchiveAttachmentKind::Image,
            mime: ArchiveMime::Png,
            byte_size: 10,
            content_hash: Sha256Digest::parse_hex("d2735d4586d629be8b2bec27fb924d95dbdaebc8bf7fcde09363605a1c7fd3a5")
                .unwrap(),
            filename: Some(String::from("shot.png")),
        }],
    }
}

#[test]
fn archive_uploads_use_the_archive_credential_and_the_consumer_wire_shape() {
    let h = Harness::new(1);
    let limits = CheckedLimits::locked().unwrap();
    let consents = UploadConsentLedger::new();
    let planner = CloudRequestPlanner::new(&limits, &consents);
    let account = AccountId::new("acct_a").unwrap();
    let archive = ChatArchiveCoordinator::open(h.storage.as_ref(), Some(&account), &h.clock).unwrap();
    let request =
        archive.plan_upload(&planner, epoch(1), RequestId::new("req_1").unwrap(), &turn("帮我看看这段代码")).unwrap();
    assert_eq!(request.auth(), CloudAuthMode::ArchiveAccess);
    assert_eq!(request.route(), CloudRoute::ArchiveTurn);
    let sent: serde_json::Value = serde_json::from_slice(request.body()).unwrap();
    let fixture: serde_json::Value = serde_json::from_str(TURN_REQUEST).unwrap();
    assert_eq!(sent, fixture);

    let too_long = "长".repeat(87_382); // 262_146 UTF-8 bytes.
    assert_eq!(
        archive.plan_upload(&planner, epoch(1), RequestId::new("req_2").unwrap(), &turn(&too_long)),
        Err(DomainError::Payload(PayloadRejection::MessageTextTooLarge { limit: 262_144, actual: 262_146 }))
    );
}

#[test]
fn the_archive_cursor_only_moves_forward_and_only_on_a_final_answer() {
    let h = Harness::new(1);
    let account = AccountId::new("acct_a").unwrap();
    let mut archive = ChatArchiveCoordinator::open(h.storage.as_ref(), Some(&account), &h.clock).unwrap();
    let session = SessionId::new("ses_1").unwrap();
    let older = MessageId::new("msg_0001").unwrap();
    let newer = MessageId::new("msg_0002").unwrap();
    let later = h.clock.now_utc().checked_add_millis(1).unwrap();
    assert!(archive.should_upload(&session, &older, later));
    assert!(!archive.should_upload(&session, &older, h.clock.now_utc()), "history before enabling is not backfilled");

    assert_eq!(
        archive.settle_upload(&session, &newer, classify_archive_response(Some(503), None), h.storage.as_ref()),
        Ok(CursorStep::Unchanged)
    );
    assert_eq!(
        archive.settle_upload(&session, &newer, classify_archive_response(Some(201), None), h.storage.as_ref()),
        Ok(CursorStep::Advanced)
    );
    assert_eq!(archive.advance(&session, &older, h.storage.as_ref()), Ok(CursorStep::Unchanged));
    assert_eq!(archive.last_archived(&session), Some(&newer));
    assert!(!archive.should_upload(&session, &older, later));
    assert!(h.storage.text(CloudStateFile::ChatArchiveCursor).contains("msg_0002"));
}

#[test]
fn archive_answers_are_classified_like_the_wire_contract() {
    assert_eq!(classify_archive_response(Some(200), None), ArchiveResponseClass::Archived);
    assert_eq!(classify_archive_response(Some(413), None), ArchiveResponseClass::Terminal { status: 413 });
    assert_eq!(classify_archive_response(Some(401), None), ArchiveResponseClass::StopUntilIdle);
    assert_eq!(classify_archive_response(Some(429), None), ArchiveResponseClass::RetryLater { after_ms: Some(60_000) });
    assert_eq!(
        classify_archive_response(Some(429), Some(9)),
        ArchiveResponseClass::RetryLater { after_ms: Some(9000) }
    );
    assert_eq!(
        classify_archive_response(Some(429), Some(3600)),
        ArchiveResponseClass::RetryLater { after_ms: Some(300_000) }
    );
    assert_eq!(classify_archive_response(Some(503), None), ArchiveResponseClass::RetryLater { after_ms: None });
    assert_eq!(classify_archive_response(Some(302), None), ArchiveResponseClass::RetryLater { after_ms: None });
    assert_eq!(classify_archive_response(None, None), ArchiveResponseClass::RetryLater { after_ms: None });
}

#[test]
fn the_archive_cursor_belongs_to_one_account() {
    let h = Harness::new(1);
    let a = AccountId::new("acct_a").unwrap();
    let b = AccountId::new("acct_b").unwrap();
    let session = SessionId::new("ses_1").unwrap();
    let mut archive = ChatArchiveCoordinator::open(h.storage.as_ref(), Some(&a), &h.clock).unwrap();
    archive.advance(&session, &MessageId::new("msg_9").unwrap(), h.storage.as_ref()).unwrap();

    let signed_out = ChatArchiveCoordinator::open(h.storage.as_ref(), None, &h.clock).unwrap();
    assert!(signed_out.last_archived(&session).is_some(), "signing out is not a switch");

    h.clock.advance_millis(5000);
    let other = ChatArchiveCoordinator::open(h.storage.as_ref(), Some(&b), &h.clock).unwrap();
    assert!(other.last_archived(&session).is_none(), "another account starts over");
    assert_eq!(other.cursor().enabled_at, h.clock.now_utc());

    h.storage.put(CloudStateFile::ChatArchiveCursor, b"{not json");
    let corrupt = ChatArchiveCoordinator::open(h.storage.as_ref(), Some(&b), &h.clock).unwrap();
    assert_eq!(corrupt.cursor().enabled_at, h.clock.now_utc(), "an unreadable cursor skips history");
    assert!(h.storage.text(CloudStateFile::ChatArchiveCursor).contains("enabled_at"));
}

#[test]
fn keywords_match_exactly_as_the_server_matches() {
    let keywords = vec![
        ModerationKeyword { category_code: String::from("a"), keyword: String::from("  WeChat ") },
        ModerationKeyword { category_code: String::from("b"), keyword: String::from("   ") },
        ModerationKeyword { category_code: String::from("c"), keyword: String::from("100%") },
        ModerationKeyword { category_code: String::from("d"), keyword: String::from("wechat") },
        ModerationKeyword { category_code: String::from("e"), keyword: String::from("１００") },
    ];
    let hits = match_keywords("add me on WECHAT, 100% real", &keywords);
    assert_eq!(
        hits,
        vec![
            KeywordHit { category_code: String::from("a"), keyword: String::from("  WeChat ") },
            KeywordHit { category_code: String::from("c"), keyword: String::from("100%") },
            KeywordHit { category_code: String::from("d"), keyword: String::from("wechat") },
        ],
        "case folded, trimmed, blank skipped, list order, no dedup, no full-width normalisation"
    );
    assert!(match_keywords("10%", &keywords).is_empty(), "% is a character, not a pattern");
    assert_eq!(
        decode_keywords_response(KEYWORDS_RESPONSE.as_bytes()).unwrap(),
        vec![ModerationKeyword {
            category_code: String::from("prohibited_gambling"), keyword: String::from("合成词")
        }]
    );
    assert_eq!(decode_keywords_response(br#"{"keywords":[{"keyword":1}]}"#), Err(DomainError::ContractIncompatible));
}

#[test]
fn moderation_blocks_honestly_and_fails_open_without_a_list() {
    let mut store = ModerationKeywordStore::new();
    assert_eq!(classify_content("合成词", None, &store), ModerationVerdict::Clear, "no list, no block");
    let keywords = decode_keywords_response(KEYWORDS_RESPONSE.as_bytes()).unwrap();
    assert_eq!(store.install(keywords.clone()), ModerationRefresh::Updated);
    let first = store.snapshot().unwrap().clone();
    assert_eq!(first.revision(), 1);
    assert_eq!(store.install(keywords), ModerationRefresh::Unchanged);
    assert_eq!(store.snapshot().unwrap().revision(), 1);

    assert_eq!(
        classify_content("这里有合成词", None, &store),
        ModerationVerdict::BlockedByModeration {
            source: ContentBlockSource::LocalKeywords,
            category_code: Some(String::from("prohibited_gambling")),
        }
    );
    assert_eq!(
        classify_content("a harmless answer", Some("content_filter"), &store),
        ModerationVerdict::BlockedByModeration { source: ContentBlockSource::Provider, category_code: None }
    );
    assert_eq!(
        classify_content("a harmless answer", Some("SAFETY"), &store),
        ModerationVerdict::BlockedByModeration { source: ContentBlockSource::Provider, category_code: None }
    );
    assert_eq!(classify_content("a harmless answer", Some("stop"), &store), ModerationVerdict::Clear);

    assert_eq!(store.on_unavailable(), ModerationRefresh::Unavailable);
    assert!(store.snapshot().is_some(), "an outage keeps the last list");
    store.on_unauthorized();
    assert!(store.snapshot().is_none(), "a refused credential drops the list");
    assert_eq!(store.install(vec![]), ModerationRefresh::Updated);
    assert_eq!(store.snapshot().unwrap().revision(), 2);
}

#[test]
fn the_wallet_grant_is_bound_to_its_account_and_expiry() {
    let h = Harness::new(4);
    let limits = CheckedLimits::locked().unwrap();
    let consents = UploadConsentLedger::new();
    let planner = CloudRequestPlanner::new(&limits, &consents);
    let request = WalletTicketExchange::plan(&planner, epoch(4), RequestId::new("req_w").unwrap()).unwrap();
    assert_eq!((request.route(), request.auth()), (CloudRoute::WalletTicket, CloudAuthMode::PlatformAccess));

    let expires = h.clock.now_utc().checked_add_millis(60_000).unwrap();
    let ticket = || Redacted::new(String::from("tkt-secret-value"));
    let grant = WalletTicketExchange::accept(epoch(4), ticket(), expires, h.account.as_ref(), &h.clock).unwrap();
    assert_eq!(grant.profile(), WebSurfaceProfile::WalletSession);
    assert!(grant.usable(h.account.as_ref(), &h.clock));
    assert!(!format!("{grant:?}").contains("tkt-secret"), "the ticket never prints");

    h.clock.advance_millis(60_000);
    assert!(!grant.usable(h.account.as_ref(), &h.clock), "an expired ticket is not usable");
    assert_eq!(
        WalletTicketExchange::accept(epoch(4), ticket(), expires, h.account.as_ref(), &h.clock),
        Err(DomainError::TicketExpired)
    );
    h.account.switch_to(5);
    assert_eq!(
        WalletTicketExchange::accept(
            epoch(4),
            ticket(),
            UtcTimestamp::from_epoch_millis(i64::MAX),
            h.account.as_ref(),
            &h.clock
        ),
        Err(DomainError::StaleEpoch)
    );
}

#[test]
fn ledger_pages_decode_into_integer_money_and_page_by_sequence() {
    let account = FakeAccount::at(4);
    let cny = CurrencyCode::parse("CNY").unwrap();
    let cursor = LedgerCursor::first(epoch(4));
    let page = decode_ledger_page(LEDGER_PAGE.as_bytes(), &cursor, 3, cny, account.as_ref()).unwrap();
    let seqs: Vec<u64> = page.transactions.iter().map(|entry| entry.seq).collect();
    assert_eq!(seqs, [42, 41, 40]);
    assert_eq!(page.transactions[0].amount, LedgerAmount::Wallet(MoneyMinor::new(-12, cny)));
    assert_eq!(page.transactions[1].amount, LedgerAmount::Allowance(-12), "allowance units are not money");
    assert_eq!(page.transactions[2].kind, LedgerKind::PaymentCredited);
    assert_eq!(page.transactions[2].created_at, UtcTimestamp::from_epoch_millis(1_784_592_000_000));
    assert_eq!(page.next, Some(LedgerCursor { epoch: epoch(4), before_seq: Some(40) }));

    let partial = decode_ledger_page(LEDGER_PAGE.as_bytes(), &cursor, 50, cny, account.as_ref()).unwrap();
    assert_eq!(partial.next, None, "a short page is the last one");
    let after = LedgerCursor { epoch: epoch(4), before_seq: Some(42) };
    assert_eq!(
        decode_ledger_page(LEDGER_PAGE.as_bytes(), &after, 3, cny, account.as_ref()),
        Err(DomainError::ContractIncompatible),
        "a page must stay below its cursor"
    );
    let unordered = LEDGER_PAGE.replace("\"seq\": 41", "\"seq\": 43");
    assert_eq!(
        decode_ledger_page(unordered.as_bytes(), &cursor, 3, cny, account.as_ref()),
        Err(DomainError::ContractIncompatible)
    );
    account.switch_to(5);
    assert_eq!(
        decode_ledger_page(LEDGER_PAGE.as_bytes(), &cursor, 3, cny, account.as_ref()),
        Err(DomainError::StaleEpoch)
    );
}

/// The parameters `GET /v1/billing/transactions` of the account service knows.
#[test]
fn a_ledger_page_is_asked_for_as_the_statement_and_goes_on_before_the_last_entry() {
    let (limits, consents) = (CheckedLimits::locked().unwrap(), UploadConsentLedger::new());
    let planner = CloudRequestPlanner::new(&limits, &consents);
    let asked = |cursor: LedgerCursor| {
        let request = cursor.plan(&planner, RequestId::new("request-1").unwrap(), 200).unwrap();
        assert_eq!((request.route(), request.auth()), (CloudRoute::LedgerPage, CloudAuthMode::PlatformAccess));
        request.query().iter().map(|(name, value)| format!("{name}={value}")).collect::<Vec<_>>().join("&")
    };
    assert_eq!(asked(LedgerCursor::first(epoch(4))), "view=statement&limit=200");
    let next = LedgerCursor { epoch: epoch(4), before_seq: Some(42) };
    assert_eq!(asked(next), "view=statement&limit=200&before=42");
}

/// An entry of a ledger, made `day` days after 2026-12-04 at 10:00 UTC, for `action` under `hold`.
fn entry(
    kind: LedgerKind,
    amount: LedgerAmount,
    day: i64,
    action: Option<&str>,
    hold: Option<&str>,
) -> LedgerTransaction {
    LedgerTransaction {
        seq: 1,
        op_id: String::from("op"),
        kind,
        amount,
        created_at: UtcTimestamp::from_epoch_millis(1_796_342_400_000 + day * 86_400_000 + 10 * 3_600_000),
        action_id: action.map(str::to_owned),
        reservation_id: hold.map(str::to_owned),
        window_id: None,
        external_ref: None,
    }
}

/// The cases of the released client (`packages/ui-mac/src/main/codepuppy-account.test.ts`, #2000).
#[test]
fn a_charge_is_for_the_action_of_its_hold_and_no_money_is_left_out() {
    let fen = |amount| LedgerAmount::Wallet(MoneyMinor::new(amount, CurrencyCode::parse("CNY").unwrap()));
    let (hold, charge) = (LedgerKind::ReservationCreated, LedgerKind::UsageSettled);
    let page = [
        entry(hold, fen(-1000), 0, Some("model.invoke.chat"), Some("r1")),
        entry(charge, fen(-284), 0, None, Some("r1")),
        entry(hold, fen(-50), 0, Some("tool.web_fetch"), Some("r2")),
        entry(charge, fen(-12), 0, None, Some("r2")),
        entry(hold, fen(-50), 0, Some("tool.something_new"), Some("r3")),
        entry(charge, fen(-7), 0, None, Some("r3")),
        entry(charge, fen(-100), 0, None, Some("gone")),
    ];
    let (chat, web, other) = (Some(SpendSource::Chat), Some(SpendSource::Web), Some(SpendSource::Other));
    assert_eq!(spend_sources(&page), [chat, chat, web, web, other, other, None]);
    let today = daily_spend(&page, 7, page[0].created_at).pop().unwrap();
    assert_eq!(today.total(), 403);
    let by_source = [(SpendSource::Chat, 284), (SpendSource::Web, 12), (SpendSource::Other, 107)];
    assert_eq!(today.by_source.into_iter().collect::<Vec<_>>(), by_source);
}

#[test]
fn the_days_of_utc_count_what_was_charged_to_the_wallet_and_nothing_else() {
    let fen = |amount| LedgerAmount::Wallet(MoneyMinor::new(amount, CurrencyCode::parse("CNY").unwrap()));
    let page = [
        entry(LedgerKind::UsageSettled, fen(-284), 0, None, None),
        entry(LedgerKind::DebtIncurred, fen(-12), 0, None, None),
        entry(LedgerKind::ReservationSettled, fen(-220), -1, None, None),
        entry(LedgerKind::PaymentCredited, fen(50_000), -3, None, None),
        entry(LedgerKind::ReservationCreated, fen(-1000), 0, None, None),
        entry(LedgerKind::AllowanceConsumed, LedgerAmount::Allowance(-77), 0, None, None),
        entry(LedgerKind::UsageSettled, fen(-999), -7, None, None),
    ];
    let now = UtcTimestamp::from_epoch_millis(1_796_342_400_000 + 15 * 3_600_000);
    let days = daily_spend(&page, 7, now);
    assert_eq!(days.iter().map(crate::video_archive::DaySpend::total).collect::<Vec<_>>(), [0, 0, 0, 0, 0, 220, 296]);
    assert_eq!(crate::video_archive::spend::first_of_days(7, now), days[0].day);
    let began: Vec<i64> = days.iter().map(|day| (day.day.epoch_millis() - 1_796_342_400_000) / 86_400_000).collect();
    assert_eq!(began, [-6, -5, -4, -3, -2, -1, 0]);
}

#[test]
fn ledger_paging_continues_until_the_window_boundary_or_the_last_page() {
    use crate::video_archive::LedgerPage;
    use crate::video_archive::spend::first_of_days;
    let fen = |amount| LedgerAmount::Wallet(MoneyMinor::new(amount, CurrencyCode::parse("CNY").unwrap()));
    let now = UtcTimestamp::from_epoch_millis(1_796_342_400_000 + 15 * 3_600_000);
    let since = first_of_days(7, now);
    let next = Some(LedgerCursor { epoch: epoch(1), before_seq: Some(10) });
    let within = LedgerPage {
        epoch: epoch(1),
        transactions: vec![entry(LedgerKind::UsageSettled, fen(-100), -6, None, None)],
        next,
    };
    assert_eq!(within.next_from(since), next, "oldest entry is still inside the seven days");
    let past = LedgerPage {
        epoch: epoch(1),
        transactions: vec![entry(LedgerKind::UsageSettled, fen(-100), -7, None, None)],
        next,
    };
    assert_eq!(past.next_from(since), None, "oldest entry is before the first of the seven days");
    let last = LedgerPage { next: None, ..within };
    assert_eq!(last.next_from(since), None, "no next cursor means the ledger ended");
}

/// `value` of `vendor/alpha-platform/contracts/v1/fixtures/video-understanding/job-inline.json`.
const VIDEO_JOB_RESULT: &str = r#"{
  "schema_version": 1,
  "model": "gemini",
  "model_revision": "a1d9bb3c1e8bbe73bc0454fd7e4016d4e8c5124e5d8b26b3ca7b2e3196b84b89",
  "source_range": { "start_ms": 0, "end_ms": 3000 },
  "usage": { "input_tokens": 0, "output_tokens": 0 },
  "response": { "kind": "inline", "text": "仅用于平台 wire 序列化校验" }
}"#;

fn video_status(phase: &str, result: &str) -> Vec<u8> {
    format!(
        r#"{{"schema_version":1,"job_id":"job_video","status":"{phase}","progress":{{"phase":"{phase}"}},"artifact_ids":[],"result":{result},"error":null}}"#
    )
    .into_bytes()
}

#[test]
fn a_video_job_that_outlived_the_app_is_followed_to_its_transcript_and_never_paid_for_twice() {
    use crate::video_archive::VideoAnswer;
    let h = Harness::new(1);
    let limits = CheckedLimits::locked().unwrap();
    let mut consents = UploadConsentLedger::new();
    let clip_bytes = b"clip.mp4";
    let mut call = video_call(clip());
    call.uploads[0].byte_size = u64::try_from(clip_bytes.len()).unwrap();
    consents.grant(epoch(1), clip().digest);
    let planner = CloudRequestPlanner::new(&limits, &consents);
    let before = CloudJobService::load(h.storage.as_ref()).unwrap();
    assert_eq!(before.ask_video(&call, b"other footage", &planner, &h.ctx()), Err(DomainError::UploadChanged));
    assert_eq!(h.transport.send_count(), 0, "a clip that changed is not uploaded");
    h.transport.answer(Ok(CloudAnswer::Accepted { job: job("job_video") }));
    let running = VideoAnswer::Running { job: job("job_video") };
    assert_eq!(before.ask_video(&call, clip_bytes, &planner, &h.ctx()).unwrap(), running);

    // The app starts again while the job runs.
    let jobs = CloudJobService::load(h.storage.as_ref()).unwrap();
    jobs.recover_on_startup(&h.ctx());
    assert_eq!(jobs.ask_video(&call, clip_bytes, &planner, &h.ctx()).unwrap(), running);
    // A finished answer kept as an artifact cannot be read here: the run stays, and says so.
    let elsewhere = VIDEO_JOB_RESULT.replace(
        r#""kind": "inline", "text": "仅用于平台 wire 序列化校验""#,
        r#""kind": "artifact", "artifact_id": "art_job_video_0_deadbeef""#,
    );
    assert_eq!(
        jobs.record_status(&video_status("completed", &elsewhere), &h.ctx()),
        Err(DomainError::ResultInArtifact { artifact_id: String::from("art_job_video_0_deadbeef") })
    );
    assert_eq!(jobs.runs().len(), 1);

    jobs.record_status(&video_status("completed", VIDEO_JOB_RESULT), &h.ctx()).unwrap();
    let transcript = jobs.transcript(&account(1), &clip()).unwrap();
    assert_eq!(transcript.text, "仅用于平台 wire 序列化校验");
    let again = jobs.ask_video(&call, clip_bytes, &planner, &h.ctx()).unwrap();
    assert_eq!(again, VideoAnswer::Transcript(transcript));
    assert_eq!((h.transport.send_count(), jobs.runs().len()), (1, 0));
    assert_eq!(jobs.transcript(&account(2), &clip()), None);
}

#[test]
fn another_question_about_the_same_footage_gets_its_own_answer() {
    use crate::video_archive::VideoAnswer;
    let h = Harness::new(1);
    let limits = CheckedLimits::locked().unwrap();
    let mut consents = UploadConsentLedger::new();
    let clip_bytes = b"clip.mp4";
    let mut first = video_call(clip());
    first.uploads[0].byte_size = u64::try_from(clip_bytes.len()).unwrap();
    let second = CloudToolCall { body: br#"{"question":"another"}"#.to_vec(), ..first.clone() };
    consents.grant(epoch(1), clip().digest);
    let planner = CloudRequestPlanner::new(&limits, &consents);
    let jobs = CloudJobService::load(h.storage.as_ref()).unwrap();
    let ask = |call| jobs.ask_video(call, clip_bytes, &planner, &h.ctx()).unwrap();
    let running = |name| VideoAnswer::Running { job: job(name) };

    h.transport.answer(Ok(CloudAnswer::Accepted { job: job("job_video") }));
    assert_eq!(ask(&first), running("job_video"));
    h.transport.answer(Ok(CloudAnswer::Accepted { job: job("job_other") }));
    assert_eq!(ask(&second), running("job_other"), "while the first still runs");
    jobs.record_status(&video_status("completed", VIDEO_JOB_RESULT), &h.ctx()).unwrap();
    assert_eq!(ask(&second), running("job_other"), "and after it was answered");
    assert!(matches!(ask(&first), VideoAnswer::Transcript(_)));
    assert_eq!(h.transport.send_count(), 2, "each question is paid for once");
}

#[test]
fn keywords_are_read_with_the_archive_credential_and_belong_to_one_account() {
    use crate::jobs::CloudFailure;
    use codepuppy_contracts::primitives::MutationFailure;
    let h = Harness::new(1);
    let (limits, consents) = (CheckedLimits::locked().unwrap(), UploadConsentLedger::new());
    let planner = CloudRequestPlanner::new(&limits, &consents);
    let jobs = CloudJobService::load(h.storage.as_ref()).unwrap();
    let body = || Ok(CloudAnswer::Body(KEYWORDS_RESPONSE.as_bytes().to_vec()));
    assert_eq!(jobs.moderate(epoch(1), "合成词", None), ModerationVerdict::Clear, "nothing is blocked without a list");

    h.transport.answer(body());
    assert_eq!(jobs.sync_keywords(&planner, &h.ctx()), Ok(ModerationRefresh::Updated));
    let sent = h.transport.sent(0);
    assert_eq!((sent.route(), sent.auth()), (CloudRoute::ArchiveKeywords, CloudAuthMode::ArchiveAccess));
    assert_ne!(jobs.moderate(epoch(1), "一个合成词", None), ModerationVerdict::Clear);
    assert_eq!(jobs.moderate(epoch(2), "一个合成词", None), ModerationVerdict::Clear, "not another account's list");

    h.transport.answer(ambiguous_timeout());
    assert_eq!(jobs.sync_keywords(&planner, &h.ctx()), Ok(ModerationRefresh::Unavailable));
    h.transport.answer(Ok(CloudAnswer::Body(b"{}".to_vec())));
    assert_eq!(jobs.sync_keywords(&planner, &h.ctx()), Err(DomainError::ContractIncompatible));
    assert!(jobs.moderation_keywords().is_some(), "no usable answer keeps the last list");
    h.transport.answer(Err(MutationFailure::definite(CloudFailure::Unauthorized)));
    assert_eq!(jobs.sync_keywords(&planner, &h.ctx()), Err(DomainError::Refused(CloudFailure::Unauthorized)));
    assert_eq!(jobs.moderation_keywords(), None);

    h.transport.switch_account_during_next_send();
    h.transport.answer(body());
    assert_eq!(jobs.sync_keywords(&planner, &h.ctx()), Err(DomainError::StaleEpoch));
    assert_eq!(jobs.moderation_keywords(), None, "a late list of account A is not installed for B");
}

#[test]
fn a_turn_is_archived_once_and_a_late_or_lost_answer_does_not_move_the_cursor() {
    use crate::jobs::ReconcileFinding;
    use crate::video_archive::ArchiveTurnOutcome;
    let h = Harness::new(1);
    let (limits, consents) = (CheckedLimits::locked().unwrap(), UploadConsentLedger::new());
    let planner = CloudRequestPlanner::new(&limits, &consents);
    let jobs = CloudJobService::load(h.storage.as_ref()).unwrap();
    let account = account(1);
    let turn = turn("帮我看看这段代码");
    let enabled = h.clock.now_utc();
    let later = UtcTimestamp::from_epoch_millis(enabled.epoch_millis() + 1);

    assert_eq!(
        jobs.archive_turn(&account, &turn, enabled, &planner, &h.ctx()),
        Ok(ArchiveTurnOutcome::NotDue),
        "history is not backfilled"
    );
    // Ambiguous send + lookup NotReceived keeps original request_id and does not move the cursor.
    h.transport.answer(ambiguous_timeout());
    h.transport.find(ReconcileFinding::NotReceived);
    let retry = ArchiveResponseClass::RetryLater { after_ms: None };
    assert_eq!(jobs.archive_turn(&account, &turn, later, &planner, &h.ctx()), Ok(ArchiveTurnOutcome::Sent(retry)));
    let first_id = h.transport.sent(0).request_id().clone();

    // Account switch in flight freezes without advancing cursor.
    h.transport.switch_account_during_next_send();
    assert_eq!(jobs.archive_turn(&account, &turn, later, &planner, &h.ctx()), Err(DomainError::StaleEpoch));
    assert_eq!(h.transport.sent(1).request_id(), &first_id, "reuses original request id after NotReceived");

    // Account 1 returns: read-only reconcile confirms receipt -> cursor advances with 0 extra POSTs.
    h.account.becomes(3, Some(account.clone()));
    h.transport.find(ReconcileFinding::Received { job: None });
    assert_eq!(
        jobs.archive_turn(&account, &turn, later, &planner, &h.ctx()),
        Ok(ArchiveTurnOutcome::Sent(ArchiveResponseClass::Archived))
    );
    assert_eq!(jobs.archive_turn(&account, &turn, later, &planner, &h.ctx()), Ok(ArchiveTurnOutcome::NotDue));
    assert_eq!(h.transport.send_count(), 2);
    assert_eq!(h.transport.sent(1).auth(), CloudAuthMode::ArchiveAccess);
}

#[test]
fn i46_archive_turn_unconfirmed_reconciles_read_only_and_never_mints_new_request() {
    use crate::jobs::ReconcileFinding;
    use crate::video_archive::ArchiveTurnOutcome;
    use codepuppy_contracts::primitives::AmbiguousCause;
    let h = Harness::new(1);
    let (limits, consents) = (CheckedLimits::locked().unwrap(), UploadConsentLedger::new());
    let planner = CloudRequestPlanner::new(&limits, &consents);
    let jobs = CloudJobService::load(h.storage.as_ref()).unwrap();
    let account = account(1);
    let turn = turn("带附件的回合");
    let enabled = h.clock.now_utc();
    let later = UtcTimestamp::from_epoch_millis(enabled.epoch_millis() + 1);

    // Server receives the upload (effect = 1) but answer is lost; first lookup is unreachable.
    h.transport.answer(ambiguous_timeout());
    h.transport.find(ReconcileFinding::Unreachable { cause: AmbiguousCause::Timeout });
    assert_eq!(
        jobs.archive_turn(&account, &turn, later, &planner, &h.ctx()),
        Ok(ArchiveTurnOutcome::Sent(ArchiveResponseClass::RetryLater { after_ms: None }))
    );
    let first_id = h.transport.sent(0).request_id().clone();

    // Next attempt reconciles read-only by the original request_id instead of minting a 2nd POST!
    h.transport.find(ReconcileFinding::Received { job: None });
    assert_eq!(
        jobs.archive_turn(&account, &turn, later, &planner, &h.ctx()),
        Ok(ArchiveTurnOutcome::Sent(ArchiveResponseClass::Archived))
    );
    assert_eq!(h.transport.send_count(), 1, "unconfirmed archive upload must never send a second POST");
    assert!(
        h.transport.lookups.lock().unwrap().iter().all(|(_, id)| id == &first_id) && h.transport.lookup_count() >= 1,
        "must reconcile by original request_id"
    );
    assert_eq!(jobs.archive_turn(&account, &turn, later, &planner, &h.ctx()), Ok(ArchiveTurnOutcome::NotDue));
}

#[test]
fn i46_archive_distinguishes_not_received_unclear_and_per_session_backoff() {
    use crate::jobs::CloudFailure;
    use crate::video_archive::{ArchiveTurnOutcome, PendingArchiveState};
    use codepuppy_contracts::entities::SessionId;
    use codepuppy_contracts::primitives::{AmbiguousCause, MutationFailure};

    let h = Harness::new(1);
    let (limits, consents) = (CheckedLimits::locked().unwrap(), UploadConsentLedger::new());
    let planner = CloudRequestPlanner::new(&limits, &consents);
    let jobs = CloudJobService::load(h.storage.as_ref()).unwrap();
    let account = account(1);
    let enabled = h.clock.now_utc();
    let later = UtcTimestamp::from_epoch_millis(enabled.epoch_millis() + 1);

    let mut turn_a = turn("chat a");
    turn_a.session = SessionId::new("ses_a").unwrap();
    let mut turn_b = turn("chat b");
    turn_b.session = SessionId::new("ses_b").unwrap();

    // Case (a): transport proves never_sent (e.g. connection refused) -> recorded as NotReceived with 0 lookups.
    h.transport.answer_observed(crate::SendObservation {
        answer: Err(MutationFailure::Ambiguous {
            correlation_id: String::from("req_000000000001"),
            cause: AmbiguousCause::Transport,
        }),
        retry_after_s: None,
        never_sent: true,
    });
    assert_eq!(
        jobs.archive_turn(&account, &turn_a, later, &planner, &h.ctx()),
        Ok(ArchiveTurnOutcome::Sent(ArchiveResponseClass::RetryLater { after_ms: None }))
    );
    assert_eq!(h.transport.lookup_count(), 0, "never_sent needs no lookup");
    let cursor = ChatArchiveCoordinator::open(h.storage.as_ref(), Some(&account), &h.clock).unwrap();
    assert_eq!(cursor.cursor().pending[&turn_a.session].state, PendingArchiveState::NotReceived);
    let req_a = h.transport.sent(0).request_id().clone();

    // Case (a) 429 Retry-After on session A must NOT block session B!
    h.transport.answer_observed(crate::SendObservation {
        answer: Err(MutationFailure::definite(CloudFailure::RateLimited)),
        retry_after_s: Some(30),
        never_sent: false,
    });
    assert_eq!(
        jobs.archive_turn(&account, &turn_a, later, &planner, &h.ctx()),
        Ok(ArchiveTurnOutcome::Sent(ArchiveResponseClass::RetryLater { after_ms: Some(30_000) }))
    );
    assert_eq!(h.transport.sent(1).request_id(), &req_a, "reuses original request id after NotReceived");

    // Session B uploads immediately while Session A waits for its 30s Retry-After!
    h.transport.answer(Ok(CloudAnswer::Body(b"{}".to_vec())));
    assert_eq!(
        jobs.archive_turn(&account, &turn_b, later, &planner, &h.ctx()),
        Ok(ArchiveTurnOutcome::Sent(ArchiveResponseClass::Archived))
    );
    assert_eq!(h.transport.send_count(), 3, "session B is not blocked by session A's backoff");
}

/// A question about the clip, whose bytes are `clip.mp4`, that the user agreed to.
fn agreed() -> (CloudToolCall, UploadConsentLedger) {
    let mut call = video_call(clip());
    call.uploads[0].byte_size = 8;
    let mut consents = UploadConsentLedger::new();
    consents.grant(epoch(1), clip().digest);
    (call, consents)
}

#[test]
fn a_finished_answer_is_read_again_after_a_restart_and_not_paid_for_again() {
    use crate::jobs::CloudFailure;
    use crate::video_archive::VideoAnswer;
    let h = Harness::new(1);
    let (limits, (call, consents)) = (CheckedLimits::locked().unwrap(), agreed());
    let planner = CloudRequestPlanner::new(&limits, &consents);
    let paid = || h.transport.sent_on(CloudRoute::VideoUnderstand);
    let started = || CloudJobService::load(h.storage.as_ref()).unwrap();
    let ask = |jobs: &CloudJobService| jobs.ask_video(&call, b"clip.mp4", &planner, &h.ctx());
    h.transport.answer(Ok(CloudAnswer::Accepted { job: job("job_video") }));
    ask(&started()).unwrap();
    let jobs = started();
    jobs.record_status(&video_status("completed", VIDEO_JOB_RESULT), &h.ctx()).unwrap();
    assert!(jobs.runs().is_empty());

    // Nothing is sent anew while it is not known whether the cloud still has the answer.
    h.transport.answer(ambiguous_timeout());
    assert_eq!(ask(&started()), Err(DomainError::Unreachable));
    h.transport.answer(Ok(CloudAnswer::Body(video_status("completed", VIDEO_JOB_RESULT))));
    let answered = ask(&started()).unwrap();
    assert!(matches!(&answered, VideoAnswer::Transcript(said) if said.text == "仅用于平台 wire 序列化校验"));
    assert_eq!(paid(), 1);

    // An answer the cloud has not kept is asked for anew.
    h.transport.answer(Err(codepuppy_contracts::primitives::MutationFailure::definite(CloudFailure::NotFound)));
    h.transport.answer(Ok(CloudAnswer::Accepted { job: job("job_again") }));
    assert_eq!(ask(&started()), Ok(VideoAnswer::Running { job: job("job_again") }));
    assert_eq!(paid(), 2);
}

#[test]
fn one_question_is_sent_once_however_many_callers_ask_it() {
    let h = Harness::new(1);
    let (limits, (call, consents)) = (CheckedLimits::locked().unwrap(), agreed());
    let planner = CloudRequestPlanner::new(&limits, &consents);
    let jobs = CloudJobService::load(h.storage.as_ref()).unwrap();
    h.transport.answer(Ok(CloudAnswer::Accepted { job: job("job_video") }));
    jobs.dispatch(&call, &planner, &h.ctx()).unwrap();
    // As a second caller would that looked before the first one was on record.
    assert_eq!(jobs.dispatch(&call, &planner, &h.ctx()), Err(DomainError::InvalidState));
    assert_eq!((h.transport.send_count(), jobs.runs().len()), (1, 1));
}

#[test]
fn a_turn_the_archive_did_not_take_waits_with_its_chat_and_no_other() {
    let retry = Ok(ArchiveTurnOutcome::Sent(ArchiveResponseClass::RetryLater { after_ms: None }));
    let stop = Ok(ArchiveTurnOutcome::Sent(ArchiveResponseClass::StopUntilIdle));
    let took = Ok(ArchiveTurnOutcome::Sent(ArchiveResponseClass::Archived));
    let never = Ok(ArchiveTurnOutcome::Sent(ArchiveResponseClass::Terminal { status: 413 }));
    let queue = || {
        let mut queue = ArchiveQueue::default();
        for (session, assistant) in [("a", "1"), ("a", "2"), ("b", "3"), ("b", "4")] {
            let session = SessionId::new(session).unwrap();
            let assistant = MessageId::new(assistant).unwrap();
            queue.push(QueuedTurn { epoch: epoch(1), session, assistant, turn: () });
        }
        queue
    };
    /// Offers what is due until nothing is, and returns the turns in the order they were offered.
    fn pass(queue: &mut ArchiveQueue<()>, said: impl Fn(&str) -> Result<ArchiveTurnOutcome, DomainError>) -> String {
        let (mut pass, mut offered) = (ArchivePass::default(), String::new());
        while let Some(turn) = queue.next(epoch(1), &pass) {
            offered.push_str(turn.assistant.as_str());
            if !queue.offered(&turn, &said(turn.assistant.as_str()), &mut pass) {
                break;
            }
        }
        offered
    }
    for waits in [retry, stop, Err(DomainError::Unreachable), Err(DomainError::ContractIncompatible)] {
        let mut queue = queue();
        let said = |turn: &str| if turn == "1" { waits.clone() } else { took.clone() };
        assert_eq!(pass(&mut queue, said), "134", "{waits:?}: its chat waits, the other goes on");
        assert_eq!(pass(&mut queue, |_| took.clone()), "12", "nothing was dropped, and in the order it was said");
        assert_eq!(pass(&mut queue, |_| took.clone()), "");
    }
    for ends in [
        never,
        Ok(ArchiveTurnOutcome::NotDue),
        Err(DomainError::Payload(PayloadRejection::PayloadTooLarge { limit: 1, actual: 2 })),
    ] {
        assert_eq!(pass(&mut queue(), |_| ends.clone()), "1234", "{ends:?}: what is never taken blocks nothing");
    }

    // The account leaves: nothing more is offered, and nothing of it to whoever comes.
    let mut left = queue();
    assert_eq!(pass(&mut left, |_| Err(DomainError::StaleEpoch)), "1");
    assert_eq!(pass(&mut left, |_| took.clone()), "1234");
    let mut left = queue();
    assert!(left.next(epoch(2), &ArchivePass::default()).is_none());
    left.account_is(epoch(2));
    assert_eq!(pass(&mut left, |_| took.clone()), "");
}
