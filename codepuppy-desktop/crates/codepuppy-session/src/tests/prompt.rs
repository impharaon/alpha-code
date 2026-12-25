//! `promptSubmission` semantics (U-39, design §4.12): unchanged destination, content, attachment
//! revisions and user-picked agent reuse the ids while refreshing delivery, tier and tier-derived
//! execution agent; any content or picked-agent change mints a new message id.

use std::collections::BTreeMap;

use codepuppy_contracts::entities::{CanonicalDirectory, IdError, MessageId, PartId, RequestId, SessionId, WindowId};
use codepuppy_contracts::models::{EngineModelRef, ModelId, ProviderId, ReasoningVariantId};
use codepuppy_contracts::permissions::{ASK_AGENT, PermissionTier, READONLY_AGENT};
use codepuppy_contracts::ports::{IdMintPort, SequentialIdMint};
use codepuppy_contracts::primitives::{LeaseId, Sha256Digest};
use codepuppy_contracts::session::{PromptDelivery, PromptPartSnapshotV1, PromptSubmissionSnapshot};

use super::{dir, session};
use crate::prompt::{PreviousSubmission, PromptInput, PromptOrigin, prepare_submission};

fn input(session_id: Option<&str>) -> PromptInput {
    PromptInput {
        directory: dir(),
        session_id: session_id.map(session),
        origin: PromptOrigin::Composer,
        text: String::from("帮我重构这个函数，保持行为不变 🚀"),
        parts: vec![PromptPartSnapshotV1::File {
            mime: String::from("image/png"),
            url: String::from("file:///tmp/截图.png"),
            filename: Some(String::from("截图.png")),
        }],
        picked_agent: Some(String::from("build")),
        agent: Some(String::from("build")),
        tier: Some(PermissionTier::Auto),
        model: Some(EngineModelRef {
            provider_id: ProviderId::new("deepseek-byok").unwrap(),
            model_id: ModelId::new("v4").unwrap(),
        }),
        variant: Some(ReasoningVariantId::new("高").unwrap()),
        attachment_revisions: BTreeMap::from([(
            String::from("file:///tmp/截图.png"),
            Sha256Digest::from_bytes([0x11; 32]),
        )]),
    }
}

fn prev<'a>(
    snapshot: &'a PromptSubmissionSnapshot,
    picked_agent: Option<&'a str>,
    attachment_revisions: &'a BTreeMap<String, Sha256Digest>,
) -> PreviousSubmission<'a> {
    PreviousSubmission { snapshot, picked_agent, attachment_revisions }
}

#[test]
fn ordinary_send_queues_and_dock_insert_steers() {
    let ids = SequentialIdMint::default();
    let queued = prepare_submission(None, input(Some("ses_a")), &ids).unwrap();
    assert_eq!(queued.delivery, PromptDelivery::Queue);
    let steer = PromptInput { origin: PromptOrigin::DockImmediateInsert, ..input(Some("ses_a")) };
    assert_eq!(prepare_submission(None, steer, &ids).unwrap().delivery, PromptDelivery::Steer);
}

#[test]
fn a_followup_send_carries_the_users_followup_preference() {
    let ids = SequentialIdMint::default();
    for followup in [PromptDelivery::Queue, PromptDelivery::Steer] {
        let origin = PromptOrigin::for_followup(followup);
        assert_eq!(origin.delivery(), followup);
        let next = PromptInput { origin, ..input(Some("ses_a")) };
        assert_eq!(prepare_submission(None, next, &ids).unwrap().delivery, followup);
    }
}

#[test]
fn unchanged_content_reuses_session_and_message_ids() {
    let ids = SequentialIdMint::default();
    let base = input(Some("ses_a"));
    let first = prepare_submission(None, base.clone(), &ids).unwrap();
    let again = prepare_submission(
        Some(prev(&first, base.picked_agent.as_deref(), &base.attachment_revisions)),
        base.clone(),
        &ids,
    )
    .unwrap();
    assert_eq!(again, first);
    // A digest that was not known when the earlier attempt was sent (`{}`) is "not known then",
    // not "changed" when it arrives later.
    let unread = PromptInput { attachment_revisions: BTreeMap::new(), ..input(Some("ses_a")) };
    let first_unread = prepare_submission(None, unread.clone(), &ids).unwrap();
    let late_rev = prepare_submission(
        Some(prev(&first_unread, unread.picked_agent.as_deref(), &unread.attachment_revisions)),
        input(Some("ses_a")),
        &ids,
    )
    .unwrap();
    assert_eq!(late_rev.message_id, first_unread.message_id);
}

