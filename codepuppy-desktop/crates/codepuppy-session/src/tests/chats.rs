//! The chats a window can go back to (P0-07, AC-08).

use codepuppy_contracts::entities::{CanonicalDirectory, EngineGeneration, InboxItemId, MessageId, PartId};
use codepuppy_contracts::ports::SequentialIdMint;
use codepuppy_contracts::session::{PromptAdmission, PromptDelivery};

use super::{account, dir, key, session, signs_in};
use crate::prompt::PromptOrigin;
use crate::service::SessionService;
use crate::timeline::{
    AttachmentPart, EventSeq, HistoryExecution, HistoryMessage, HistoryPart, HistorySnapshot, MessageFacts,
    MessageRole, PartPayload, TextPart,
};
use crate::{AttachmentRef, ChatListing, Command, DraftKey, ListedChat, QueuedPrompt};

fn titles(sessions: &SessionService, directory: &CanonicalDirectory, query: &str) -> Vec<String> {
    sessions.snapshot().chats_in(directory, query).into_iter().map(|chat| chat.title.unwrap_or_default()).collect()
}

fn open(sessions: &mut SessionService, id: &str, directory: CanonicalDirectory, parts: Vec<PartPayload>) {
    sessions.apply(Command::ChatOpened { session: session(id), directory }).unwrap();
    let parts = parts
        .into_iter()
        .enumerate()
        .map(|(index, payload)| HistoryPart { id: PartId::new(format!("prt_{id}_{index}")).unwrap(), payload })
        .collect();
    let snapshot = HistorySnapshot {
        generation: EngineGeneration::new(1),
        seq: EventSeq::new(1),
        messages: vec![HistoryMessage {
            id: MessageId::new(format!("msg_{id}")).unwrap(),
            role: MessageRole::User,
            turn_id: None,
            facts: MessageFacts::default(),
            parts,
        }],
        execution: HistoryExecution::Idle,
        inbox: Vec::new(),
        checkpoint: None,
        last_agent: None,
        last_model: None,
    };
    sessions.apply(Command::ApplyHistory { session: session(id), snapshot }).unwrap();
}

fn text(text: &str) -> PartPayload {
    PartPayload::Text(TextPart { text: text.to_owned() })
}

#[test]
fn a_chat_is_named_by_what_was_said_first_and_found_by_the_words_of_its_name() {
    let mut sessions = SessionService::new();
    let elsewhere = CanonicalDirectory::new("/Users/a/other").unwrap();
    let file =
        AttachmentPart {
            url: "file:///a".into(), filename: Some("预算 表.xlsx".into()), ..AttachmentPart::default()
        };
    open(&mut sessions, "ses_a", dir(), vec![text("\n  把定价表 Pricing 改成配置读取\n第二行"), text("更多")]);
    open(&mut sessions, "ses_b", dir(), vec![PartPayload::Attachment(file)]);
    open(&mut sessions, "ses_c", dir(), vec![text(&"长".repeat(100))]);
    open(&mut sessions, "ses_d", elsewhere.clone(), vec![text("另一个文件夹")]);

    let long = format!("{}…", "长".repeat(80));
    let pricing = "把定价表 Pricing 改成配置读取";
    assert_eq!(titles(&sessions, &dir(), ""), [long.as_str(), "预算 表.xlsx", pricing], "used last first");
    assert_eq!(titles(&sessions, &elsewhere, ""), ["另一个文件夹"]);
    for (query, found) in [
        ("定价", &[pricing][..]),
        ("  pricing 配置 ", &[pricing]),
        ("表", &["预算 表.xlsx", pricing]),
        ("定价 预算", &[]),
        ("第二行", &[]),
        ("另一个", &[]),
    ] {
        assert_eq!(titles(&sessions, &dir(), query), found, "{query}");
    }

    // Opening one again makes it the one used last.
    sessions.apply(Command::ChatOpened { session: session("ses_a"), directory: dir() }).unwrap();
    assert_eq!(titles(&sessions, &dir(), "")[0], pricing);
}

