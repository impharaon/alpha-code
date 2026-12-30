//! What an earlier run kept is looked through for what another account sent before it is there again. For the account it is
//! of all of it is there: whatever the document has, and whichever of the two is read first.

use std::collections::BTreeSet;

use codepuppy_contracts::entities::{EngineGeneration, MessageId};
use codepuppy_contracts::models::{ModelId, ModelKey, ModelSource, ProviderId, ReasoningVariantId};
use codepuppy_contracts::permissions::PermissionTier;
use codepuppy_contracts::ports::SequentialIdMint;
use codepuppy_contracts::primitives::{AmbiguousCause, Sha256Digest};
use codepuppy_contracts::session::{ChangeSide, CommentedLine, PromptAdmission, PromptDelivery};
use serde_json::{Value, json};

use super::timeline::{history, message, mid, pid};
use super::{account, ambiguous, dir, here, key, session};
use crate::composer::{Mention, Mentioned, Picked, Then};
use crate::service::{PromptReceipt, SessionService};
use crate::timeline::{HistoryExecution, HistoryPart, MessageRole, PartPayload, TextPart};
use crate::{
    AttachmentRef, Command, DraftKey, ModelPick, OutgoingStep, OutgoingWish, ReconcileOutcome, SentCommand, UnsentTexts,
};

/// The engine that is gone and the one that runs.
const BEFORE: EngineGeneration = EngineGeneration::new(1);
const NOW: EngineGeneration = EngineGeneration::new(2);
const CAUSE: AmbiguousCause = AmbiguousCause::Transport;

fn file(name: &str) -> Mentioned {
    Mentioned::File { url: format!("file:///{name}"), name: name.to_owned() }
}

fn line(line: u32) -> CommentedLine {
    CommentedLine {
        path: String::from("a.ts"),
        side: ChangeSide::New,
        line,
        is_changed: true,
        text: String::from("x"),
        excerpt: None,
        turn: mid("msg_turn"),
        patch: Sha256Digest::hash_bytes(b"patch"),
    }
}

fn does(sessions: &mut SessionService, command: Command) {
    sessions.apply(command).unwrap();
}

fn writes(sessions: &mut SessionService, chat: &DraftKey, text: &str) {
    does(sessions, Command::EditDraft { key: chat.clone(), text: text.to_owned() });
}

/// Chooses everything one can choose for the next message of `chat`, and attaches a file to it.
fn chooses(sessions: &mut SessionService, chat: &DraftKey) {
    let model = ModelKey {
        source: ModelSource::Platform,
        provider_id: ProviderId::new("openai").unwrap(),
        model_id: ModelId::new("slow").unwrap(),
    };
    let pick = ModelPick { model, variant: Some(ReasoningVariantId::new("high").unwrap()) };
    let file = AttachmentRef { mime: String::new(), url: String::from("file:///a.md"), filename: None };
    let content = Some(Sha256Digest::hash_bytes(b"a"));
    does(sessions, Command::AttachToDraft { key: chat.clone(), attachment: file, content });
    does(sessions, Command::SetDraftAgent { key: chat.clone(), agent: Some(String::from("plan")) });
    does(sessions, Command::SelectTier { key: chat.clone(), tier: PermissionTier::ReadOnly });
    does(sessions, Command::PickModel { key: chat.clone(), pick });
}

/// What is in the composer of `chat` goes to `engine`, which answers with `receipt`.
fn sends(
    sessions: &mut SessionService,
    ids: &SequentialIdMint,
    chat: &DraftKey,
    (engine, receipt): (EngineGeneration, PromptReceipt),
) -> MessageId {
    let (model, variant) = match sessions.snapshot().picked_models.get(chat).cloned() {
        Some(pick) => (Some(pick.model.engine_ref()), pick.variant),
        None => (None, None),
    };
    let choice = (model, variant, true);
    let id = sessions.prepare_outgoing_submission(chat, choice, dir(), PromptDelivery::Queue, ids, &[]).unwrap();
    sessions.begin_outgoing_step(&OutgoingStep::Send { id: id.clone(), engine });
    sessions.settle_prompt_submission(&id, receipt).unwrap();
    id
}