#[test]
fn every_content_field_change_mints_a_new_message_id() {
    let ids = SequentialIdMint::default();
    let base = input(Some("ses_a"));
    let first = prepare_submission(None, base.clone(), &ids).unwrap();
    let rev = BTreeMap::from([(String::from("file:///tmp/截图.png"), Sha256Digest::from_bytes([0x22; 32]))]);
    let changes: Vec<(&str, PromptInput)> = vec![
        (
            "directory",
            PromptInput { directory: CanonicalDirectory::new("/Users/a/other").unwrap(), ..input(Some("ses_a")) },
        ),
        ("session", input(Some("ses_b"))),
        ("text", PromptInput { text: String::from("帮我重构这个函数"), ..input(Some("ses_a")) }),
        ("parts", PromptInput { parts: Vec::new(), ..input(Some("ses_a")) }),
        ("attachment_revision", PromptInput { attachment_revisions: rev, ..input(Some("ses_a")) }),
        (
            "attachment_revision_missing_after_known",
            PromptInput { attachment_revisions: BTreeMap::new(), ..input(Some("ses_a")) },
        ),
        ("picked_agent_cleared", PromptInput { picked_agent: None, ..input(Some("ses_a")) }),
        (
            "picked_agent_changed_same_execution_agent",
            PromptInput {
                picked_agent: Some(String::from("reviewer")),
                agent: Some(String::from("build")),
                ..input(Some("ses_a"))
            },
        ),
        (
            "model",
            PromptInput {
                model: Some(EngineModelRef {
                    provider_id: ProviderId::new("codepuppy").unwrap(),
                    model_id: ModelId::new("v4").unwrap(),
                }),
                ..input(Some("ses_a"))
            },
        ),
        ("variant", PromptInput { variant: Some(ReasoningVariantId::new("低").unwrap()), ..input(Some("ses_a")) }),
    ];
    let previous = prev(&first, base.picked_agent.as_deref(), &base.attachment_revisions);
    for (field, changed) in changes {
        let next = prepare_submission(Some(previous), changed, &ids).unwrap();
        assert_ne!(next.message_id, first.message_id, "{field}");
    }
}

/// The message may be there already, so it stays the same one, and runs in the tier and execution
/// agent of now (U-39, design §4.12).
#[test]
fn a_repeated_message_says_the_tier_and_execution_agent_of_now() {
    let ids = SequentialIdMint::default();
    let first_input = PromptInput { picked_agent: None, agent: None, tier: None, ..input(Some("ses_a")) };
    let first = prepare_submission(None, first_input.clone(), &ids).unwrap();
    let previous = prev(&first, first_input.picked_agent.as_deref(), &first_input.attachment_revisions);
    for (tier, exec_agent) in [
        (Some(PermissionTier::Ask), Some(ASK_AGENT)),
        (Some(PermissionTier::ReadOnly), Some(READONLY_AGENT)),
        (Some(PermissionTier::Auto), Some("build")),
    ] {
        let next_input =
            PromptInput { picked_agent: None, agent: exec_agent.map(str::to_owned), tier, ..input(Some("ses_a")) };
        let next = prepare_submission(Some(previous), next_input, &ids).unwrap();
        assert_eq!((next.message_id, next.tier, next.agent.as_deref()), (first.message_id.clone(), tier, exec_agent));
    }
}

#[test]
fn delivery_change_alone_keeps_the_message_id() {
    let ids = SequentialIdMint::default();
    let base = input(Some("ses_a"));
    let first = prepare_submission(None, base.clone(), &ids).unwrap();
    let steer = PromptInput { origin: PromptOrigin::DockImmediateInsert, ..input(Some("ses_a")) };
    let previous = prev(&first, base.picked_agent.as_deref(), &base.attachment_revisions);
    let next = prepare_submission(Some(previous), steer, &ids).unwrap();
    assert_eq!(next.message_id, first.message_id);
    assert_eq!(next.delivery, PromptDelivery::Steer);
}

#[test]
fn new_session_mints_a_session_id_and_keeps_it_while_the_directory_is_unchanged() {
    let ids = SequentialIdMint::default();
    let base = input(None);
    let first = prepare_submission(None, base.clone(), &ids).unwrap();
    let minted = first.session_id.clone().unwrap();
    let previous = prev(&first, base.picked_agent.as_deref(), &base.attachment_revisions);
    let again = prepare_submission(Some(previous), input(None), &ids).unwrap();
    assert_eq!((again.session_id, again.message_id), (Some(minted.clone()), first.message_id.clone()));
    // Edited content: new message id, same pending session (an unconfirmed creation is reused).
    let edited =
        prepare_submission(Some(previous), PromptInput { text: String::from("改"), ..input(None) }, &ids).unwrap();
    assert_ne!(edited.message_id, first.message_id);
    assert_eq!(edited.session_id, Some(minted.clone()));
    // Another directory abandons the pending session and mints a fresh one.
    let moved = PromptInput { directory: CanonicalDirectory::new("/Users/a/other").unwrap(), ..input(None) };
    let moved = prepare_submission(Some(previous), moved, &ids).unwrap();
    assert_ne!(moved.session_id, Some(minted));
    assert_ne!(moved.message_id, first.message_id);
}

/// A mint that fails, as a malformed port would.
struct BrokenMint;

impl IdMintPort for BrokenMint {
    fn mint_session_id(&self) -> Result<SessionId, IdError> {
        Err(IdError::Malformed)
    }
    fn mint_message_id(&self) -> Result<MessageId, IdError> {
        Err(IdError::Malformed)
    }
    fn mint_part_id(&self) -> Result<PartId, IdError> {
        Err(IdError::Malformed)
    }
    fn mint_request_id(&self) -> Result<RequestId, IdError> {
        Err(IdError::Malformed)
    }
    fn mint_window_id(&self) -> WindowId {
        WindowId::new(0)
    }
    fn mint_lease_id(&self) -> LeaseId {
        LeaseId::new(0)
    }
}

#[test]
fn mint_failure_is_reported_not_hidden() {
    assert_eq!(prepare_submission(None, input(Some("ses_a")), &BrokenMint), Err(IdError::Malformed));
}
