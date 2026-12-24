//! The texts that were typed and not sent, over the end of the application.

use codepuppy_contracts::entities::WorkspaceId;
use codepuppy_contracts::permissions::PermissionTier;
use codepuppy_contracts::ports::SequentialIdMint;
use codepuppy_contracts::primitives::AmbiguousCause;
use codepuppy_contracts::session::{DefiniteSendError, PromptAdmission};

use super::{ScriptedEngine, ambiguous, definite, dir, key, session};
use crate::prompt::PromptOrigin;
use crate::service::{PromptReceipt, SessionService};
use crate::{AttachmentRef, Command, DraftKey, ReconcileOutcome, UnsentTexts};

fn write(sessions: &mut SessionService, key: &DraftKey, text: &str) {
    sessions.apply(Command::EditDraft { key: key.clone(), text: text.to_owned() }).unwrap();
}

/// A run that begins with `texts` of the one before.
fn run_with(texts: UnsentTexts) -> SessionService {
    let mut sessions = SessionService::new();
    sessions.apply(Command::UnsentRead { texts }).unwrap();
    sessions
}

/// What the next run reads of what `sessions` keeps now.
fn kept(sessions: &SessionService) -> UnsentTexts {
    UnsentTexts::decode(&sessions.snapshot().unsent.encode())
}

/// The draft of `key` once its window shows the chat.
fn shown(sessions: &mut SessionService, key: &DraftKey) -> String {
    sessions.apply(Command::ChatShown { key: key.clone() }).unwrap();
    sessions.snapshot().drafts.get(key).map(|draft| draft.text.clone()).unwrap_or_default()
}

#[test]
fn a_text_is_there_again_the_first_time_its_chat_is_shown() {
    let mut before = run_with(UnsentTexts::default());
    write(&mut before, &key(1, Some("ses_1")), "半句话 🚀");
    write(&mut before, &key(1, None), "a new idea");
    write(&mut before, &key(1, Some("ses_2")), "gone");
    write(&mut before, &key(1, Some("ses_2")), "");
    // The end of a window is no end of what was typed in it.
    before.apply(Command::DiscardDraft { key: key(1, None) }).unwrap();

    let mut sessions = run_with(kept(&before));
    assert_eq!(shown(&mut sessions, &key(7, Some("ses_1"))), "半句话 🚀");
    assert_eq!(shown(&mut sessions, &key(8, Some("ses_1"))), "半句话 🚀", "every window has it");
    assert_eq!(shown(&mut sessions, &key(7, Some("ses_2"))), "");
    assert_eq!(shown(&mut sessions, &key(7, None)), "a new idea");
    assert_eq!(shown(&mut sessions, &key(8, None)), "", "one new chat has it, not all of them");
    // Taken away, it does not come back where the chat was shown before.
    write(&mut sessions, &key(8, Some("ses_1")), "");
    assert_eq!(shown(&mut sessions, &key(8, Some("ses_1"))), "");
    assert_eq!(kept(&sessions).of(Some(&session("ses_1"))), None, "the last window that typed has the say");
}

/// Shown before the texts of the last run were read, a chat has its own once they are; what was typed
/// meanwhile goes first, and nothing of the last run is lost for the chats that were not shown.
#[test]
fn what_is_typed_before_the_texts_are_read_goes_first() {
    let mut before = run_with(UnsentTexts::default());
    for (chat, text) in [(None, "a new idea"), (Some("ses_1"), "one"), (Some("ses_2"), "two")] {
        write(&mut before, &key(1, chat), text);
    }
    let mut sessions = SessionService::new();
    assert_eq!(shown(&mut sessions, &key(1, None)), "");
    assert_eq!(shown(&mut sessions, &key(2, Some("ses_1"))), "");
    write(&mut sessions, &key(2, Some("ses_1")), "newer");
    sessions.apply(Command::UnsentRead { texts: kept(&before) }).unwrap();
    assert_eq!(shown(&mut sessions, &key(1, None)), "a new idea");
    assert_eq!(shown(&mut sessions, &key(2, Some("ses_1"))), "newer");
    let next = kept(&sessions);
    assert_eq!((next.of(Some(&session("ses_1"))), next.of(Some(&session("ses_2")))), (Some("newer"), Some("two")));
}

