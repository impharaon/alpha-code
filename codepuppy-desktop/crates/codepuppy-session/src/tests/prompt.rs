//! What a press of send makes of a draft.

use codepuppy_contracts::entities::{IdError, MessageId, PartId, RequestId, SessionId, WindowId};
use codepuppy_contracts::models::{EngineModelRef, ModelId, ProviderId, ReasoningVariantId};
use codepuppy_contracts::permissions::{ASK_AGENT, PermissionTier, READONLY_AGENT};
use codepuppy_contracts::ports::{IdMintPort, SequentialIdMint};
use codepuppy_contracts::primitives::LeaseId;
use codepuppy_contracts::session::{PromptDelivery, PromptPartSnapshotV1, PromptSubmissionSnapshot};

use super::{dir, session};
use crate::prompt::{PromptInput, PromptOrigin, address_in, file_url, prepare_submission};

fn input(session_id: Option<&str>) -> PromptInput {
    PromptInput {
        message_id: None,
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
    let queued = prepare_submission(input(Some("ses_a")), &ids).unwrap();
    assert_eq!(queued.delivery, PromptDelivery::Queue);
    let steer = PromptInput { origin: PromptOrigin::DockImmediateInsert, ..input(Some("ses_a")) };
    assert_eq!(prepare_submission(steer, &ids).unwrap().delivery, PromptDelivery::Steer);
}

#[test]
fn a_followup_send_carries_the_users_followup_preference() {
    let ids = SequentialIdMint::default();
    for followup in [PromptDelivery::Queue, PromptDelivery::Steer] {
        let origin = PromptOrigin::for_followup(followup);
        assert_eq!(origin.delivery(), followup);
        let next = PromptInput { origin, ..input(Some("ses_a")) };
        assert_eq!(prepare_submission(next, &ids).unwrap().delivery, followup);
    }
}

/// Two messages are two also when both say the same to the same chat.
#[test]
fn what_says_the_same_is_another_message() {
    let ids = SequentialIdMint::default();
    let [first, other] = [(); 2].map(|()| prepare_submission(input(Some("ses_a")), &ids).unwrap());
    assert_ne!(other.message_id, first.message_id);
    assert_eq!(other, PromptSubmissionSnapshot { message_id: other.message_id.clone(), ..first });
}

/// The message may be there already, so another attempt of it keeps its id. It says the delivery, the tier and the
/// execution agent of now (design 4.12).
#[test]
fn another_attempt_keeps_the_id_and_says_the_tier_and_delivery_of_now() {
    let ids = SequentialIdMint::default();
    let first = prepare_submission(input(Some("ses_a")), &ids).unwrap();
    for (tier, agent) in
        [(PermissionTier::Ask, ASK_AGENT), (PermissionTier::ReadOnly, READONLY_AGENT), (PermissionTier::Auto, "build")]
    {
        for origin in [PromptOrigin::Composer, PromptOrigin::DockImmediateInsert] {
            let (agent, tier) = (Some(agent.to_owned()), Some(tier));
            let of = Some(first.message_id.clone());
            let next = PromptInput { message_id: of, origin, agent: agent.clone(), tier, ..input(Some("ses_a")) };
            let said = PromptSubmissionSnapshot { delivery: origin.delivery(), agent, tier, ..first.clone() };
            assert_eq!(prepare_submission(next, &ids).unwrap(), said);
        }
    }
}

#[test]
fn a_new_chat_gets_its_session_with_its_first_message() {
    let ids = SequentialIdMint::default();
    let [first, other] = [(); 2].map(|()| prepare_submission(input(None), &ids).unwrap().session_id);
    assert!(first.is_some() && other.is_some() && first != other, "{first:?}, {other:?}");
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
    assert_eq!(prepare_submission(input(Some("ses_a")), &BrokenMint), Err(IdError::Malformed));
}

#[test]
fn a_path_becomes_the_file_url_the_engine_reads() {
    for (path, url) in [
        ("/work/图 1.png", "file:///work/%E5%9B%BE%201.png"),
        ("/work/a%20b\\c?#.txt", "file:///work/a%2520b%5Cc%3F%23.txt"),
        (r"C:\work\a b.mp4", "file:///C:/work/a%20b.mp4"),
        (r"\\server\share\a.png", "file://server/share/a.png"),
    ] {
        assert_eq!(file_url(path), url, "{path}");
    }
    let of_folder = |path: &str| address_in(&dir(), path);
    assert_eq!(of_folder("a b.md"), format!("{}/a%20b.md", file_url(dir().as_str())));
    assert_eq!(of_folder("/elsewhere/a.md"), "file:///elsewhere/a.md");
}