#[test]
fn a_chat_that_was_just_started_is_listed_and_one_nothing_is_known_of_is_not() {
    let (mut sessions, ids) = (SessionService::new(), SequentialIdMint::default());
    let new: DraftKey = key(1, None);
    sessions.apply(Command::EditDraft { key: new.clone(), text: String::from("你好") }).unwrap();
    let prepared = sessions.prepare_prompt_submission(&new, dir(), PromptOrigin::Composer, &ids).unwrap();
    let started = prepared.submission().session_id.clone().unwrap();
    assert!(sessions.snapshot().chats_in(&dir(), "").is_empty(), "nothing was sent");
    sessions.begin_prompt_submission(prepared);
    let listed = sessions.snapshot().chats_in(&dir(), "");
    assert_eq!(
        listed.iter().map(|chat| (&chat.session, chat.title.as_deref())).collect::<Vec<_>>(),
        [(&started, Some("你好"))]
    );
    // It took the prompt and has not reported it yet.
    let sent = sessions.snapshot().latest_submission(&new).unwrap().submission.message_id.clone();
    let taken = Command::AdmissionSettled { message_id: sent, admission: PromptAdmission::Admitted };
    sessions.apply(taken).unwrap();
    assert_eq!(titles(&sessions, &dir(), ""), ["你好"]);

    // A chat only the engine knows, until its history is read.
    sessions.apply(Command::ChatOpened { session: session("ses_old"), directory: dir() }).unwrap();
    assert_eq!(titles(&sessions, &dir(), ""), ["你好"]);
}

/// A file begins a chat without a word of the user: nothing gives it a name yet, and it is in the list all the same. Red
/// before: it was in none until an engine named it, and no engine may have it.
#[test]
fn a_chat_that_was_started_with_a_file_alone_is_listed_without_a_name() {
    let (mut sessions, ids) = (SessionService::new(), SequentialIdMint::default());
    let new: DraftKey = key(1, None);
    let file = AttachmentRef { mime: "image/png".into(), url: "file:///a.png".into(), filename: Some("a.png".into()) };
    sessions.apply(Command::AttachToDraft { key: new.clone(), attachment: file, content: None }).unwrap();
    let prepared = sessions.prepare_prompt_submission(&new, dir(), PromptOrigin::Composer, &ids).unwrap();
    let started = prepared.submission().session_id.clone().unwrap();
    sessions.begin_prompt_submission(prepared);
    let listed = sessions.snapshot().chats_in(&dir(), "");
    assert_eq!(
        listed.iter().map(|chat| (&chat.session, chat.title.as_deref())).collect::<Vec<_>>(),
        [(&started, None)]
    );
}

pub(super) fn kept(id: &str, title: Option<&str>, updated_ms: u64, directory: &CanonicalDirectory) -> ListedChat {
    let (session, title) = (session(id), title.map(str::to_owned));
    ListedChat { session, title, updated_ms, directory: directory.clone(), project: None }
}

pub(super) fn list(sessions: &mut SessionService, chats: Vec<ListedChat>) {
    sessions.apply(Command::ChatsListed(ChatListing { chats, ..ChatListing::default() })).unwrap();
}

/// Those of earlier runs come from the engine.
#[test]
fn the_chats_the_engine_keeps_are_listed_after_those_used_here() {
    let mut sessions = SessionService::new();
    let (here, elsewhere) = (dir(), CanonicalDirectory::new("/Users/a/other").unwrap());
    open(&mut sessions, "ses_here", here.clone(), vec![text("刚才说的")]);
    open(&mut sessions, "ses_just", here.clone(), vec![text("引擎还没列出的")]);
    let chats = vec![
        kept("ses_old", Some("去年的预算"), 10, &here),
        kept("ses_here", Some("引擎起的名字"), 5, &here),
        kept("ses_none", None, 30, &here),
        kept("ses_new", Some("昨天的纪要\n第二行"), 20, &here),
        kept("ses_other", Some("别处的"), 40, &elsewhere),
    ];
    list(&mut sessions, chats);
    let used = ["引擎还没列出的", "引擎起的名字"];
    assert_eq!(titles(&sessions, &here, ""), [used[0], used[1], "", "昨天的纪要", "去年的预算"], "the latest first");
    assert_eq!(titles(&sessions, &here, "预算"), ["去年的预算"]);

    // Opened, one of them is used here.
    sessions.apply(Command::ChatOpened { session: session("ses_old"), directory: here.clone() }).unwrap();
    assert_eq!(titles(&sessions, &here, "")[..2], ["去年的预算", "引擎还没列出的"]);
    // Asked again, the engine no longer has some of them. The one it never named may be newer than that.
    list(&mut sessions, vec![kept("ses_new", Some("昨天的纪要"), 50, &here)]);
    assert_eq!(titles(&sessions, &here, ""), ["引擎还没列出的", "昨天的纪要"]);
    assert_eq!(titles(&sessions, &elsewhere, ""), Vec::<String>::new());
}

