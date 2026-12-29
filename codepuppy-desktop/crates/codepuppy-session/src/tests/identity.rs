//! Message identity table (I-41, U-39, design §4.12).
//!
//! Every row specifies what was sent first, the state of that first submission, the single field
//! (or pair of fields) changed before sending again, and the expected identity relation, chat
//! relation, outgoing parameters (execution agent, tier, delivery), and draft-clearing behavior.

use codepuppy_contracts::entities::{CanonicalDirectory, MessageId, SessionId};
use codepuppy_contracts::models::{EngineModelRef, ModelId, ProviderId, ReasoningVariantId};
use codepuppy_contracts::permissions::{ASK_AGENT, PermissionTier, READONLY_AGENT, UNSANDBOXED_AGENT};
use codepuppy_contracts::ports::SequentialIdMint;
use codepuppy_contracts::primitives::{AmbiguousCause, Sha256Digest};
use codepuppy_contracts::session::{
    ChangeSide, CommentedLine, DefiniteSendError, PromptAdmission, PromptDelivery, PromptSubmissionSnapshot,
};

use super::{Heard, ScriptedEngine, ambiguous, definite, dir, key, session};
use crate::composer::{ENGINE_AGENT, Mention, Mentioned, Picked, Then};
use crate::prompt::PromptOrigin;
use crate::service::{PromptReceipt, SessionService, SubmitOutcome, send_prepared};
use crate::{AttachmentRef, Command, DraftKey, ReconcileOutcome};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FirstState {
    /// Still in flight (`SubmissionState::Sending`); draft left the composer at press time.
    OnItsWay,
    /// Outcome unknown (`Unconfirmed`), read-only probe says `StillUnknown`: second press sends.
    UnknownStillUnknown,
    /// Outcome unknown (`Unconfirmed`), read-only probe discovers `Accepted`: nothing resent.
    UnknownFoundAdmitted,
    /// Definite refusal (`Rejected`): draft returned, no probe needed.
    RefusedForCertain,
    /// Already admitted: first draft cleared, typing the same words is a brand-new message.
    Admitted,
}

#[derive(Clone, Copy, Debug)]
enum InitialQuote {
    None,
    ReviewComment,
}

#[derive(Clone, Copy, Debug)]
struct FirstSpec {
    session: Option<&'static str>,
    directory: &'static str,
    text: &'static str,
    quote: InitialQuote,
    attachment: Option<(&'static str, Option<u8>)>,
    picked_agent: Option<&'static str>,
    model: Option<(&'static str, &'static str)>,
    variant: Option<&'static str>,
    delivery: PromptDelivery,
    tier: PermissionTier,
}

impl FirstSpec {
    const fn existing() -> Self {
        Self {
            session: Some("ses_1"),
            directory: "/Users/a/project",
            text: "甲",
            quote: InitialQuote::None,
            attachment: Some(("file:///Users/a/project/notes.mp4", Some(0x01))),
            picked_agent: None,
            model: Some(("deepseek-byok", "v4")),
            variant: Some("高"),
            delivery: PromptDelivery::Queue,
            tier: PermissionTier::Auto,
        }
    }