/// A message on its way is no unsent text any more, and is one again when the engine did not take it or
/// nobody knows. What was typed after it stays one all along.
#[test]
fn only_what_is_not_on_its_way_is_kept() {
    let ids = SequentialIdMint::default();
    let chat = key(1, Some("ses_1"));
    let refused = PromptReceipt { admission: definite(DefiniteSendError::Conflict), probed: None };
    let unknown =
        PromptReceipt { admission: ambiguous(AmbiguousCause::Transport), probed: Some(ReconcileOutcome::StillUnknown) };
    let admitted = PromptReceipt { admission: PromptAdmission::Admitted, probed: None };
    for (receipt, then) in [(refused, Some("said")), (unknown, Some("said")), (admitted, None)] {
        let mut sessions = run_with(UnsentTexts::default());
        write(&mut sessions, &chat, "said");
        let sent = sessions.prepare_prompt_submission(&chat, dir(), PromptOrigin::Composer, &ids).unwrap();
        let message = sent.submission().message_id.clone();
        assert_eq!(kept(&sessions).of(chat.session.as_ref()), Some("said"), "it waits and was not sent");
        sessions.begin_prompt_submission(sent.clone());
        assert_eq!(kept(&sessions).of(chat.session.as_ref()), None);
        sessions.settle_prompt_submission(&message, receipt).unwrap();
        assert_eq!(kept(&sessions).of(chat.session.as_ref()), then);

        // It never left.
        write(&mut sessions, &chat, "said again");
        let sent = sessions.prepare_prompt_submission(&chat, dir(), PromptOrigin::Composer, &ids).unwrap();
        let message = sent.submission().message_id.clone();
        sessions.begin_prompt_submission(sent);
        sessions.prompt_not_sent(&message);
        assert_eq!(kept(&sessions).of(chat.session.as_ref()), Some("said again"));
    }
    let mut sessions = run_with(UnsentTexts::default());
    write(&mut sessions, &chat, "said");
    let sent = sessions.prepare_prompt_submission(&chat, dir(), PromptOrigin::Composer, &ids).unwrap();
    let message = sent.submission().message_id.clone();
    sessions.begin_prompt_submission(sent);
    write(&mut sessions, &chat, "said and more");
    let admitted = PromptReceipt { admission: PromptAdmission::Admitted, probed: None };
    sessions.settle_prompt_submission(&message, admitted).unwrap();
    assert_eq!(kept(&sessions).of(chat.session.as_ref()), Some("said and more"));
}

/// The first message of a new chat takes nothing back into the next new one, and what is typed after it is
/// the chat's.
#[test]
fn a_new_chat_that_starts_takes_its_text_along() {
    let ids = SequentialIdMint::default();
    let engine = ScriptedEngine::new([PromptAdmission::Admitted], ReconcileOutcome::Absent);
    let slot = key(1, None);
    let mut sessions = run_with(UnsentTexts::default());
    write(&mut sessions, &slot, "first");
    sessions.submit_prompt(&slot, dir(), PromptOrigin::Composer, &engine, &ids).unwrap();
    assert_eq!(sessions.snapshot().unsent, UnsentTexts::default());

    write(&mut sessions, &slot, "second");
    let sent = sessions.prepare_prompt_submission(&slot, dir(), PromptOrigin::Composer, &ids).unwrap();
    let (message, started) = (sent.submission().message_id.clone(), sent.submission().session_id.clone());
    sessions.begin_prompt_submission(sent);
    write(&mut sessions, &slot, "and one more thing");
    assert_eq!(kept(&sessions).of(None), Some("and one more thing"));
    let admitted = PromptReceipt { admission: PromptAdmission::Admitted, probed: None };
    sessions.settle_prompt_submission(&message, admitted).unwrap();
    let next = kept(&sessions);
    assert_eq!((next.of(None), next.of(started.as_ref())), (None, Some("and one more thing")));
}

