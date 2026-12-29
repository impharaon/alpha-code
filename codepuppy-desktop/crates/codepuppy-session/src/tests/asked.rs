//! What the user has the application ask the assistant for them begins a chat of its own. What they have in the composer of
//! a new chat is not sent for it, moved or lost.

use codepuppy_contracts::entities::{SessionId, WorkspaceId};
use codepuppy_contracts::models::{ModelId, ModelKey, ModelSource, ProviderId};
use codepuppy_contracts::permissions::PermissionTier;
use codepuppy_contracts::ports::SequentialIdMint;
use codepuppy_contracts::session::{DefiniteSendError, PromptAdmission};

use super::{definite, dir, key, session};
use crate::prompt::PromptOrigin;
use crate::service::{PreparedPrompt, SessionService};
use crate::{AttachmentRef, Command, Draft, DraftKey, ModelPick, UnsentTexts};

const CHAT: &str = "ses_asked";

const ASKS: &str = "Look into it.";

fn file() -> AttachmentRef {
    AttachmentRef {
        mime: String::new(),
        url: String::from("file:///said.json"),
        filename: Some(String::from("said.txt")),
    }
}

/// It is in the composer, and its files are looked at there as before every message.
fn ask(sessions: &mut SessionService, slot: &DraftKey) {
    sessions.lift_to_ask(slot, ASKS.to_owned(), vec![file()], session(CHAT));
    sessions.look_at_files(slot, &|_, _| None);
}

/// What a new chat in another folder begins with: whatever was written for one and is in no composer.
fn elsewhere(sessions: &mut SessionService, slot: &DraftKey) -> Option<Draft> {
    let other = DraftKey { workspace: WorkspaceId::new("ws_2").unwrap(), ..slot.clone() };
    sessions.apply(Command::ChatShown { key: other.clone() }).unwrap();
    sessions.snapshot().drafts.get(&other).cloned()
}

/// A new chat with `has` in its composer, which goes out read-only and on a model of its own.
fn new_chat(has: &str) -> (SessionService, DraftKey) {
    let (mut sessions, slot) = (SessionService::new(), key(1, None));
    sessions.apply(Command::UnsentRead { texts: UnsentTexts::default() }).unwrap();
    sessions.apply(Command::ChatShown { key: slot.clone() }).unwrap();
    if !has.is_empty() {
        sessions.apply(Command::EditDraft { key: slot.clone(), text: has.to_owned() }).unwrap();
    }
    sessions.apply(Command::SelectTier { key: slot.clone(), tier: PermissionTier::ReadOnly }).unwrap();
    let model = ModelKey {
        source: ModelSource::Platform,
        provider_id: ProviderId::new("openai").unwrap(),
        model_id: ModelId::new("slow").unwrap(),
    };
    let pick = ModelPick { model, variant: None };
    sessions.apply(Command::PickModel { key: slot.clone(), pick }).unwrap();
    (sessions, slot)
}

/// All there is in the composer of `key`, whoever looks at it: in this run, and in the next one.
fn composer(sessions: &SessionService, key: &DraftKey) -> impl PartialEq + std::fmt::Debug + use<> {
    let of = |sessions: &SessionService| {
        let draft = sessions.snapshot().drafts.get(key).cloned().unwrap_or_default();
        (draft.text, draft.attachments)
    };
    let snapshot = sessions.snapshot();
    let chosen = (snapshot.tier(key), snapshot.picked_models.get(key).cloned());
    let mut next = SessionService::new();
    let texts = UnsentTexts::decode(&snapshot.unsent.encode()).unwrap();
    next.apply(Command::UnsentRead { texts }).unwrap();
    next.apply(Command::ChatShown { key: key.clone() }).unwrap();
    (of(sessions), chosen, snapshot.set_aside(key).len(), of(&next))
}

fn press(sessions: &mut SessionService, slot: &DraftKey) -> PreparedPrompt {
    ask(sessions, slot);
    sessions.prepare_prompt_submission(slot, dir(), PromptOrigin::Composer, &SequentialIdMint::default()).unwrap()
}

