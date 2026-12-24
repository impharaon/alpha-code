//! The chats a window can go back to (P0-07, AC-08).

use codepuppy_contracts::entities::{CanonicalDirectory, EngineGeneration, MessageId, PartId};
use codepuppy_contracts::ports::SequentialIdMint;
use codepuppy_contracts::session::PromptAdmission;

use super::{dir, key, session};
use crate::prompt::PromptOrigin;
use crate::service::SessionService;
use crate::timeline::{
    AttachmentPart, EventSeq, HistoryExecution, HistoryMessage, HistoryPart, HistorySnapshot, MessageRole, PartPayload,
    TextPart,
};
use crate::{Command, DraftKey, ListedChat};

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
        AttachmentPart { mime: String::new(), url: "file:///a".into(), filename: Some("预算 表.xlsx".into()) };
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

/// Those of earlier runs come from the engine, for one folder at a time.
#[test]
fn the_chats_the_engine_keeps_are_listed_after_those_used_here() {
    let mut sessions = SessionService::new();
    let elsewhere = CanonicalDirectory::new("/Users/a/other").unwrap();
    let kept = |id: &str, title: Option<&str>, updated_ms: u64| ListedChat {
        session: session(id),
        title: title.map(str::to_owned),
        updated_ms,
    };
    let list = |sessions: &mut SessionService, directory: &CanonicalDirectory, chats: Vec<ListedChat>| {
        sessions.apply(Command::ChatsListed { directory: directory.clone(), chats }).unwrap();
    };
    open(&mut sessions, "ses_here", dir(), vec![text("刚才说的")]);
    let chats = vec![
        kept("ses_old", Some("去年的预算"), 10),
        kept("ses_here", Some("引擎起的名字"), 5),
        kept("ses_none", None, 30),
        kept("ses_new", Some("昨天的纪要\n第二行"), 20),
    ];
    list(&mut sessions, &dir(), chats);
    list(&mut sessions, &elsewhere, vec![kept("ses_other", Some("别处的"), 40)]);
    assert_eq!(titles(&sessions, &dir(), ""), ["刚才说的", "", "昨天的纪要", "去年的预算"], "the latest first");
    assert_eq!(titles(&sessions, &dir(), "预算"), ["去年的预算"]);

    // Opened, one of them is used here; its name stays until its history says what was said.
    sessions.apply(Command::ChatOpened { session: session("ses_old"), directory: dir() }).unwrap();
    assert_eq!(titles(&sessions, &dir(), "")[..2], ["去年的预算", "刚才说的"]);
    // Asked again, the engine no longer has two of them. The one that is used here may be newer than that.
    list(&mut sessions, &dir(), vec![kept("ses_new", Some("昨天的纪要"), 50)]);
    assert_eq!(titles(&sessions, &dir(), ""), ["去年的预算", "刚才说的", "昨天的纪要"]);
    assert_eq!(titles(&sessions, &elsewhere, ""), ["别处的"]);
}