/// A new chat goes along to another folder with everything written in it; what is there already stays, and the
/// message that is on its way stays with the chat it starts.
#[test]
fn a_new_chat_takes_what_is_written_in_it_to_another_folder() {
    let mut sessions = SessionService::new();
    let apply = |sessions: &mut SessionService, command| {
        sessions.apply(command).unwrap();
    };
    let (from, to) = (key(1, None), DraftKey { workspace: WorkspaceId::new("ws_other").unwrap(), ..key(1, None) });
    let file = AttachmentRef { mime: String::new(), url: String::from("file:///a.mp4"), filename: None };
    apply(&mut sessions, Command::EditDraft { key: from.clone(), text: String::from("tidy up") });
    apply(&mut sessions, Command::SelectTier { key: from.clone(), tier: PermissionTier::ReadOnly });
    apply(&mut sessions, Command::AttachUnread { key: from.clone(), attachment: file.clone() });
    apply(&mut sessions, Command::NewChatMoved { from: from.clone(), to: to.clone() });
    let snapshot = sessions.snapshot();
    assert_eq!(snapshot.drafts.keys().collect::<Vec<_>>(), [&to]);
    assert_eq!((snapshot.drafts[&to].text.as_str(), snapshot.drafts[&to].attachments.len()), ("tidy up", 1));
    assert_eq!(
        (snapshot.tier(&to), snapshot.tier(&from)),
        (Some(PermissionTier::ReadOnly), Some(PermissionTier::default()))
    );
    assert_eq!(snapshot.unsent.of(None), Some("tidy up"));
    // The file was asked for where the chat was then.
    assert!(snapshot.media.is_reading(&to, &file.url));
    apply(&mut sessions, Command::AttachmentRead { key: from.clone(), url: file.url.clone(), content: None });
    assert!(!sessions.snapshot().media.is_reading(&to, &file.url));

    apply(&mut sessions, Command::EditDraft { key: from.clone(), text: String::from("another") });
    apply(&mut sessions, Command::NewChatMoved { from: from.clone(), to: to.clone() });
    let texts = |sessions: &SessionService| [&from, &to].map(|key| sessions.snapshot().drafts[key].text.clone());
    assert_eq!(texts(&sessions), ["another", "tidy up"]);
}

/// A file that comes or goes is no word typed: what another window typed in the chat stays its text.
#[test]
fn a_file_changes_no_kept_text() {
    let mut sessions = run_with(UnsentTexts::default());
    write(&mut sessions, &key(1, Some("ses_1")), "one");
    let attachment = AttachmentRef { mime: "text/csv".into(), url: "file:///a.csv".into(), filename: None };
    sessions.apply(Command::AttachToDraft { key: key(2, Some("ses_1")), attachment, content: None }).unwrap();
    assert_eq!(kept(&sessions).of(Some(&session("ses_1"))), Some("one"));
}

#[test]
fn a_document_that_cannot_be_read_keeps_nothing() {
    for damaged in
        [&b""[..], b"[]", b"{\"v\":1,\"newChat\":", b"{\"v\":2,\"newChat\":\"x\"}", b"{\"v\":1,\"newChat\":3}"]
    {
        assert_eq!(UnsentTexts::decode(damaged), UnsentTexts::default());
    }
    let read = UnsentTexts::decode(br#"{"v":1,"newChat":"x","chats":{"ses_1":"","ses_2":"y"}}"#);
    assert_eq!((read.of(None), read.of(Some(&session("ses_1")))), (Some("x"), None));
    assert_eq!(UnsentTexts::decode(&read.encode()), read);
}