#[test]
fn a_chat_has_the_name_the_engine_keeps_and_until_then_what_was_said_first() {
    let mut sessions = SessionService::new();
    open(&mut sessions, "ses_a", dir(), vec![text("把周报改成三段")]);
    let name = |sessions: &SessionService| sessions.snapshot().chat_name(&session("ses_a"));
    for made_up in [None, Some("Untitled"), Some("New session - 2026-12-24T01:30:00.000Z"), Some("  ")] {
        list(&mut sessions, vec![kept("ses_a", made_up, 1, &dir())]);
        assert_eq!(name(&sessions).as_deref(), Some("把周报改成三段"), "{made_up:?}");
    }
    let renamed = |name: &str| Command::ChatRenamed { session: session("ses_a"), name: name.to_owned() };
    sessions.apply(renamed("周报")).unwrap();
    assert_eq!(name(&sessions).as_deref(), Some("周报"));
    sessions.apply(Command::ChatGone { session: session("ses_a"), is_deleted: true }).unwrap();
    assert_eq!(name(&sessions), None);
    assert_eq!(titles(&sessions, &dir(), ""), Vec::<String>::new());
}

#[test]
fn a_chat_that_was_deleted_is_gone_until_the_engine_lists_it_again() {
    let mut sessions = SessionService::new();
    let all = || ["ses_a", "ses_b"].map(|id| kept(id, Some(id), 1, &dir())).to_vec();
    list(&mut sessions, all());
    assert!(!sessions.snapshot().is_gone(&session("ses_a")));
    sessions.apply(Command::ChatGone { session: session("ses_a"), is_deleted: true }).unwrap();
    // Deleted by somebody else, which only the next list says.
    list(&mut sessions, Vec::new());
    for id in ["ses_a", "ses_b"] {
        assert!(sessions.snapshot().is_gone(&session(id)), "{id}");
    }
    assert!(!sessions.snapshot().is_gone(&session("ses_never")), "nobody knows of that one");
    list(&mut sessions, all());
    assert!(!sessions.snapshot().is_gone(&session("ses_a")));
}

#[test]
fn a_chat_is_copied_as_what_each_side_said_with_what_still_waits() {
    let message = |id: &str, role, parts: Vec<PartPayload>| {
        let parts = parts
            .into_iter()
            .enumerate()
            .map(|(at, payload)| HistoryPart { id: PartId::new(format!("prt_{id}_{at}")).unwrap(), payload });
        let facts = MessageFacts::default();
        HistoryMessage { id: MessageId::new(id).unwrap(), role, turn_id: None, facts, parts: parts.collect() }
    };
    let file = AttachmentPart { url: "file:///a".into(), ..AttachmentPart::default() };
    let mut history = HistorySnapshot {
        generation: EngineGeneration::new(1),
        seq: EventSeq::new(1),
        messages: vec![
            message("msg_1", MessageRole::User, vec![text(" 看看周报 "), PartPayload::Attachment(file.clone())]),
            message("msg_2", MessageRole::Assistant, vec![text("第一段"), text("第二段")]),
            message("msg_3", MessageRole::User, vec![PartPayload::Attachment(file)]),
        ],
        execution: HistoryExecution::Idle,
        inbox: vec![QueuedPrompt {
            id: InboxItemId::new("inb_1").unwrap(),
            text: String::from("改成三段"),
            files: Vec::new(),
            delivery: PromptDelivery::Queue,
        }],
        last_agent: None,
        last_model: None,
        checkpoint: None,
    };
    let said = "## 用户\n看看周报\n\n## 助手\n第一段\n第二段\n\n## 用户\n改成三段";
    assert_eq!(history.said("用户", "助手").as_deref(), Some(said));
    (history.messages, history.inbox) = (Vec::new(), Vec::new());
    assert_eq!(history.said("用户", "助手"), None);
}

/// What was read for an account goes with it. What is this computer's stays: the chats, with the names the engine
/// gave them, and what the user wrote.
#[test]
fn what_was_read_goes_with_the_account_and_nothing_else() {
    let mut sessions = SessionService::new();
    open(&mut sessions, "ses_a", dir(), vec![text("谈过的话")]);
    list(&mut sessions, vec![kept("ses_a", None, 2, &dir()), kept("ses_b", Some("周报"), 1, &dir())]);
    let draft = key(1, Some("ses_a"));
    sessions.apply(Command::EditDraft { key: draft.clone(), text: String::from("还没发") }).unwrap();
    assert!(sessions.snapshot().timeline(&session("ses_a")).is_some());

    signs_in(&mut sessions, account("b"));
    let after = sessions.snapshot();
    assert!(after.timelines.is_empty());
    assert_eq!(after.chat_name(&session("ses_a")), None, "that name was the first thing said there");
    assert_eq!(after.chat_name(&session("ses_b")).as_deref(), Some("周报"));
    assert_eq!(after.chats.len(), 2);
    assert_eq!(after.drafts[&draft].text, "还没发");
}
