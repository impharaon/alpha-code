//! `promptSubmission` semantics: unchanged content reuses the ids, any change mints a new
//! message id; ordinary sends queue, dock inserts steer.

use codepuppy_contracts::entities::{CanonicalDirectory, IdError, MessageId, PartId, RequestId, SessionId, WindowId};
use codepuppy_contracts::models::{EngineModelRef, ModelId, ProviderId, ReasoningVariantId};
use codepuppy_contracts::permissions::PermissionTier;
use codepuppy_contracts::ports::{IdMintPort, SequentialIdMint};
use codepuppy_contracts::primitives::LeaseId;
use codepuppy_contracts::session::{PromptDelivery, PromptPartSnapshotV1};

use super::{dir, session};
use crate::prompt::{PromptInput, PromptOrigin, prepare_submission};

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
        agent: Some(String::from("build")),
        tier: Some(PermissionTier::Auto),
        model: Some(EngineModelRef {
            provider_id: ProviderId::new("deepseek-byok").unwrap(),
            model_id: ModelId::new("v4").unwrap(),
        }),
        variant: Some(ReasoningVariantId::new("高").unwrap()),
    }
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
    let first = prepare_submission(None, input(Some("ses_a")), &ids).unwrap();
    let again = prepare_submission(Some(&first), input(Some("ses_a")), &ids).unwrap();
    assert_eq!(again, first);
    assert_eq!(again.text, "帮我重构这个函数，保持行为不变 🚀", "UTF-8 text is kept byte for byte");
}

#[test]
fn every_content_field_change_mints_a_new_message_id() {
    let ids = SequentialIdMint::default();
    let first = prepare_submission(None, input(Some("ses_a")), &ids).unwrap();
    let changes: Vec<(&str, PromptInput)> = vec![
        (
            "directory",
            PromptInput { directory: CanonicalDirectory::new("/Users/a/other").unwrap(), ..input(Some("ses_a")) },
        ),
        ("session", input(Some("ses_b"))),
        ("text", PromptInput { text: String::from("帮我重构这个函数"), ..input(Some("ses_a")) }),
        ("parts", PromptInput { parts: Vec::new(), ..input(Some("ses_a")) }),
        ("agent", PromptInput { agent: None, ..input(Some("ses_a")) }),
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
    for (field, changed) in changes {
        let next = prepare_submission(Some(&first), changed, &ids).unwrap();
        assert_ne!(next.message_id, first.message_id, "{field}");
    }
}

/// The message may be there already, so it stays the same one, and runs in the tier its chat shows by now.
#[test]
fn a_repeated_message_says_the_tier_of_now() {
    let ids = SequentialIdMint::default();
    let unknown = PromptInput { tier: None, ..input(Some("ses_a")) };
    let first = prepare_submission(None, unknown, &ids).unwrap();
    let next = prepare_submission(Some(&first), input(Some("ses_a")), &ids).unwrap();
    assert_eq!((next.message_id, next.tier), (first.message_id, Some(PermissionTier::Auto)));
}

#[test]
fn delivery_change_alone_keeps_the_message_id() {
    let ids = SequentialIdMint::default();
    let first = prepare_submission(None, input(Some("ses_a")), &ids).unwrap();
    let steer = PromptInput { origin: PromptOrigin::DockImmediateInsert, ..input(Some("ses_a")) };
    let next = prepare_submission(Some(&first), steer, &ids).unwrap();
    assert_eq!(next.message_id, first.message_id);
    assert_eq!(next.delivery, PromptDelivery::Steer);
}

#[test]
fn new_session_mints_a_session_id_and_keeps_it_while_the_directory_is_unchanged() {
    let ids = SequentialIdMint::default();
    let first = prepare_submission(None, input(None), &ids).unwrap();
    let minted = first.session_id.clone().unwrap();
    let again = prepare_submission(Some(&first), input(None), &ids).unwrap();
    assert_eq!((again.session_id, again.message_id), (Some(minted.clone()), first.message_id.clone()));
    // Edited content: new message id, same pending session (an unconfirmed creation is reused).
    let edited =
        prepare_submission(Some(&first), PromptInput { text: String::from("改"), ..input(None) }, &ids).unwrap();
    assert_ne!(edited.message_id, first.message_id);
    assert_eq!(edited.session_id, Some(minted.clone()));
    // Another directory abandons the pending session and mints a fresh one.
    let moved = PromptInput { directory: CanonicalDirectory::new("/Users/a/other").unwrap(), ..input(None) };
    let moved = prepare_submission(Some(&first), moved, &ids).unwrap();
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