/// What the run of the account `a` keeps, in which there is something of every kind.
fn of_every_kind() -> UnsentTexts {
    let (mut sessions, ids) = (SessionService::new(), SequentialIdMint::default());
    let chat = |name: &str| key(1, Some(name));
    let admitted = || (NOW, PromptReceipt::from(PromptAdmission::Admitted));
    does(&mut sessions, Command::UnsentRead { texts: UnsentTexts::default() });
    does(&mut sessions, Command::AccountIs(here(1, account("a"))));

    // An engine that is gone has it in its queue, and the user removed it since.
    let removed = chat("ses_removed");
    writes(&mut sessions, &removed, "removed");
    let id = sends(&mut sessions, &ids, &removed, (BEFORE, PromptAdmission::Admitted.into()));
    sessions.engine_lost(BEFORE);
    assert!(sessions.set_outgoing_wish(&id, OutgoingWish::Drop));
    sessions.finish_outgoing_drop(&id);

    // A draft with all one can write, attach and choose, and comments that are being written: a new one and a change.
    let draft = chat("ses_draft");
    let mention = Mention { written: String::from("@b.md"), of: file("b.md") };
    let picked = Picked { text: String::from("look at @b.md"), mention: Some(mention), then: Then::Type };
    does(&mut sessions, Command::PickOffer { key: draft.clone(), picked });
    chooses(&mut sessions, &draft);
    let note = sessions.comment(&draft, line(1), String::from("noted"));
    sessions.begin_comment(draft.clone(), line(1), Some(note));
    sessions.type_comment(draft.window, String::from("noted, and more"));
    let other = key(2, Some("ses_draft"));
    sessions.begin_comment(other.clone(), line(2), None);
    sessions.type_comment(other.window, String::from("half a thought"));

    // One waits in the queue, one is a command, and one is a request to sum the chat up.
    let waits = chat("ses_waits");
    writes(&mut sessions, &waits, "waits");
    chooses(&mut sessions, &waits);
    sends(&mut sessions, &ids, &waits, admitted());
    let command = chat("ses_command");
    writes(&mut sessions, &command, "/deploy now");
    let sent = SentCommand { name: String::from("deploy"), ..SentCommand::default() };
    let answer = PromptReceipt { command: Some(sent), ..PromptAdmission::Admitted.into() };
    let deploy = sends(&mut sessions, &ids, &command, (NOW, answer));
    let summed_up = Command::CompactAnswered { session: session("ses_summary"), tier: None, result: Ok(()) };
    does(&mut sessions, summed_up);

    // The turn of another goes on from beside what is written there.
    sessions.lift_to_go_on(&waits, "go on", None);
    sends(&mut sessions, &ids, &waits, admitted());
    sessions.lower();

    // Nobody knows what became of these: one is in the composer again as it was, and one waits for it.
    let unknown = || (NOW, PromptReceipt { probed: Some(ReconcileOutcome::StillUnknown), ..ambiguous(CAUSE).into() });
    let back = chat("ses_back");
    writes(&mut sessions, &back, "is it there");
    chooses(&mut sessions, &back);
    sends(&mut sessions, &ids, &back, unknown());
    let behind = chat("ses_behind");
    writes(&mut sessions, &behind, "is it there too");
    let id = sends(&mut sessions, &ids, &behind, admitted());
    writes(&mut sessions, &behind, "newer");
    sessions.finish_outgoing_return_to_draft(&id);

    // An old message is edited over what was written.
    let edited = chat("ses_edited");
    let said = PartPayload::Text(TextPart { text: String::from("said") });
    let said = message("msg_said", MessageRole::User, vec![HistoryPart { id: pid("said"), payload: said }]);
    sessions.apply_history(session("ses_edited"), history(2, 1, vec![said], HistoryExecution::Idle)).unwrap();
    writes(&mut sessions, &edited, "beneath");
    assert!(sessions.edit_message(&edited, &mid("msg_said"), |path| format!("file:///{path}")).is_some());
    does(&mut sessions, Command::CheckpointAnswered { session: session("ses_edited"), result: Ok(()) });

    // No engine has named the chat of this comment: the message that was to begin it was removed when the user had left it.
    let slot = key(4, None);
    writes(&mut sessions, &slot, "to begin with");
    let choice = (None, None, true);
    let id = sessions.prepare_outgoing_submission(&slot, choice, dir(), PromptDelivery::Queue, &ids, &[]).unwrap();
    let begun = DraftKey { session: sessions.leave_unsent_outgoing(&id), ..slot };
    assert!(sessions.set_outgoing_wish(&id, OutgoingWish::Drop));
    sessions.finish_outgoing_drop(&id);
    sessions.begin_comment(begun.clone(), line(3), None);
    sessions.type_comment(begun.window, String::from("where nobody looks"));

    // The window of one was closed.
    let left = key(3, Some("ses_left"));
    writes(&mut sessions, &left, "left");
    does(&mut sessions, Command::WindowClosed { window: left.window });

    sessions.keep_drafts();
    let mut document: Value = serde_json::from_slice(&sessions.snapshot().unsent.encode()).unwrap();
    // What only an engine or a file that cannot be read brings.
    document["called"] = json!([{
        "chat": "ses_command", "message": "msg_made", "sent": deploy, "of": "command", "name": "deploy", "said": "now",
    }]);
    document["stopped"] = json!([{ "chat": "ses_command", "turn": "msg_made" }]);
    document["given_back"] = json!({ "msg_nobodys": "ses_waits" });
    let mut drafts = document["drafts"].as_object_mut().unwrap().values_mut();
    drafts.find(|draft| draft.get("madeOf").is_some()).unwrap()["awaitsFilesOf"] = json!(["msg_nobodys"]);
    UnsentTexts::decode(document.to_string().as_bytes()).unwrap()
}