#[test]
fn a_question_begins_a_chat_of_its_own_and_leaves_the_new_one_as_it_is() {
    for has in ["", "half a thought"] {
        let (mut sessions, slot) = new_chat(has);
        let (had, asked) = (composer(&sessions, &slot), key(1, Some(CHAT)));
        let sent = press(&mut sessions, &slot);
        assert_eq!(sessions.lower(), Some(session(CHAT)), "{has}");
        assert_eq!(composer(&sessions, &slot), had, "{has}");
        assert_eq!(elsewhere(&mut sessions, &slot), None, "{has}");
        let submission = sent.submission().clone();
        assert_eq!((submission.text.as_str(), submission.parts.len()), (ASKS, 1));
        assert_eq!(submission.session_id, Some(session(CHAT)));
        let as_any_begins = (Some(PermissionTier::default()), None);
        assert_eq!((submission.tier, submission.model), as_any_begins, "whatever is chosen for the next one");
        // It is listed and seen at once, also while no engine runs yet.
        let on_its_way = |sessions: &SessionService, key: &DraftKey| sessions.snapshot().on_its_way(key).len();
        assert_eq!([on_its_way(&sessions, &asked), on_its_way(&sessions, &slot)], [1, 0], "{has}");
        assert_eq!(sessions.snapshot().chat_folder(&session(CHAT)), Some(&dir()));

        sessions.begin_prompt_submission(sent);
        sessions.settle_prompt_submission(&submission.message_id, PromptAdmission::Admitted.into()).unwrap();
        assert_eq!(composer(&sessions, &slot), had, "{has}");
        assert!(sessions.take_started_chats().is_empty(), "the new chat is a new one still");
        assert_eq!(sessions.snapshot().tier(&asked), Some(PermissionTier::default()), "{has}");
    }
}

#[test]
fn a_question_that_was_refused_is_in_the_composer_of_its_chat() {
    for has in ["", "half a thought"] {
        let (mut sessions, slot) = new_chat(has);
        let (had, asked) = (composer(&sessions, &slot), key(1, Some(CHAT)));
        let sent = press(&mut sessions, &slot);
        sessions.lower();
        let id = sent.submission().message_id.clone();
        sessions.begin_prompt_submission(sent);
        let refused = definite(DefiniteSendError::Conflict);
        sessions.settle_prompt_submission(&id, refused.into()).unwrap();
        assert_eq!(composer(&sessions, &slot), had, "{has}");
        let back = sessions.snapshot().drafts.get(&asked).cloned().unwrap_or_default();
        assert_eq!((back.text.as_str(), back.attachments), (ASKS, vec![file()]), "{has}");
        // Sent from there it goes to that chat.
        let ids = SequentialIdMint::default();
        let again = sessions.prepare_prompt_submission(&asked, dir(), PromptOrigin::Composer, &ids).unwrap();
        assert_eq!(again.submission().session_id, Some(session(CHAT)));
    }
}

/// Nothing of it went out: it is the user's to send where they have nothing else, and is asked again with another press
/// where they do.
#[test]
fn a_question_that_cannot_go_out_waits_in_an_empty_composer_only() {
    for (has, stays) in [("", ASKS), ("half a thought", "half a thought")] {
        let (mut sessions, slot) = new_chat(has);
        ask(&mut sessions, &slot);
        assert_eq!(sessions.lower(), None::<SessionId>);
        assert_eq!(elsewhere(&mut sessions, &slot), None, "{has}");
        let snapshot = sessions.snapshot();
        let draft = snapshot.drafts.get(&slot).cloned().unwrap_or_default();
        assert_eq!((draft.text.as_str(), draft.attachments.len()), (stays, usize::from(has.is_empty())));
        assert_eq!(snapshot.tier(&slot), Some(PermissionTier::ReadOnly), "what is chosen there is still chosen");
        assert!(snapshot.chat_folder(&session(CHAT)).is_none() && snapshot.outgoing.is_empty());
        let mut next = SessionService::new();
        next.apply(Command::UnsentRead { texts: UnsentTexts::decode(&snapshot.unsent.encode()).unwrap() }).unwrap();
        next.apply(Command::ChatShown { key: slot.clone() }).unwrap();
        assert_eq!(next.snapshot().drafts.get(&slot).map(|draft| draft.text.as_str()), Some(stays));
    }
}