    const fn new_chat() -> Self {
        Self { session: None, ..Self::existing() }
    }
}

#[derive(Clone, Copy, Debug)]
enum Change {
    Nothing,
    Chat(&'static str),
    Folder(&'static str),
    Text(&'static str),
    QuoteAdded,
    QuoteCommentRewritten,
    AttachmentReplaced,
    AttachmentRevision(u8),
    AgentPicked(&'static str),
    AgentTakenBack,
    Model(&'static str, &'static str),
    Variant(Option<&'static str>),
    Delivery(PromptDelivery),
    Tier(PermissionTier),
    TierAndAgentPicked(PermissionTier, &'static str),
    TierAndText(PermissionTier, &'static str),
    DeliveryAndAttachment(PromptDelivery),
    TypeAndBackspace,
    DeleteAndRetype,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum IdRel {
    Same,
    New,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ChatRel {
    Same,
    New,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DraftAfter {
    /// The came-back draft of the retried/admitted message is cleared.
    Cleared,
    /// When the first message settles late, the newer draft (or second message's draft) stays untouched.
    NewerDraftProtected,
}

#[derive(Clone, Copy, Debug)]
struct Expect {
    id: IdRel,
    chat: ChatRel,
    sent_count: usize,
    agent: Option<&'static str>,
    tier: Option<PermissionTier>,
    delivery: PromptDelivery,
    draft_after: DraftAfter,
}

struct Row {
    name: &'static str,
    first: FirstSpec,
    state: FirstState,
    change: Change,
    expect: Expect,
}

fn digest(byte: u8) -> Sha256Digest {
    Sha256Digest::from_bytes([byte; 32])
}

fn model_ref(provider: &str, model: &str) -> EngineModelRef {
    EngineModelRef { provider_id: ProviderId::new(provider).unwrap(), model_id: ModelId::new(model).unwrap() }
}

fn variant_id(value: &str) -> ReasoningVariantId {
    ReasoningVariantId::new(value).unwrap()
}

fn attachment(url: &str) -> AttachmentRef {
    let filename = url.rsplit('/').next().map(str::to_owned);
    AttachmentRef { mime: String::new(), url: url.to_owned(), filename }
}

pub(super) fn commented_line(path: &str) -> CommentedLine {
    CommentedLine {
        path: path.to_owned(),
        side: ChangeSide::New,
        line: 12,
        is_changed: true,
        text: String::from("let x = 1;"),
        excerpt: None,
        turn: MessageId::new("msg_turn").unwrap(),
        patch: Sha256Digest::hash_bytes(b"patch"),
    }
}

fn seed_draft(
    sessions: &mut SessionService,
    draft_key: &DraftKey,
    spec: FirstSpec,
) -> Option<codepuppy_contracts::session::CommentId> {
    sessions.apply(Command::SelectTier { key: draft_key.clone(), tier: spec.tier }).unwrap();
    sessions.apply(Command::EditDraft { key: draft_key.clone(), text: spec.text.to_owned() }).unwrap();
    if let Some((url, rev)) = spec.attachment {
        sessions
            .apply(Command::AttachToDraft {
                key: draft_key.clone(),
                attachment: attachment(url),
                content: rev.map(digest),
            })
            .unwrap();
    }
    sessions
        .apply(Command::SetDraftAgent { key: draft_key.clone(), agent: spec.picked_agent.map(str::to_owned) })
        .unwrap();
    sessions
        .apply(Command::SetDraftModel {
            key: draft_key.clone(),
            model: spec.model.map(|(p, m)| model_ref(p, m)),
            variant: spec.variant.map(variant_id),
        })
        .unwrap();
    match spec.quote {
        InitialQuote::None => None,
        InitialQuote::ReviewComment => {
            Some(sessions.comment(draft_key, commented_line("src/lib.rs"), String::from("初稿备注")))
        }
    }
}

fn run_row(row: &Row) {
    let mut sessions = SessionService::new();
    let ids = SequentialIdMint::default();
    let first_key = key(1, row.first.session);
    let first_dir = CanonicalDirectory::new(row.first.directory).unwrap();
    let first_origin = PromptOrigin::for_followup(row.first.delivery);
    let comment_id = seed_draft(&mut sessions, &first_key, row.first);

    // Execute attempt 1 into `row.state`.
    let engine = match row.state {
        FirstState::OnItsWay => ScriptedEngine::new([], ReconcileOutcome::StillUnknown),
        FirstState::UnknownStillUnknown | FirstState::UnknownFoundAdmitted => {
            ScriptedEngine::new([ambiguous(AmbiguousCause::Timeout)], ReconcileOutcome::StillUnknown)
        }
        FirstState::RefusedForCertain => {
            ScriptedEngine::new([definite(DefiniteSendError::Conflict)], ReconcileOutcome::Absent)
        }
        FirstState::Admitted => ScriptedEngine::new([PromptAdmission::Admitted], ReconcileOutcome::Absent),
    };

    let first_sub: PromptSubmissionSnapshot = if row.state == FirstState::OnItsWay {
        let prepared = sessions.prepare_prompt_submission(&first_key, first_dir.clone(), first_origin, &ids).unwrap();
        let sub = prepared.submission().clone();
        sessions.begin_prompt_submission(prepared);
        engine.sent.lock().unwrap().push(sub.clone());
        sub
    } else {
        let outcome = sessions.submit_prompt(&first_key, first_dir.clone(), first_origin, &engine, &ids).unwrap();
        match row.state {
            FirstState::UnknownStillUnknown | FirstState::UnknownFoundAdmitted => {
                assert!(matches!(outcome, SubmitOutcome::Unconfirmed { .. }), "{}: {outcome:?}", row.name);
            }
            FirstState::RefusedForCertain => {
                assert!(matches!(outcome, SubmitOutcome::Rejected { .. }), "{}: {outcome:?}", row.name);
            }
            FirstState::Admitted => {
                assert!(matches!(outcome, SubmitOutcome::Admitted { .. }), "{}: {outcome:?}", row.name);
            }
            FirstState::OnItsWay => unreachable!(),
        }
        engine.sent.lock().unwrap()[0].clone()
    };

    if row.state == FirstState::UnknownFoundAdmitted {
        // Engine now reports the first attempt was actually admitted when probed read-only.
        engine.set_probe(ReconcileOutcome::Accepted);
    }

    // For states where the composer was cleared (`OnItsWay` or `Admitted`), the user writes a fresh draft
    // with the same baseline fields before applying `row.change`.
    let mut next_key = match (row.state, row.first.session) {
        (FirstState::Admitted, None) => key(1, first_sub.session_id.as_ref().map(SessionId::as_str)),
        _ => first_key.clone(),
    };
    if matches!(row.state, FirstState::OnItsWay | FirstState::Admitted) {
        let _ = seed_draft(&mut sessions, &next_key, row.first);
    }

    let mut next_dir = first_dir;
    let mut next_origin = first_origin;
    match row.change {
        Change::Nothing => {}
        Change::Chat(other) => {
            next_key = key(1, Some(other));
            let _ = seed_draft(&mut sessions, &next_key, FirstSpec { session: Some(other), ..row.first });
        }
        Change::Folder(other) => {
            next_dir = CanonicalDirectory::new(other).unwrap();
        }
        Change::Text(text) => {
            sessions.apply(Command::EditDraft { key: next_key.clone(), text: text.to_owned() }).unwrap();
        }
        Change::QuoteAdded => {
            // Keep the text identical so only the quote part changes.
            let mention = Mention {
                written: String::from("@a.rs"),
                of: Mentioned::File { url: String::from("file:///Users/a/project/a.rs"), name: String::from("a.rs") },
            };
            let picked = Picked { text: row.first.text.to_owned(), mention: Some(mention), then: Then::Type };
            sessions.apply(Command::PickOffer { key: next_key.clone(), picked }).unwrap();
        }
        Change::QuoteCommentRewritten => {
            let id = comment_id.expect("row must seed an initial review comment");
            sessions.rewrite_comment(&next_key, id, String::from("改后的备注"));
        }
        Change::AttachmentReplaced => {
            sessions
                .apply(Command::SetDraftAttachments {
                    key: next_key.clone(),
                    attachments: vec![attachment("file:///Users/a/project/other.csv")],
                })
                .unwrap();
        }
        Change::AttachmentRevision(rev) => {
            let (url, _) = row.first.attachment.expect("row must seed an attachment");
            sessions
                .apply(Command::AttachToDraft {
                    key: next_key.clone(),
                    attachment: attachment(url),
                    content: Some(digest(rev)),
                })
                .unwrap();
        }
        Change::AgentPicked(agent) => {
            sessions.apply(Command::SetDraftAgent { key: next_key.clone(), agent: Some(agent.to_owned()) }).unwrap();
        }
        Change::AgentTakenBack => {
            sessions.apply(Command::SetDraftAgent { key: next_key.clone(), agent: None }).unwrap();
        }
        Change::Model(provider, model) => {
            sessions
                .apply(Command::SetDraftModel {
                    key: next_key.clone(),
                    model: Some(model_ref(provider, model)),
                    variant: row.first.variant.map(variant_id),
                })
                .unwrap();
        }
        Change::Variant(variant) => {
            sessions
                .apply(Command::SetDraftModel {
                    key: next_key.clone(),
                    model: row.first.model.map(|(p, m)| model_ref(p, m)),
                    variant: variant.map(variant_id),
                })
                .unwrap();
        }
        Change::Delivery(delivery) => {
            next_origin = PromptOrigin::for_followup(delivery);
        }
        Change::Tier(tier) => {
            sessions.apply(Command::SelectTier { key: next_key.clone(), tier }).unwrap();
        }
        Change::TierAndAgentPicked(tier, agent) => {
            sessions.apply(Command::SelectTier { key: next_key.clone(), tier }).unwrap();
            sessions.apply(Command::SetDraftAgent { key: next_key.clone(), agent: Some(agent.to_owned()) }).unwrap();
        }
        Change::TierAndText(tier, text) => {
            sessions.apply(Command::SelectTier { key: next_key.clone(), tier }).unwrap();
            sessions.apply(Command::EditDraft { key: next_key.clone(), text: text.to_owned() }).unwrap();
        }
        Change::DeliveryAndAttachment(delivery) => {
            next_origin = PromptOrigin::for_followup(delivery);
            sessions
                .apply(Command::AttachToDraft {
                    key: next_key.clone(),
                    attachment: attachment("file:///Users/a/project/extra.csv"),
                    content: None,
                })
                .unwrap();
        }
        Change::TypeAndBackspace => {
            sessions.apply(Command::AppendToDraft { key: next_key.clone(), typed: String::from("x") }).unwrap();
            sessions.apply(Command::DeleteBackward { key: next_key.clone() }).unwrap();
        }
        Change::DeleteAndRetype => {
            sessions.apply(Command::EditDraft { key: next_key.clone(), text: String::new() }).unwrap();
            sessions.apply(Command::EditDraft { key: next_key.clone(), text: row.first.text.to_owned() }).unwrap();
        }
    }

    // Attempt 2: for `OnItsWay` we inspect the prepared submission before settling the first one late.
    if row.state == FirstState::OnItsWay {
        let prepared = sessions.prepare_prompt_submission(&next_key, next_dir, next_origin, &ids).unwrap();
        let second_sub = prepared.submission().clone();
        // The first submission still on its way keeps the tier/agent it was sent with.
        assert_eq!(
            sessions.snapshot().submissions[&first_sub.message_id].submission.agent,
            first_sub.agent,
            "{}: in-flight submission keeps its tier",
            row.name
        );
        assert_eq!(second_sub.message_id == first_sub.message_id, row.expect.id == IdRel::Same, "{}", row.name);
        assert_eq!(second_sub.session_id == first_sub.session_id, row.expect.chat == ChatRel::Same, "{}", row.name);
        assert_eq!(second_sub.agent.as_deref(), row.expect.agent, "{}", row.name);
        assert_eq!(second_sub.tier, row.expect.tier, "{}", row.name);
        assert_eq!(second_sub.delivery, row.expect.delivery, "{}", row.name);
        // Put the newer draft back and settle the first submission late: newer draft & tier must survive.
        sessions.give_back(prepared);
        sessions.settle_prompt_submission(&first_sub.message_id, PromptAdmission::Admitted.into()).unwrap();
        assert_eq!(row.expect.draft_after, DraftAfter::NewerDraftProtected, "{}", row.name);
        let check_key = match row.first.session {
            None => key(1, first_sub.session_id.as_ref().map(SessionId::as_str)),
            Some(_) => next_key,
        };
        assert!(sessions.snapshot().drafts.contains_key(&check_key), "{}: newer draft must not be cleared", row.name);
        if let Some(expected_tier) = row.expect.tier {
            assert_eq!(sessions.snapshot().tier(&check_key), Some(expected_tier), "{}: picked tier survives", row.name);
        }
        return;
    }

    let outcome = sessions.submit_prompt(&next_key, next_dir, next_origin, &engine, &ids).unwrap();
    let SubmitOutcome::Admitted { session_id: admitted_chat, message_id: second_id } = outcome else {
        panic!("{}: expected admitted on second send, got {outcome:?}", row.name);
    };
    let sent = engine.sent.lock().unwrap();
    assert_eq!(sent.len(), row.expect.sent_count, "{}: sent_count", row.name);
    assert_eq!(second_id == first_sub.message_id, row.expect.id == IdRel::Same, "{}: message_id", row.name);
    assert_eq!(admitted_chat == first_sub.session_id, row.expect.chat == ChatRel::Same, "{}: session_id", row.name);
    let chosen_tier = match row.change {
        Change::Tier(tier) | Change::TierAndAgentPicked(tier, _) | Change::TierAndText(tier, _) => tier,
        _ => row.first.tier,
    };
    match row.state {
        FirstState::UnknownFoundAdmitted => {
            assert!(
                engine.probed.lock().unwrap().iter().any(|(_, id)| id == &first_sub.message_id),
                "{}: must probe old id read-only",
                row.name
            );
            assert_eq!(
                sessions.snapshot().submitted_tier(&next_key),
                Some(row.first.tier),
                "{}: admitted first message keeps its real tier as submitted_tier",
                row.name
            );
            assert_eq!(
                sessions.snapshot().tier(&next_key),
                Some(chosen_tier),
                "{}: tier chosen since stays active for the next message",
                row.name
            );
            if chosen_tier != row.first.tier {
                assert_eq!(
                    sessions.snapshot().chosen_tiers.get(&next_key),
                    Some(&chosen_tier),
                    "{}: chosen tier must not be dropped when probe finds earlier tier admitted",
                    row.name
                );
            }
        }
        FirstState::RefusedForCertain => {
            assert_eq!(engine.probe_count(), 0, "{}: definite refusal needs no probe", row.name);
        }
        _ => {}
    }

    // Each attempt by itself: the first one is asked for once its answer is lost, and once more before anything made of
    // it goes out. That is counted for each of the two, as the look-up of one says nothing of the other.
    let (first, second) = (first_sub.message_id.clone(), sent.last().unwrap().message_id.clone());
    let is_unknown = matches!(row.state, FirstState::UnknownStillUnknown | FirstState::UnknownFoundAdmitted);
    let asks = |is_asked: bool| is_asked.then(|| Heard::Asked(first.clone()));
    let first_attempt = [Some(Heard::Sent(first.clone())), asks(is_unknown)];
    let is_sent_again = row.state != FirstState::UnknownFoundAdmitted;
    let second_attempt =
        [asks(is_unknown && !matches!(row.change, Change::Chat(_))), is_sent_again.then_some(Heard::Sent(second))];
    let heard: Vec<_> = first_attempt.into_iter().chain(second_attempt).flatten().collect();
    assert_eq!(*engine.heard.lock().unwrap(), heard, "{}: what the engine hears, in its order", row.name);

    let effective = sent.last().unwrap();
    assert_eq!(effective.agent.as_deref(), row.expect.agent, "{}: outgoing agent", row.name);
    assert_eq!(effective.tier, row.expect.tier, "{}: outgoing tier", row.name);
    assert_eq!(effective.delivery, row.expect.delivery, "{}: outgoing delivery", row.name);

    let final_key = match next_key.session {
        None => DraftKey { session: admitted_chat, ..next_key },
        Some(_) => next_key,
    };
    match row.expect.draft_after {
        DraftAfter::Cleared => {
            assert!(
                sessions.snapshot().drafts.get(&final_key).is_none_or(|draft| draft.text.is_empty()),
                "{}: came-back draft should be cleared",
                row.name
            );
        }
        DraftAfter::NewerDraftProtected => {
            // A superseded unconfirmed first attempt settling late must neither clear a newer
            // draft carrying the same text nor reset the tier chosen since.
            sessions.apply(Command::EditDraft { key: final_key.clone(), text: row.first.text.to_owned() }).unwrap();
            sessions.apply(Command::SelectTier { key: final_key.clone(), tier: PermissionTier::ReadOnly }).unwrap();
            sessions
                .apply(Command::AdmissionSettled {
                    message_id: first_sub.message_id.clone(),
                    admission: PromptAdmission::Admitted,
                })
                .unwrap();
            assert_eq!(
                sessions.snapshot().drafts.get(&final_key).map(|draft| draft.text.as_str()),
                Some(row.first.text),
                "{}: late answer for first attempt must not clear newer draft",
                row.name
            );
            assert_eq!(
                sessions.snapshot().tier(&final_key),
                Some(PermissionTier::ReadOnly),
                "{}: late answer for first attempt must not reset tier picked since",
                row.name
            );
        }
    }
}

#[test]
fn design_4_12_identity_table() {
    let rows = [
        // ── Unknown (probe StillUnknown): single-field changes ─────────────────────────────
        Row {
            name: "unknown / nothing changed -> same id, same chat",
            first: FirstSpec::existing(),
            state: FirstState::UnknownStillUnknown,
            change: Change::Nothing,
            expect: Expect {
                id: IdRel::Same,
                chat: ChatRel::Same,
                sent_count: 2,
                agent: Some(ENGINE_AGENT),
                tier: Some(PermissionTier::Auto),
                delivery: PromptDelivery::Queue,
                draft_after: DraftAfter::Cleared,
            },
        },
        Row {
            name: "unknown / chat changed -> new id, new chat",
            first: FirstSpec::existing(),
            state: FirstState::UnknownStillUnknown,
            change: Change::Chat("ses_2"),
            expect: Expect {
                id: IdRel::New,
                chat: ChatRel::New,
                sent_count: 2,
                agent: Some(ENGINE_AGENT),
                tier: Some(PermissionTier::Auto),
                delivery: PromptDelivery::Queue,
                draft_after: DraftAfter::Cleared,
            },
        },
        Row {
            name: "unknown / new chat not confirmed, unchanged -> same id, same pending chat",
            first: FirstSpec::new_chat(),
            state: FirstState::UnknownStillUnknown,
            change: Change::Nothing,
            expect: Expect {
                id: IdRel::Same,
                chat: ChatRel::Same,
                sent_count: 2,
                agent: None,
                tier: Some(PermissionTier::Auto),
                delivery: PromptDelivery::Queue,
                draft_after: DraftAfter::Cleared,
            },
        },
        Row {
            name: "unknown / new chat not confirmed, tier Auto->Ask -> same id, same pending chat, Ask agent",
            first: FirstSpec::new_chat(),
            state: FirstState::UnknownStillUnknown,
            change: Change::Tier(PermissionTier::Ask),
            expect: Expect {
                id: IdRel::Same,
                chat: ChatRel::Same,
                sent_count: 2,
                agent: Some(ASK_AGENT),
                tier: Some(PermissionTier::Ask),
                delivery: PromptDelivery::Queue,
                draft_after: DraftAfter::Cleared,
            },
        },
        Row {
            name: "unknown / new chat not confirmed, text changed -> new id, same pending chat",
            first: FirstSpec::new_chat(),
            state: FirstState::UnknownStillUnknown,
            change: Change::Text("乙"),
            expect: Expect {
                id: IdRel::New,
                chat: ChatRel::Same,
                sent_count: 2,
                agent: None,
                tier: Some(PermissionTier::Auto),
                delivery: PromptDelivery::Queue,
                draft_after: DraftAfter::Cleared,
            },
        },
        Row {
            name: "unknown / new chat not confirmed, folder changed -> new id, new chat",
            first: FirstSpec::new_chat(),
            state: FirstState::UnknownStillUnknown,
            change: Change::Folder("/Users/a/other"),
            expect: Expect {
                id: IdRel::New,
                chat: ChatRel::New,
                sent_count: 2,
                agent: None,
                tier: Some(PermissionTier::Auto),
                delivery: PromptDelivery::Queue,
                draft_after: DraftAfter::Cleared,
            },
        },
        Row {
            name: "unknown / folder changed on existing chat -> new id",
            first: FirstSpec::existing(),
            state: FirstState::UnknownStillUnknown,
            change: Change::Folder("/Users/a/other"),
            expect: Expect {
                id: IdRel::New,
                chat: ChatRel::Same,
                sent_count: 2,
                agent: Some(ENGINE_AGENT),
                tier: Some(PermissionTier::Auto),
                delivery: PromptDelivery::Queue,
                draft_after: DraftAfter::Cleared,
            },
        },
        Row {
            name: "unknown / text changed -> new id",
            first: FirstSpec::existing(),
            state: FirstState::UnknownStillUnknown,
            change: Change::Text("乙"),
            expect: Expect {
                id: IdRel::New,
                chat: ChatRel::Same,
                sent_count: 2,
                agent: Some(ENGINE_AGENT),
                tier: Some(PermissionTier::Auto),
                delivery: PromptDelivery::Queue,
                draft_after: DraftAfter::Cleared,
            },
        },
        Row {
            name: "unknown / quote (@file mention) added with identical text -> new id",
            first: FirstSpec { text: "甲 @a.rs", ..FirstSpec::existing() },
            state: FirstState::UnknownStillUnknown,
            change: Change::QuoteAdded,
            expect: Expect {
                id: IdRel::New,
                chat: ChatRel::Same,
                sent_count: 2,
                agent: Some(ENGINE_AGENT),
                tier: Some(PermissionTier::Auto),
                delivery: PromptDelivery::Queue,
                draft_after: DraftAfter::Cleared,
            },
        },
        Row {
            name: "unknown / quote (review comment) rewritten -> new id",
            first: FirstSpec { quote: InitialQuote::ReviewComment, ..FirstSpec::existing() },
            state: FirstState::UnknownStillUnknown,
            change: Change::QuoteCommentRewritten,
            expect: Expect {
                id: IdRel::New,
                chat: ChatRel::Same,
                sent_count: 2,
                agent: Some(ENGINE_AGENT),
                tier: Some(PermissionTier::Auto),
                delivery: PromptDelivery::Queue,
                draft_after: DraftAfter::Cleared,
            },
        },
        Row {
            name: "unknown / attachment replaced -> new id",
            first: FirstSpec::existing(),
            state: FirstState::UnknownStillUnknown,
            change: Change::AttachmentReplaced,
            expect: Expect {
                id: IdRel::New,
                chat: ChatRel::Same,
                sent_count: 2,
                agent: Some(ENGINE_AGENT),
                tier: Some(PermissionTier::Auto),
                delivery: PromptDelivery::Queue,
                draft_after: DraftAfter::Cleared,
            },
        },
        Row {
            name: "unknown / revision of an attachment changed -> new id",
            first: FirstSpec::existing(),
            state: FirstState::UnknownStillUnknown,
            change: Change::AttachmentRevision(0x02),
            expect: Expect {
                id: IdRel::New,
                chat: ChatRel::Same,
                sent_count: 2,
                agent: Some(ENGINE_AGENT),
                tier: Some(PermissionTier::Auto),
                delivery: PromptDelivery::Queue,
                draft_after: DraftAfter::Cleared,
            },
        },
        Row {
            name: "unknown / agent picked (None -> reviewer, Auto) -> new id",
            first: FirstSpec::existing(),
            state: FirstState::UnknownStillUnknown,
            change: Change::AgentPicked("reviewer"),
            expect: Expect {
                id: IdRel::New,
                chat: ChatRel::Same,
                sent_count: 2,
                agent: Some("reviewer"),
                tier: Some(PermissionTier::Auto),
                delivery: PromptDelivery::Queue,
                draft_after: DraftAfter::Cleared,
            },
        },
        Row {
            name: "unknown / agent picked under Ask (None -> reviewer, both map to codepuppy-ask) -> new id",
            first: FirstSpec { tier: PermissionTier::Ask, ..FirstSpec::existing() },
            state: FirstState::UnknownStillUnknown,
            change: Change::AgentPicked("reviewer"),
            expect: Expect {
                id: IdRel::New,
                chat: ChatRel::Same,
                sent_count: 2,
                agent: Some(ASK_AGENT),
                tier: Some(PermissionTier::Ask),
                delivery: PromptDelivery::Queue,
                draft_after: DraftAfter::Cleared,
            },
        },
        Row {
            name: "unknown / agent changed under Ask (planner -> reviewer, both map to codepuppy-ask) -> new id",
            first: FirstSpec { tier: PermissionTier::Ask, picked_agent: Some("planner"), ..FirstSpec::existing() },
            state: FirstState::UnknownStillUnknown,
            change: Change::AgentPicked("reviewer"),
            expect: Expect {
                id: IdRel::New,
                chat: ChatRel::Same,
                sent_count: 2,
                agent: Some(ASK_AGENT),
                tier: Some(PermissionTier::Ask),
                delivery: PromptDelivery::Queue,
                draft_after: DraftAfter::Cleared,
            },
        },
        Row {
            name: "unknown / agent taken back under Auto (reviewer -> None) -> new id, back to build",
            first: FirstSpec { picked_agent: Some("reviewer"), ..FirstSpec::existing() },
            state: FirstState::UnknownStillUnknown,
            change: Change::AgentTakenBack,
            expect: Expect {
                id: IdRel::New,
                chat: ChatRel::Same,
                sent_count: 2,
                agent: Some(ENGINE_AGENT),
                tier: Some(PermissionTier::Auto),
                delivery: PromptDelivery::Queue,
                draft_after: DraftAfter::Cleared,
            },
        },
        Row {
            name: "unknown / agent taken back under Ask (reviewer -> None, same execution agent) -> new id",
            first: FirstSpec { tier: PermissionTier::Ask, picked_agent: Some("reviewer"), ..FirstSpec::existing() },
            state: FirstState::UnknownStillUnknown,
            change: Change::AgentTakenBack,
            expect: Expect {
                id: IdRel::New,
                chat: ChatRel::Same,
                sent_count: 2,
                agent: Some(ASK_AGENT),
                tier: Some(PermissionTier::Ask),
                delivery: PromptDelivery::Queue,
                draft_after: DraftAfter::Cleared,
            },
        },
        Row {
            name: "unknown / model changed -> new id",
            first: FirstSpec::existing(),
            state: FirstState::UnknownStillUnknown,
            change: Change::Model("codepuppy", "v4"),
            expect: Expect {
                id: IdRel::New,
                chat: ChatRel::Same,
                sent_count: 2,
                agent: Some(ENGINE_AGENT),
                tier: Some(PermissionTier::Auto),
                delivery: PromptDelivery::Queue,
                draft_after: DraftAfter::Cleared,
            },
        },
        Row {
            name: "unknown / variant changed -> new id",
            first: FirstSpec::existing(),
            state: FirstState::UnknownStillUnknown,
            change: Change::Variant(Some("低")),
            expect: Expect {
                id: IdRel::New,
                chat: ChatRel::Same,
                sent_count: 2,
                agent: Some(ENGINE_AGENT),
                tier: Some(PermissionTier::Auto),
                delivery: PromptDelivery::Queue,
                draft_after: DraftAfter::Cleared,
            },
        },
        Row {
            name: "unknown / delivery changed (Queue -> Steer) -> same id, Steer",
            first: FirstSpec::existing(),
            state: FirstState::UnknownStillUnknown,
            change: Change::Delivery(PromptDelivery::Steer),
            expect: Expect {
                id: IdRel::Same,
                chat: ChatRel::Same,
                sent_count: 2,
                agent: Some(ENGINE_AGENT),
                tier: Some(PermissionTier::Auto),
                delivery: PromptDelivery::Steer,
                draft_after: DraftAfter::Cleared,
            },
        },
        Row {
            name: "unknown / tier Auto -> Ask -> same id, Ask agent",
            first: FirstSpec::existing(),
            state: FirstState::UnknownStillUnknown,
            change: Change::Tier(PermissionTier::Ask),
            expect: Expect {
                id: IdRel::Same,
                chat: ChatRel::Same,
                sent_count: 2,
                agent: Some(ASK_AGENT),
                tier: Some(PermissionTier::Ask),
                delivery: PromptDelivery::Queue,
                draft_after: DraftAfter::Cleared,
            },
        },
        Row {
            name: "unknown / tier Auto -> ReadOnly -> same id, ReadOnly agent",
            first: FirstSpec::existing(),
            state: FirstState::UnknownStillUnknown,
            change: Change::Tier(PermissionTier::ReadOnly),
            expect: Expect {
                id: IdRel::Same,
                chat: ChatRel::Same,
                sent_count: 2,
                agent: Some(READONLY_AGENT),
                tier: Some(PermissionTier::ReadOnly),
                delivery: PromptDelivery::Queue,
                draft_after: DraftAfter::Cleared,
            },
        },
        Row {
            name: "unknown / tier FullUnsandboxed -> Auto -> same id, build agent (no old rights)",
            first: FirstSpec { tier: PermissionTier::FullUnsandboxed, ..FirstSpec::existing() },
            state: FirstState::UnknownStillUnknown,
            change: Change::Tier(PermissionTier::Auto),
            expect: Expect {
                id: IdRel::Same,
                chat: ChatRel::Same,
                sent_count: 2,
                agent: Some(ENGINE_AGENT),
                tier: Some(PermissionTier::Auto),
                delivery: PromptDelivery::Queue,
                draft_after: DraftAfter::Cleared,
            },
        },
        Row {
            name: "unknown / tier Ask -> Auto with same picked agent -> same id, picked agent restored",
            first: FirstSpec { tier: PermissionTier::Ask, picked_agent: Some("reviewer"), ..FirstSpec::existing() },
            state: FirstState::UnknownStillUnknown,
            change: Change::Tier(PermissionTier::Auto),
            expect: Expect {
                id: IdRel::Same,
                chat: ChatRel::Same,
                sent_count: 2,
                agent: Some("reviewer"),
                tier: Some(PermissionTier::Auto),
                delivery: PromptDelivery::Queue,
                draft_after: DraftAfter::Cleared,
            },
        },
        Row {
            name: "unknown / typed a letter and backspaced back to unchanged -> new id, the first one probed first",
            first: FirstSpec::existing(),
            state: FirstState::UnknownStillUnknown,
            change: Change::TypeAndBackspace,
            expect: Expect {
                id: IdRel::New,
                chat: ChatRel::Same,
                sent_count: 2,
                agent: Some(ENGINE_AGENT),
                tier: Some(PermissionTier::Auto),
                delivery: PromptDelivery::Queue,
                draft_after: DraftAfter::Cleared,
            },
        },
        Row {
            name: "unknown / deleted and retyped same text -> new id",
            first: FirstSpec::existing(),
            state: FirstState::UnknownStillUnknown,
            change: Change::DeleteAndRetype,
            expect: Expect {
                id: IdRel::New,
                chat: ChatRel::Same,
                sent_count: 2,
                agent: Some(ENGINE_AGENT),
                tier: Some(PermissionTier::Auto),
                delivery: PromptDelivery::Queue,
                draft_after: DraftAfter::Cleared,
            },
        },
        Row {
            name: "unknown / text changed -> new id, late settlement of first protects newer draft",
            first: FirstSpec::existing(),
            state: FirstState::UnknownStillUnknown,
            change: Change::Text("丙"),
            expect: Expect {
                id: IdRel::New,
                chat: ChatRel::Same,
                sent_count: 2,
                agent: Some(ENGINE_AGENT),
                tier: Some(PermissionTier::Auto),
                delivery: PromptDelivery::Queue,
                draft_after: DraftAfter::NewerDraftProtected,
            },
        },
        // ── Unknown (probe finds Admitted): nothing sent again ─────────────────────────────
        Row {
            name: "unknown (found admitted) / tier Auto -> Ask -> same id, not resent, keeps Auto submitted and Ask chosen",
            first: FirstSpec::existing(),
            state: FirstState::UnknownFoundAdmitted,
            change: Change::Tier(PermissionTier::Ask),
            expect: Expect {
                id: IdRel::Same,
                chat: ChatRel::Same,
                sent_count: 1,
                agent: Some(ENGINE_AGENT),
                tier: Some(PermissionTier::Auto),
                delivery: PromptDelivery::Queue,
                draft_after: DraftAfter::Cleared,
            },
        },
        Row {
            name: "unknown (found admitted) / typed a letter and backspaced -> same id, probed first, not resent",
            first: FirstSpec::existing(),
            state: FirstState::UnknownFoundAdmitted,
            change: Change::TypeAndBackspace,
            expect: Expect {
                id: IdRel::Same,
                chat: ChatRel::Same,
                sent_count: 1,
                agent: Some(ENGINE_AGENT),
                tier: Some(PermissionTier::Auto),
                delivery: PromptDelivery::Queue,
                draft_after: DraftAfter::Cleared,
            },
        },
        // ── Refused for certain ────────────────────────────────────────────────────────────
        Row {
            name: "refused / tier Auto -> ReadOnly -> same id, ReadOnly agent",
            first: FirstSpec::existing(),
            state: FirstState::RefusedForCertain,
            change: Change::Tier(PermissionTier::ReadOnly),
            expect: Expect {
                id: IdRel::Same,
                chat: ChatRel::Same,
                sent_count: 2,
                agent: Some(READONLY_AGENT),
                tier: Some(PermissionTier::ReadOnly),
                delivery: PromptDelivery::Queue,
                draft_after: DraftAfter::Cleared,
            },
        },
        Row {
            name: "refused / delivery Queue -> Steer -> same id, Steer",
            first: FirstSpec::existing(),
            state: FirstState::RefusedForCertain,
            change: Change::Delivery(PromptDelivery::Steer),
            expect: Expect {
                id: IdRel::Same,
                chat: ChatRel::Same,
                sent_count: 2,
                agent: Some(ENGINE_AGENT),
                tier: Some(PermissionTier::Auto),
                delivery: PromptDelivery::Steer,
                draft_after: DraftAfter::Cleared,
            },
        },
        Row {
            name: "refused / attachment revision changed -> new id",
            first: FirstSpec::existing(),
            state: FirstState::RefusedForCertain,
            change: Change::AttachmentRevision(0x03),
            expect: Expect {
                id: IdRel::New,
                chat: ChatRel::Same,
                sent_count: 2,
                agent: Some(ENGINE_AGENT),
                tier: Some(PermissionTier::Auto),
                delivery: PromptDelivery::Queue,
                draft_after: DraftAfter::Cleared,
            },
        },
        // ── On its way (Sending) ───────────────────────────────────────────────────────────
        Row {
            name: "on its way / same words typed while in flight -> new id, keeps newer draft on late settle",
            first: FirstSpec::existing(),
            state: FirstState::OnItsWay,
            change: Change::Nothing,
            expect: Expect {
                id: IdRel::New,
                chat: ChatRel::Same,
                sent_count: 1,
                agent: Some(ENGINE_AGENT),
                tier: Some(PermissionTier::Auto),
                delivery: PromptDelivery::Queue,
                draft_after: DraftAfter::NewerDraftProtected,
            },
        },
        Row {
            name: "on its way / tier changed to Ask while in flight -> new id, first keeps Auto, Ask survives",
            first: FirstSpec::existing(),
            state: FirstState::OnItsWay,
            change: Change::Tier(PermissionTier::Ask),
            expect: Expect {
                id: IdRel::New,
                chat: ChatRel::Same,
                sent_count: 1,
                agent: Some(ASK_AGENT),
                tier: Some(PermissionTier::Ask),
                delivery: PromptDelivery::Queue,
                draft_after: DraftAfter::NewerDraftProtected,
            },
        },
        Row {
            name: "on its way / agent picked while in flight -> new id, newer draft protected",
            first: FirstSpec::existing(),
            state: FirstState::OnItsWay,
            change: Change::AgentPicked("reviewer"),
            expect: Expect {
                id: IdRel::New,
                chat: ChatRel::Same,
                sent_count: 1,
                agent: Some("reviewer"),
                tier: Some(PermissionTier::Auto),
                delivery: PromptDelivery::Queue,
                draft_after: DraftAfter::NewerDraftProtected,
            },
        },
        Row {
            name: "on its way / text changed while in flight -> new id, newer draft protected",
            first: FirstSpec::existing(),
            state: FirstState::OnItsWay,
            change: Change::Text("乙"),
            expect: Expect {
                id: IdRel::New,
                chat: ChatRel::Same,
                sent_count: 1,
                agent: Some(ENGINE_AGENT),
                tier: Some(PermissionTier::Auto),
                delivery: PromptDelivery::Queue,
                draft_after: DraftAfter::NewerDraftProtected,
            },
        },
        Row {
            name: "on its way / attachment replaced while in flight -> new id, newer draft protected",
            first: FirstSpec::existing(),
            state: FirstState::OnItsWay,
            change: Change::AttachmentReplaced,
            expect: Expect {
                id: IdRel::New,
                chat: ChatRel::Same,
                sent_count: 1,
                agent: Some(ENGINE_AGENT),
                tier: Some(PermissionTier::Auto),
                delivery: PromptDelivery::Queue,
                draft_after: DraftAfter::NewerDraftProtected,
            },
        },
        // ── Admitted ───────────────────────────────────────────────────────────────────────
        Row {
            name: "admitted / same words sent again as new message -> new id",
            first: FirstSpec::existing(),
            state: FirstState::Admitted,
            change: Change::Nothing,
            expect: Expect {
                id: IdRel::New,
                chat: ChatRel::Same,
                sent_count: 2,
                agent: Some(ENGINE_AGENT),
                tier: Some(PermissionTier::Auto),
                delivery: PromptDelivery::Queue,
                draft_after: DraftAfter::Cleared,
            },
        },
        Row {
            name: "admitted / tier changed afterwards -> new id, new tier applies to next message",
            first: FirstSpec::existing(),
            state: FirstState::Admitted,
            change: Change::Tier(PermissionTier::FullUnsandboxed),
            expect: Expect {
                id: IdRel::New,
                chat: ChatRel::Same,
                sent_count: 2,
                agent: Some(UNSANDBOXED_AGENT),
                tier: Some(PermissionTier::FullUnsandboxed),
                delivery: PromptDelivery::Queue,
                draft_after: DraftAfter::Cleared,
            },
        },
        Row {
            name: "admitted / agent picked afterwards -> new id",
            first: FirstSpec::existing(),
            state: FirstState::Admitted,
            change: Change::AgentPicked("reviewer"),
            expect: Expect {
                id: IdRel::New,
                chat: ChatRel::Same,
                sent_count: 2,
                agent: Some("reviewer"),
                tier: Some(PermissionTier::Auto),
                delivery: PromptDelivery::Queue,
                draft_after: DraftAfter::Cleared,
            },
        },
        Row {
            name: "admitted / text changed afterwards -> new id",
            first: FirstSpec::existing(),
            state: FirstState::Admitted,
            change: Change::Text("乙"),
            expect: Expect {
                id: IdRel::New,
                chat: ChatRel::Same,
                sent_count: 2,
                agent: Some(ENGINE_AGENT),
                tier: Some(PermissionTier::Auto),
                delivery: PromptDelivery::Queue,
                draft_after: DraftAfter::Cleared,
            },
        },
        Row {
            name: "admitted / attachment replaced afterwards -> new id",
            first: FirstSpec::existing(),
            state: FirstState::Admitted,
            change: Change::AttachmentReplaced,
            expect: Expect {
                id: IdRel::New,
                chat: ChatRel::Same,
                sent_count: 2,
                agent: Some(ENGINE_AGENT),
                tier: Some(PermissionTier::Auto),
                delivery: PromptDelivery::Queue,
                draft_after: DraftAfter::Cleared,
            },
        },
        // ── Two changes at once ────────────────────────────────────────────────────────────
        Row {
            name: "two changes / tier + agent picked (Auto->Ask, None->reviewer) -> new id, Ask agent",
            first: FirstSpec::existing(),
            state: FirstState::UnknownStillUnknown,
            change: Change::TierAndAgentPicked(PermissionTier::Ask, "reviewer"),
            expect: Expect {
                id: IdRel::New,
                chat: ChatRel::Same,
                sent_count: 2,
                agent: Some(ASK_AGENT),
                tier: Some(PermissionTier::Ask),
                delivery: PromptDelivery::Queue,
                draft_after: DraftAfter::Cleared,
            },
        },
        Row {
            name: "two changes / tier + text (Auto->Ask, 甲->乙) -> new id, Ask agent",
            first: FirstSpec::existing(),
            state: FirstState::UnknownStillUnknown,
            change: Change::TierAndText(PermissionTier::Ask, "乙"),
            expect: Expect {
                id: IdRel::New,
                chat: ChatRel::Same,
                sent_count: 2,
                agent: Some(ASK_AGENT),
                tier: Some(PermissionTier::Ask),
                delivery: PromptDelivery::Queue,
                draft_after: DraftAfter::Cleared,
            },
        },
        Row {
            name: "two changes / delivery + attachment (Queue->Steer, +extra.csv) -> new id, Steer",
            first: FirstSpec::existing(),
            state: FirstState::UnknownStillUnknown,
            change: Change::DeliveryAndAttachment(PromptDelivery::Steer),
            expect: Expect {
                id: IdRel::New,
                chat: ChatRel::Same,
                sent_count: 2,
                agent: Some(ENGINE_AGENT),
                tier: Some(PermissionTier::Auto),
                delivery: PromptDelivery::Steer,
                draft_after: DraftAfter::Cleared,
            },
        },
    ];

    for row in &rows {
        run_row(row);
    }
}

/// Acceptance 3 & 4: when probing reveals the first attempt was already admitted, nothing is sent again,
/// and the tier changed afterwards applies to the next message. When nobody knows, nothing goes out by itself.
#[test]
fn admitted_is_only_followed_and_tier_change_counts_for_the_next_message() {
    let mut sessions = SessionService::new();
    let ids = SequentialIdMint::default();
    let chat = key(1, Some("ses_1"));
    let engine = ScriptedEngine::new([ambiguous(AmbiguousCause::Timeout)], ReconcileOutcome::StillUnknown);

    sessions.apply(Command::SelectTier { key: chat.clone(), tier: PermissionTier::Auto }).unwrap();
    sessions.apply(Command::EditDraft { key: chat.clone(), text: String::from("甲") }).unwrap();
    let first = sessions.submit_prompt(&chat, dir(), PromptOrigin::Composer, &engine, &ids).unwrap();
    let SubmitOutcome::Unconfirmed { message_id: first_id, .. } = first else { panic!("{first:?}") };
    assert_eq!(engine.sent_ids().len(), 1, "nothing goes out by itself while unknown");

    // Reconcile while still unknown: read-only check only, never resends.
    assert_eq!(sessions.reconcile(&first_id, &engine), Ok(ReconcileOutcome::StillUnknown));
    assert_eq!(engine.sent_ids().len(), 1);

    // User switches tier to Ask; engine now reveals the first attempt was already admitted.
    sessions.apply(Command::SelectTier { key: chat.clone(), tier: PermissionTier::Ask }).unwrap();
    engine.set_probe(ReconcileOutcome::Accepted);
    let follow = sessions.submit_prompt(&chat, dir(), PromptOrigin::Composer, &engine, &ids).unwrap();
    assert_eq!(follow, SubmitOutcome::Admitted { session_id: Some(session("ses_1")), message_id: first_id.clone() });
    assert_eq!(engine.sent_ids(), vec![first_id.clone()], "already admitted: not sent again");
    assert_eq!(
        sessions.snapshot().submitted_tier(&chat),
        Some(PermissionTier::Auto),
        "running step keeps Auto as submitted_tier"
    );
    assert_eq!(sessions.snapshot().tier(&chat), Some(PermissionTier::Ask), "Ask stays for the next message");
    assert_eq!(sessions.snapshot().chosen_tiers.get(&chat), Some(&PermissionTier::Ask));

    // Next message with the same words gets a new id and runs in Ask.
    sessions.apply(Command::EditDraft { key: chat.clone(), text: String::from("甲") }).unwrap();
    let next = sessions.submit_prompt(&chat, dir(), PromptOrigin::Composer, &engine, &ids).unwrap();
    let SubmitOutcome::Admitted { message_id: next_id, .. } = next else { panic!("{next:?}") };
    assert_ne!(next_id, first_id);
    let sent = engine.sent.lock().unwrap();
    assert_eq!((sent.len(), sent[1].agent.as_deref(), sent[1].tier), (2, Some(ASK_AGENT), Some(PermissionTier::Ask)));
}

/// Acceptance 5: a late answer for the first attempt settles only that message; it neither clears a newer
/// draft with the same text nor resets the tier picked since (even if a newer message bound another tier
/// and the user then picked the first attempt's tier again).
#[test]
fn a_late_answer_neither_clears_a_newer_same_text_draft_nor_resets_the_tier_picked_since() {
    // 1) Deleted and retyped same text + different tier picked since.
    let mut sessions = SessionService::new();
    let ids = SequentialIdMint::default();
    let chat = key(1, Some("ses_1"));
    let engine = ScriptedEngine::new([ambiguous(AmbiguousCause::Timeout)], ReconcileOutcome::StillUnknown);

    sessions.apply(Command::SelectTier { key: chat.clone(), tier: PermissionTier::Auto }).unwrap();
    sessions.apply(Command::EditDraft { key: chat.clone(), text: String::from("甲") }).unwrap();
    let SubmitOutcome::Unconfirmed { message_id: first_id, .. } =
        sessions.submit_prompt(&chat, dir(), PromptOrigin::Composer, &engine, &ids).unwrap()
    else {
        panic!("expected unconfirmed");
    };
    sessions.apply(Command::EditDraft { key: chat.clone(), text: String::new() }).unwrap();
    sessions.apply(Command::EditDraft { key: chat.clone(), text: String::from("甲") }).unwrap();
    sessions.apply(Command::SelectTier { key: chat.clone(), tier: PermissionTier::ReadOnly }).unwrap();

    sessions
        .apply(Command::AdmissionSettled { message_id: first_id.clone(), admission: PromptAdmission::Admitted })
        .unwrap();
    assert_eq!(sessions.snapshot().admitted.get(&session("ses_1")), Some(&vec![first_id]));
    assert_eq!(sessions.snapshot().drafts.get(&chat).map(|d| d.text.as_str()), Some("甲"));
    assert_eq!(sessions.snapshot().tier(&chat), Some(PermissionTier::ReadOnly));

    // 2) First attempt (Ask) timed out; second attempt (ReadOnly) admitted; user picks Ask again for a third
    // draft; late admission of first attempt must NOT drop the newly picked Ask back to ReadOnly.
    let mut sessions = SessionService::new();
    let chat = key(2, Some("ses_2"));
    let engine = ScriptedEngine::new(
        [ambiguous(AmbiguousCause::Timeout), PromptAdmission::Admitted],
        ReconcileOutcome::StillUnknown,
    );
    sessions.apply(Command::SelectTier { key: chat.clone(), tier: PermissionTier::Ask }).unwrap();
    sessions.apply(Command::EditDraft { key: chat.clone(), text: String::from("甲") }).unwrap();
    let SubmitOutcome::Unconfirmed { message_id: old_ask, .. } =
        sessions.submit_prompt(&chat, dir(), PromptOrigin::Composer, &engine, &ids).unwrap()
    else {
        panic!("expected unconfirmed");
    };
    sessions.apply(Command::SelectTier { key: chat.clone(), tier: PermissionTier::ReadOnly }).unwrap();
    sessions.apply(Command::EditDraft { key: chat.clone(), text: String::from("乙") }).unwrap();
    let second = sessions.submit_prompt(&chat, dir(), PromptOrigin::Composer, &engine, &ids).unwrap();
    assert!(matches!(second, SubmitOutcome::Admitted { .. }));
    assert_eq!(sessions.snapshot().tier(&chat), Some(PermissionTier::ReadOnly));

    // User chooses Ask again and types a newer draft with the same text "甲".
    sessions.apply(Command::SelectTier { key: chat.clone(), tier: PermissionTier::Ask }).unwrap();
    sessions.apply(Command::EditDraft { key: chat.clone(), text: String::from("甲") }).unwrap();

    // Late admission for `old_ask` arrives via reconcile / stream.
    sessions.settle_reconcile_probe(&old_ask, ReconcileOutcome::Accepted).unwrap();
    assert_eq!(sessions.snapshot().drafts.get(&chat).map(|d| d.text.as_str()), Some("甲"));
    assert_eq!(
        sessions.snapshot().tier(&chat),
        Some(PermissionTier::Ask),
        "late settlement of an older Ask message must not drop a newly chosen Ask back to ReadOnly"
    );

    // 3) In-flight first attempt settles late while a newer draft with the same text and a newer tier exist.
    let mut sessions = SessionService::new();
    let chat = key(3, Some("ses_3"));
    let engine = ScriptedEngine::new([], ReconcileOutcome::Absent);
    sessions.apply(Command::SelectTier { key: chat.clone(), tier: PermissionTier::FullUnsandboxed }).unwrap();
    sessions.apply(Command::EditDraft { key: chat.clone(), text: String::from("甲") }).unwrap();
    let prepared = sessions.prepare_prompt_submission(&chat, dir(), PromptOrigin::Composer, &ids).unwrap();
    let first_sub = prepared.submission().clone();
    sessions.begin_prompt_submission(prepared);
    sessions.apply(Command::EditDraft { key: chat.clone(), text: String::from("甲") }).unwrap();
    sessions.apply(Command::SelectTier { key: chat.clone(), tier: PermissionTier::Ask }).unwrap();
    let receipt: PromptReceipt = send_prepared(&engine, &first_sub, None);
    sessions.settle_prompt_submission(&first_sub.message_id, receipt).unwrap();
    assert_eq!(sessions.snapshot().drafts.get(&chat).map(|d| d.text.as_str()), Some("甲"));
    assert_eq!(sessions.snapshot().tier(&chat), Some(PermissionTier::Ask));
}

/// Finding 1: sent in FullUnsandboxed as a follow-up while a turn runs, answer lost, user picks Ask and
/// presses send; probe finds the queued prompt without resending -> `submitted_tier` stays FullUnsandboxed,
/// `chosen_tiers` keeps Ask, and `SendNow` asks the engine to switch to Ask before steering.
#[test]
fn probed_admitted_retry_keeps_old_submitted_tier_and_send_now_switches_to_chosen_tier() {
    use codepuppy_contracts::entities::InboxItemId;

    use super::timeline::live;
    use crate::SessionEffect;
    use crate::dock::{DockEffect, InboxEvent, QueuedPrompt};
    use crate::timeline::TimelineEvent;

    let mut sessions = SessionService::new();
    let ids = SequentialIdMint::default();
    let chat = key(1, Some("ses_1"));
    let ses = session("ses_1");
    let engine = ScriptedEngine::new([ambiguous(AmbiguousCause::Timeout)], ReconcileOutcome::StillUnknown);

    // Turn is running so follow-up is queued.
    sessions.apply_live_event(ses.clone(), live(1, 1, TimelineEvent::ExecutionStarted { turn_id: None }));
    sessions.apply(Command::SelectTier { key: chat.clone(), tier: PermissionTier::FullUnsandboxed }).unwrap();
    sessions.apply(Command::EditDraft { key: chat.clone(), text: String::from("甲") }).unwrap();
    let SubmitOutcome::Unconfirmed { message_id: first_id, .. } =
        sessions.submit_prompt(&chat, dir(), PromptOrigin::Composer, &engine, &ids).unwrap()
    else {
        panic!("expected unconfirmed");
    };

    // Engine actually queued `first_id` under FullUnsandboxed; user picks Ask and presses send.
    let item = InboxItemId::new(first_id.as_str()).unwrap();
    sessions.apply(Command::SelectTier { key: chat.clone(), tier: PermissionTier::Ask }).unwrap();
    engine.set_probe(ReconcileOutcome::Accepted);
    let follow = sessions.submit_prompt(&chat, dir(), PromptOrigin::Composer, &engine, &ids).unwrap();
    assert_eq!(follow, SubmitOutcome::Admitted { session_id: Some(ses.clone()), message_id: first_id });
    assert_eq!(engine.sent_ids().len(), 1, "found by probe; nothing sent a second time");
    assert_eq!(
        sessions.snapshot().submitted_tier(&chat),
        Some(PermissionTier::FullUnsandboxed),
        "admitted message actually ran/queued under FullUnsandboxed"
    );
    assert_eq!(sessions.snapshot().chosen_tiers.get(&chat), Some(&PermissionTier::Ask));
    assert_eq!(sessions.snapshot().tier(&chat), Some(PermissionTier::Ask));

    // Queued item appears in dock; pressing "send now" must switch the engine to Ask first.
    let queued =
        QueuedPrompt {
            id: item.clone(), text: String::from("甲"), files: Vec::new(), delivery: PromptDelivery::Queue
        };
    sessions.apply_live_event(ses, live(1, 2, TimelineEvent::Inbox(InboxEvent::Enqueued { item: queued })));
    sessions.take_effects();
    sessions.apply(Command::SendNow { key: chat, directory: dir(), item }).unwrap();
    let effects = sessions.take_effects();
    assert!(
        matches!(
            effects.as_slice(),
            [SessionEffect::Dock(DockEffect::SendNow(req))] if req.tier == Some(PermissionTier::Ask) && req.is_chosen
        ),
        "SendNow must carry the chosen Ask so engine switches off FullUnsandboxed: {effects:?}"
    );
}

/// Finding 4: attaching unread, sending before the read finishes (`revisions` empty), getting `Unconfirmed`,
/// and having the digest arrive late must treat the digest as "not known then", not "changed".
#[test]
fn a_late_arriving_attachment_digest_is_not_treated_as_a_change() {
    let mut sessions = SessionService::new();
    let ids = SequentialIdMint::default();
    let chat = key(1, Some("ses_1"));
    let url = String::from("file:///Users/a/project/clip.mp4");
    let engine = ScriptedEngine::new([ambiguous(AmbiguousCause::Timeout)], ReconcileOutcome::StillUnknown);

    sessions.apply(Command::SelectTier { key: chat.clone(), tier: PermissionTier::Auto }).unwrap();
    sessions.apply(Command::EditDraft { key: chat.clone(), text: String::from("甲") }).unwrap();
    sessions.apply(Command::AttachUnread { key: chat.clone(), attachment: attachment(&url) }).unwrap();
    let SubmitOutcome::Unconfirmed { message_id: first_id, .. } =
        sessions.submit_prompt(&chat, dir(), PromptOrigin::Composer, &engine, &ids).unwrap()
    else {
        panic!("expected unconfirmed");
    };

    // Digest finishes reading after the draft came back.
    sessions
        .apply(Command::AttachmentRead { key: chat.clone(), url: url.clone(), content: Some(digest(0x11).into()) })
        .unwrap();

    // Retry must keep the same message id and probe the old id first.
    let retried = sessions.submit_prompt(&chat, dir(), PromptOrigin::Composer, &engine, &ids).unwrap();
    assert_eq!(retried, SubmitOutcome::Admitted { session_id: Some(session("ses_1")), message_id: first_id.clone() });
    assert_eq!(engine.sent_ids(), vec![first_id.clone(), first_id.clone()], "late digest keeps same message id");
    assert!(
        engine.probed.lock().unwrap().iter().any(|(_, id)| id == &first_id),
        "old id must be probed before resending"
    );

    // Also: if the file really changes AFTER a known digest was sent, that still mints a new id.
    let engine2 = ScriptedEngine::new([ambiguous(AmbiguousCause::Timeout)], ReconcileOutcome::StillUnknown);
    let chat2 = key(2, Some("ses_2"));
    sessions.apply(Command::SelectTier { key: chat2.clone(), tier: PermissionTier::Auto }).unwrap();
    sessions.apply(Command::EditDraft { key: chat2.clone(), text: String::from("甲") }).unwrap();
    sessions
        .apply(Command::AttachToDraft { key: chat2.clone(), attachment: attachment(&url), content: Some(digest(0x11)) })
        .unwrap();
    let SubmitOutcome::Unconfirmed { message_id: second_first, .. } =
        sessions.submit_prompt(&chat2, dir(), PromptOrigin::Composer, &engine2, &ids).unwrap()
    else {
        panic!("expected unconfirmed");
    };
    sessions
        .apply(Command::AttachToDraft { key: chat2.clone(), attachment: attachment(&url), content: Some(digest(0x22)) })
        .unwrap();
    let SubmitOutcome::Admitted { message_id: changed_id, .. } =
        sessions.submit_prompt(&chat2, dir(), PromptOrigin::Composer, &engine2, &ids).unwrap()
    else {
        panic!("expected admitted");
    };
    assert_ne!(changed_id, second_first, "a genuinely changed revision still mints a new id");
}

/// A message waits. One with full access goes out after it and its answer is lost, so the engine may have switched the
/// chat to that. The user picks Ask and has the waiting one sent at once: the engine is asked to switch, and Ask is what
/// the next message goes out in, whatever became of the lost one.
#[test]
fn what_the_user_chose_since_an_unclear_attempt_counts_for_send_now_and_stays() {
    use codepuppy_contracts::entities::InboxItemId;

    use super::timeline::live;
    use crate::SessionEffect;
    use crate::dock::{DockEffect, InboxEvent, QueuedPrompt};
    use crate::timeline::TimelineEvent;

    let mut seen = Vec::new();
    for first in [PermissionTier::Auto, PermissionTier::Ask] {
        let mut sessions = SessionService::new();
        let ids = SequentialIdMint::default();
        let (chat, ses) = (key(1, Some("ses_1")), session("ses_1"));
        let answers = [PromptAdmission::Admitted, ambiguous(AmbiguousCause::Timeout)];
        let engine = ScriptedEngine::new(answers, ReconcileOutcome::StillUnknown);
        sessions.apply_live_event(ses.clone(), live(1, 1, TimelineEvent::ExecutionStarted { turn_id: None }));
        let send = |sessions: &mut SessionService, text: &str, tier| {
            sessions.apply(Command::SelectTier { key: chat.clone(), tier }).unwrap();
            sessions.apply(Command::EditDraft { key: chat.clone(), text: text.to_owned() }).unwrap();
            sessions.submit_prompt(&chat, dir(), PromptOrigin::Composer, &engine, &ids).unwrap()
        };
        let SubmitOutcome::Admitted { message_id: waits, .. } = send(&mut sessions, "waits", first) else { panic!() };
        let item = InboxItemId::new(waits.as_str()).unwrap();
        let queued = QueuedPrompt {
            id: item.clone(),
            text: String::from("waits"),
            files: Vec::new(),
            delivery: PromptDelivery::Queue,
        };
        sessions.apply_live_event(ses, live(1, 2, TimelineEvent::Inbox(InboxEvent::Enqueued { item: queued })));
        let lost = send(&mut sessions, "lost", PermissionTier::FullUnsandboxed);
        assert!(matches!(lost, SubmitOutcome::Unconfirmed { .. }), "{lost:?}");
        sessions.apply(Command::SelectTier { key: chat.clone(), tier: PermissionTier::Ask }).unwrap();
        sessions.take_effects();
        sessions.apply(Command::SendNow { key: chat.clone(), directory: dir(), item }).unwrap();
        let effects = sessions.take_effects();
        let [SessionEffect::Dock(DockEffect::SendNow(request))] = effects.as_slice() else { panic!("{effects:?}") };
        let told = (request.tier, request.is_chosen);
        sessions.apply(Command::SendNowAnswered { request: request.clone(), result: Ok(()) }).unwrap();
        seen.push((first, told, sessions.snapshot().tier(&chat)));
    }
    let ask = Some(PermissionTier::Ask);
    assert_eq!(seen, [PermissionTier::Auto, PermissionTier::Ask].map(|first| (first, (ask, true), ask)));
}

/// One function answers which tier the engine may be in (wider tier assumed across unanswered sends),
/// governing send, go back (revert + re-send), and a queued message that starts by itself.
#[test]
fn wider_tier_is_assumed_for_unanswered_sends_across_send_revert_and_queued_auto_start() {
    use codepuppy_contracts::entities::InboxItemId;

    use super::timeline::{generation, live, pid};
    use crate::dock::{InboxEvent, QueuedPrompt};
    use crate::timeline::{
        EventSeq, HistoryExecution, HistoryMessage, HistoryPart, HistorySnapshot, MessageFacts, MessageRole,
        PartPayload, TextPart, TimelineEvent,
    };

    // 1) Queued message that may start by itself: admitted FullUnsandboxed + lost Ask -> engine may still
    // be in FullUnsandboxed (wider), so `submitted_tier` stays FullUnsandboxed while `tier` shows Ask.
    {
        let mut sessions = SessionService::new();
        let ids = SequentialIdMint::default();
        let (chat, ses) = (key(1, Some("ses_1")), session("ses_1"));
        let engine = ScriptedEngine::new(
            [PromptAdmission::Admitted, ambiguous(AmbiguousCause::Timeout)],
            ReconcileOutcome::StillUnknown,
        );
        sessions.apply_live_event(ses.clone(), live(1, 1, TimelineEvent::ExecutionStarted { turn_id: None }));
        sessions.apply(Command::SelectTier { key: chat.clone(), tier: PermissionTier::FullUnsandboxed }).unwrap();
        sessions.apply(Command::EditDraft { key: chat.clone(), text: String::from("waits") }).unwrap();
        let SubmitOutcome::Admitted { message_id: waits, .. } =
            sessions.submit_prompt(&chat, dir(), PromptOrigin::Composer, &engine, &ids).unwrap()
        else {
            panic!()
        };
        let item = InboxItemId::new(waits.as_str()).unwrap();
        let queued = QueuedPrompt {
            id: item.clone(),
            text: String::from("waits"),
            files: Vec::new(),
            delivery: PromptDelivery::Queue,
        };
        sessions.apply_live_event(ses.clone(), live(1, 2, TimelineEvent::Inbox(InboxEvent::Enqueued { item: queued })));
        sessions.apply(Command::SelectTier { key: chat.clone(), tier: PermissionTier::Ask }).unwrap();
        sessions.apply(Command::EditDraft { key: chat.clone(), text: String::from("lost ask") }).unwrap();
        assert!(matches!(
            sessions.submit_prompt(&chat, dir(), PromptOrigin::Composer, &engine, &ids).unwrap(),
            SubmitOutcome::Unconfirmed { .. }
        ));
        assert_eq!(
            sessions.snapshot().submitted_tier(&chat),
            Some(PermissionTier::FullUnsandboxed),
            "lost narrower Ask must not hide that engine may still be in FullUnsandboxed"
        );
        assert_eq!(sessions.snapshot().tier(&chat), Some(PermissionTier::Ask));
        // If `waits` starts by itself without Ask ever being confirmed, `submitted_tier` stays FullUnsandboxed
        // and `tier` keeps Ask for the next send.
        sessions.apply_live_event(ses.clone(), live(1, 3, TimelineEvent::Inbox(InboxEvent::Delivered { id: item })));
        sessions.apply_live_event(
            ses,
            live(1, 4, TimelineEvent::MessageStarted { message_id: waits, role: MessageRole::User, turn_id: None }),
        );
        assert_eq!(sessions.snapshot().submitted_tier(&chat), Some(PermissionTier::FullUnsandboxed));
        assert_eq!(sessions.snapshot().tier(&chat), Some(PermissionTier::Ask));
    }

    // 2) Cross-window unanswered FullUnsandboxed -> Send in Auto from another window must still switch engine.
    {
        let mut sessions = SessionService::new();
        let ids = SequentialIdMint::default();
        let (w1, w2) = (key(1, Some("ses_2")), key(2, Some("ses_2")));
        let engine = ScriptedEngine::new(
            [PromptAdmission::Admitted, ambiguous(AmbiguousCause::Timeout), PromptAdmission::Admitted],
            ReconcileOutcome::StillUnknown,
        );
        sessions.apply(Command::SelectTier { key: w1.clone(), tier: PermissionTier::Auto }).unwrap();
        sessions.apply(Command::EditDraft { key: w1.clone(), text: String::from("first") }).unwrap();
        sessions.submit_prompt(&w1, dir(), PromptOrigin::Composer, &engine, &ids).unwrap();

        sessions.apply(Command::SelectTier { key: w2.clone(), tier: PermissionTier::FullUnsandboxed }).unwrap();
        sessions.apply(Command::EditDraft { key: w2.clone(), text: String::from("lost full") }).unwrap();
        let SubmitOutcome::Unconfirmed { message_id: lost_full, .. } =
            sessions.submit_prompt(&w2, dir(), PromptOrigin::Composer, &engine, &ids).unwrap()
        else {
            panic!()
        };

        assert_eq!(
            sessions.snapshot().submitted_tier(&w1),
            Some(PermissionTier::FullUnsandboxed),
            "unanswered FullUnsandboxed from another window counts for this session"
        );
        sessions.apply(Command::SelectTier { key: w1.clone(), tier: PermissionTier::Auto }).unwrap();
        sessions.apply(Command::EditDraft { key: w1.clone(), text: String::from("next auto") }).unwrap();
        sessions.submit_prompt(&w1, dir(), PromptOrigin::Composer, &engine, &ids).unwrap();
        assert_eq!(
            engine.sent.lock().unwrap().last().unwrap().agent.as_deref(),
            Some(ENGINE_AGENT),
            "must explicitly name build to switch away from possibly-taken FullUnsandboxed"
        );
        assert_eq!(sessions.snapshot().submitted_tier(&w1), Some(PermissionTier::Auto));
        // Late admission of the earlier lost FullUnsandboxed attempt must not roll back Auto.
        sessions.settle_reconcile_probe(&lost_full, ReconcileOutcome::Accepted).unwrap();
        assert_eq!(sessions.snapshot().submitted_tier(&w1), Some(PermissionTier::Auto));
        assert_eq!(sessions.snapshot().tier(&w1), Some(PermissionTier::Auto));
    }

    // 3) Go back (edit_message / Revert) then re-send after an unanswered FullUnsandboxed send.
    {
        let mut sessions = SessionService::new();
        let ids = SequentialIdMint::default();
        let (chat, ses) = (key(1, Some("ses_3")), session("ses_3"));
        let msg_1 = MessageId::new("msg_000000000001").unwrap();
        let history = HistorySnapshot {
            generation: generation(1),
            seq: EventSeq::new(5),
            messages: vec![HistoryMessage {
                id: msg_1.clone(),
                role: MessageRole::User,
                turn_id: None,
                facts: MessageFacts::default(),
                parts: vec![HistoryPart {
                    id: pid("msg_1:text"),
                    payload: PartPayload::Text(TextPart { text: String::from("orig") }),
                }],
            }],
            execution: HistoryExecution::Idle,
            inbox: Vec::new(),
            checkpoint: None,
            last_agent: Some(crate::LastAgent { message_id: msg_1.clone(), agent: None }),
            last_model: None,
        };
        sessions.apply_history(ses.clone(), history).unwrap();
        let engine = ScriptedEngine::new(
            [ambiguous(AmbiguousCause::Timeout), PromptAdmission::Admitted],
            ReconcileOutcome::StillUnknown,
        );
        sessions.apply(Command::SelectTier { key: chat.clone(), tier: PermissionTier::FullUnsandboxed }).unwrap();
        sessions.apply(Command::EditDraft { key: chat.clone(), text: String::from("lost full") }).unwrap();
        assert!(matches!(
            sessions.submit_prompt(&chat, dir(), PromptOrigin::Composer, &engine, &ids).unwrap(),
            SubmitOutcome::Unconfirmed { .. }
        ));
        assert!(sessions.edit_message(&chat, &msg_1, |p| format!("file:///{p}")).is_some());
        sessions.apply(Command::CheckpointAnswered { session: ses, result: Ok(()) }).unwrap();
        sessions.apply(Command::SelectTier { key: chat.clone(), tier: PermissionTier::Auto }).unwrap();
        sessions.submit_prompt(&chat, dir(), PromptOrigin::Composer, &engine, &ids).unwrap();
        assert_eq!(
            engine.sent.lock().unwrap().last().unwrap().agent.as_deref(),
            Some(ENGINE_AGENT),
            "re-sending an edited message after a lost FullUnsandboxed must still switch engine to Auto"
        );
        assert_eq!(sessions.snapshot().submitted_tier(&chat), Some(PermissionTier::Auto));
    }

    // 4) Compact after an unanswered FullUnsandboxed send: requests user's choice (`Ask`), does NOT confirm
    // on failure, confirms on Ok(()), and late admission of the earlier lost send cannot roll Ask back.
    {
        let mut sessions = SessionService::new();
        let ids = SequentialIdMint::default();
        let (chat, ses) = (key(1, Some("ses_4")), session("ses_4"));
        let engine = ScriptedEngine::new(
            [PromptAdmission::Admitted, ambiguous(AmbiguousCause::Timeout)],
            ReconcileOutcome::StillUnknown,
        );
        sessions.apply(Command::SelectTier { key: chat.clone(), tier: PermissionTier::Auto }).unwrap();
        sessions.apply(Command::EditDraft { key: chat.clone(), text: String::from("one") }).unwrap();
        sessions.submit_prompt(&chat, dir(), PromptOrigin::Composer, &engine, &ids).unwrap();

        sessions.apply(Command::SelectTier { key: chat.clone(), tier: PermissionTier::FullUnsandboxed }).unwrap();
        sessions.apply(Command::EditDraft { key: chat.clone(), text: String::from("lost full") }).unwrap();
        let SubmitOutcome::Unconfirmed { message_id: lost_full, .. } =
            sessions.submit_prompt(&chat, dir(), PromptOrigin::Composer, &engine, &ids).unwrap()
        else {
            panic!()
        };
        sessions.apply(Command::SelectTier { key: chat.clone(), tier: PermissionTier::Ask }).unwrap();
        assert_eq!(sessions.snapshot().submitted_tier(&chat), Some(PermissionTier::FullUnsandboxed));

        let control = sessions.compact_chat(&chat, dir()).unwrap();
        assert_eq!(
            control,
            crate::EngineControl::Compact { session: ses.clone(), directory: dir(), tier: Some(PermissionTier::Ask) }
        );
        // Failed compact keeps the wider possible tier and does not drop the user's choice.
        sessions
            .apply(Command::CompactAnswered {
                session: ses.clone(),
                tier: Some(PermissionTier::Ask),
                result: Err(crate::ControlFailure::Refused),
            })
            .unwrap();
        assert_eq!(sessions.snapshot().submitted_tier(&chat), Some(PermissionTier::FullUnsandboxed));
        assert_eq!(sessions.snapshot().tier(&chat), Some(PermissionTier::Ask));

        // Succeeded compact confirms Ask; late admission of the earlier lost FullUnsandboxed cannot roll it back.
        let control = sessions.compact_chat(&chat, dir()).unwrap();
        assert_eq!(
            control,
            crate::EngineControl::Compact { session: ses.clone(), directory: dir(), tier: Some(PermissionTier::Ask) }
        );
        sessions
            .apply(Command::CompactAnswered { session: ses, tier: Some(PermissionTier::Ask), result: Ok(()) })
            .unwrap();
        assert_eq!(sessions.snapshot().submitted_tier(&chat), Some(PermissionTier::Ask));
        assert_eq!(sessions.snapshot().tier(&chat), Some(PermissionTier::Ask));
        sessions.settle_reconcile_probe(&lost_full, ReconcileOutcome::Accepted).unwrap();
        assert_eq!(sessions.snapshot().submitted_tier(&chat), Some(PermissionTier::Ask));
        assert_eq!(sessions.snapshot().tier(&chat), Some(PermissionTier::Ask));
    }
}

/// What came back is the message it was for as long as the user changes nothing the engine is told with it, whichever
/// window or run sends it again: how often that is, the engine takes it once. One that was changed is another message,
/// also when that was undone since, and the first is asked for before.
#[test]
fn what_came_back_is_the_same_message_until_it_is_changed() {
    type Does = fn(&mut SessionService, &DraftKey);
    let says = |sessions: &mut SessionService, chat: &DraftKey, text: &str| {
        sessions.apply(Command::EditDraft { key: chat.clone(), text: text.to_owned() }).unwrap();
    };
    const FILE: &str = "file:///Users/a/project/a.csv";
    const OTHER: &str = "file:///Users/a/project/b.csv";
    fn attaches(sessions: &mut SessionService, chat: &DraftKey, url: &str) {
        let attach =
            Command::AttachToDraft { key: chat.clone(), attachment: attachment(url), content: Some(digest(1)) };
        sessions.apply(attach).unwrap();
    }
    fn picks(sessions: &mut SessionService, chat: &DraftKey, agent: Option<&str>) {
        sessions.apply(Command::SetDraftAgent { key: chat.clone(), agent: agent.map(str::to_owned) }).unwrap();
    }
    fn runs_on(sessions: &mut SessionService, chat: &DraftKey, model: &str) {
        let (key, model) = (chat.clone(), Some(model_ref("deepseek", model)));
        sessions.apply(Command::SetDraftModel { key, model, variant: None }).unwrap();
    }
    fn in_tier(sessions: &mut SessionService, chat: &DraftKey, tier: PermissionTier) {
        sessions.apply(Command::SelectTier { key: chat.clone(), tier }).unwrap();
    }
    let rows: [(&str, bool, Does); 9] = [
        ("nothing", true, |_, _| {}),
        ("a tier, and the one before", true, |sessions, chat| {
            in_tier(sessions, chat, PermissionTier::ReadOnly);
            in_tier(sessions, chat, PermissionTier::Auto);
        }),
        ("the file it has, the model and the agent it goes to", true, |sessions, chat| {
            attaches(sessions, chat, FILE);
            runs_on(sessions, chat, "v4");
            picks(sessions, chat, Some("reviewer"));
        }),
        ("a file that is taken away again", false, |sessions, chat| {
            attaches(sessions, chat, OTHER);
            sessions.apply(Command::RemoveDraftAttachment { key: chat.clone(), url: OTHER.into() }).unwrap();
        }),
        ("a comment that is taken away again", false, |sessions, chat| {
            let id = sessions.comment(chat, commented_line("src/a.rs"), String::from("看这里"));
            sessions.remove_comment(chat, id);
        }),
        ("another agent, and the one before", false, |sessions, chat| {
            picks(sessions, chat, None);
            picks(sessions, chat, Some("reviewer"));
        }),
        // Which one it goes out on counts, and that is known at the press.
        ("another model, and the one before", true, |sessions, chat| {
            runs_on(sessions, chat, "v5");
            runs_on(sessions, chat, "v4");
        }),
        ("another model", false, |sessions, chat| runs_on(sessions, chat, "v5")),
        ("a line that is taken away again", false, |sessions, chat| {
            for text in ["甲\n\n乙", "甲"] {
                sessions.apply(Command::EditDraft { key: chat.clone(), text: text.to_owned() }).unwrap();
            }
        }),
    ];
    let chat = key(1, Some("ses_1"));
    let shows = |sessions: &mut SessionService, chat: &DraftKey| {
        sessions.apply(Command::ChatShown { key: chat.clone() }).unwrap();
    };
    for (what, is_same, change) in rows {
        for place in ["the same window", "another window that has it too", "the next run"] {
            let (mut sessions, ids) = (SessionService::new(), SequentialIdMint::default());
            sessions.apply(Command::UnsentRead { texts: crate::unsent::UnsentTexts::default() }).unwrap();
            let answers = [ambiguous(AmbiguousCause::Timeout), ambiguous(AmbiguousCause::Timeout)];
            let engine = ScriptedEngine::new(answers, ReconcileOutcome::StillUnknown);
            in_tier(&mut sessions, &chat, PermissionTier::Auto);
            says(&mut sessions, &chat, "甲");
            attaches(&mut sessions, &chat, FILE);
            runs_on(&mut sessions, &chat, "v4");
            picks(&mut sessions, &chat, Some("reviewer"));
            sessions.submit_prompt(&chat, dir(), PromptOrigin::Composer, &engine, &ids).unwrap();
            let first = engine.sent_ids()[0].clone();
            let from = match place {
                "the same window" => chat.clone(),
                place => {
                    let from = key(2, Some("ses_1"));
                    if place == "the next run" {
                        sessions.keep_drafts();
                        let texts = crate::unsent::UnsentTexts::decode(&sessions.snapshot().unsent.encode()).unwrap();
                        sessions = SessionService::new();
                        sessions.apply(Command::UnsentRead { texts }).unwrap();
                    }
                    shows(&mut sessions, &from);
                    from
                }
            };
            change(&mut sessions, &from);
            for times in 1..=2 {
                sessions.submit_prompt(&from, dir(), PromptOrigin::Composer, &engine, &ids).unwrap();
                let sent = engine.sent.lock().unwrap();
                let last = sent.last().unwrap();
                assert_eq!((sent.len(), last.text.as_str(), last.parts.len()), (1 + times, "甲", 1), "{what}, {place}");
                assert_eq!(last.message_id == first, is_same, "{what}, {place}: {times}");
                assert_eq!(last.message_id, sent[1].message_id, "{what}, {place}: once more it is that one");
                let asked = engine.probed.lock().unwrap().iter().filter(|(_, id)| *id == first).count();
                assert!(asked > times, "{what}, {place}: asked for before");
            }
        }
    }
}