/// Where `has` is not what `had` is, by the way there. The numbers of the windows are others in every run.
fn differs(at: &str, had: &Value, has: &Value, found: &mut Vec<String>) {
    match (had, has) {
        (Value::Object(one), Value::Object(other)) => {
            let names: BTreeSet<_> = one.keys().chain(other.keys()).filter(|name| *name != "window").collect();
            for name in names {
                let [one, other] = [one, other].map(|of| of.get(name).unwrap_or(&Value::Null));
                differs(&format!("{at}/{name}"), one, other, found);
            }
        }
        (Value::Array(one), Value::Array(other)) if one.len() == other.len() => {
            one.iter()
                .zip(other)
                .enumerate()
                .for_each(|(n, (one, other))| differs(&format!("{at}/{n}"), one, other, found));
        }
        _ if had == has => {}
        _ => found.push(format!("{at}: {had} is {has}")),
    }
}

/// The document of `texts` as the next run has it once it was read: the window of a message that waits is closed by then,
/// and which of two comments was begun first says nothing.
fn read(texts: &UnsentTexts) -> Value {
    let mut document: Value = serde_json::from_slice(&texts.encode()).unwrap();
    for draft in document["drafts"].as_object_mut().unwrap().values_mut().filter(|draft| draft.get("waits").is_some()) {
        draft["isLeft"] = json!(true);
    }
    if let Some(writing) = document.get_mut("writing").and_then(Value::as_array_mut) {
        writing.sort_by_key(|writing| writing["text"].to_string());
    }
    document
}

/// The run after that of [`of_every_kind`], in which `who` is signed in.
fn next_run(texts: &UnsentTexts, who: &str, is_known_first: bool) -> SessionService {
    let mut sessions = SessionService::new();
    let known = Command::AccountIs(here(1, account(who)));
    let is_read = Command::UnsentRead { texts: texts.clone() };
    let steps = if is_known_first { [known, is_read] } else { [is_read, known] };
    steps.into_iter().for_each(|step| does(&mut sessions, step));
    sessions.keep_drafts();
    sessions
}

/// Everything an earlier run kept is there for the account it is of, whether that is known before the document is read or
/// after: the next one keeps the same, and has the same of it.
#[test]
fn all_that_was_kept_is_there_whichever_of_account_and_document_is_read_first() {
    let texts = of_every_kind();
    assert_eq!(texts.lacks(), Vec::<&str>::new(), "the document has something of every kind");
    for is_known_first in [false, true] {
        let mut found = Vec::new();
        let sessions = next_run(&texts, "a", is_known_first);
        differs("", &read(&texts), &read(&sessions.snapshot().unsent), &mut found);
        assert_eq!(found, Vec::<String>::new(), "the account first: {is_known_first}");
    }
    let [one, other] = [false, true].map(|is_known_first| next_run(&texts, "a", is_known_first));
    assert!(one.snapshot() == other.snapshot(), "also what no document says");
}

/// Whoever is signed in has what was written and not sent: a draft that no message came back into, and the comments that
/// are being written.
#[test]
fn what_is_of_no_message_is_there_for_every_account() {
    let texts = of_every_kind();
    let of_none = |mut document: Value| {
        let drafts = document["drafts"].as_object_mut().unwrap();
        drafts.retain(|_, draft| draft.get("back").is_none());
        json!({ "drafts": drafts, "writing": document["writing"] })
    };
    let had = of_none(read(&texts));
    assert_eq!((had["drafts"].as_object().unwrap().len(), had["writing"].as_array().unwrap().len()), (5, 3));
    for is_known_first in [false, true] {
        let mut found = Vec::new();
        let sessions = next_run(&texts, "b", is_known_first);
        differs("", &had, &of_none(read(&sessions.snapshot().unsent)), &mut found);
        assert_eq!(found, Vec::<String>::new(), "the account first: {is_known_first}");
    }
}
