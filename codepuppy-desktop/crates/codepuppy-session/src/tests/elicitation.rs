//! Questions of connectors and hooks: what is asked for, what is sent, and how a question ends (P1-05).

use codepuppy_contracts::entities::{ElicitationRequestId, EngineGeneration};
use codepuppy_contracts::ports::SequentialIdMint;
use codepuppy_contracts::session::{ElicitationPrompt, ElicitationResolution, ElicitationValue};

use super::{ScriptedEngine, dir, key, session};
use crate::prompt::PromptOrigin;
use crate::service::SessionService;
use crate::{Command, ControlFailure, Elicitation, ElicitationEdit, ElicitationState, ElicitationVerdict};
use crate::{ElicitationReply, Helper, ReconcileOutcome};

/// The form of `packages/ui-mac/src/renderer/features/session-dock/form-fields.test.ts` with the other
/// kinds of `packages/schema/src/form.ts`.
const FORM: &str = r#"[
    { "key": "mode", "type": "string", "required": true,
      "options": [{ "value": "a", "label": "A" }, { "value": "b", "label": "B" }] },
    { "key": "path", "type": "string", "required": true, "when": [{ "key": "mode", "op": "eq", "value": "b" }],
      "minLength": 2, "maxLength": 4 },
    { "key": "tags", "type": "multiselect", "custom": true, "maxItems": 2,
      "options": [{ "value": "x", "label": "X" }, { "value": "y", "label": "Y" }] },
    { "key": "extra", "type": "boolean", "when": [{ "key": "tags", "op": "neq", "value": "x" }] },
    { "key": "secret", "type": "string", "hidden": true, "required": true, "default": "kept" },
    { "key": "count", "type": "integer", "minimum": 1, "maximum": 5, "default": 2 },
    { "key": "page", "type": "external", "url": "https://example.com/authorize" }
]"#;

const MODE: usize = 0;
const PATH: usize = 1;
const TAGS: usize = 2;
const EXTRA: usize = 3;
const SECRET: usize = 4;
const COUNT: usize = 5;
const PAGE: usize = 6;

fn prompt(id: &str, owner: &str, fields: &str) -> ElicitationPrompt {
    let form = format!(r#"{{ "id": "{id}", "sessionID": "{owner}", "title": "部署到哪里？", "fields": {fields} }}"#);
    serde_json::from_str(&form).unwrap()
}

fn id(value: &str) -> ElicitationRequestId {
    ElicitationRequestId::new(value).unwrap()
}

fn ask(sessions: &mut SessionService, form: &str, owner: &str, fields: &str) {
    let prompt = prompt(form, owner, fields);
    sessions.apply(Command::ElicitationAsked { generation: EngineGeneration::new(1), prompt }).unwrap();
}

fn edit(sessions: &mut SessionService, field: usize, edit: ElicitationEdit) {
    sessions.apply(Command::EditElicitation { id: id("frm_1"), field, edit }).unwrap();
}

fn typed(text: &str) -> ElicitationEdit {
    ElicitationEdit::Type(text.to_owned())
}

fn asked<'a>(sessions: &'a SessionService, form: &str) -> Option<&'a Elicitation> {
    sessions.snapshot().elicitations.get(&id(form))
}

/// The answer as the engine reads it; `None` while it cannot be sent.
fn answer(sessions: &SessionService) -> Option<serde_json::Value> {
    asked(sessions, "frm_1").unwrap().answer().map(|answer| serde_json::to_value(answer).unwrap())
}

/// Red where an answer that reached nobody counts as given: the user would think that the connector has it. Red also where
/// what nobody asks any more cannot be put away.
#[test]
fn an_answer_nobody_hears_is_lost_and_only_a_question_nobody_asks_any_more_is_put_away() {
    let mut sessions = SessionService::new();
    ask(&mut sessions, "frm_1", "ses_1", r#"[{ "key": "path", "type": "string", "default": "a" }]"#);
    let answer = asked(&sessions, "frm_1").unwrap().answer().unwrap();
    let unheard = |resolution| {
        let owner = asked(&sessions, "frm_1").unwrap().prompt.owner.clone();
        let reply = ElicitationReply { id: id("frm_1"), owner, resolution };
        [true, false].map(|has_ended| reply.unheard(has_ended))
    };
    let offline = Err(ControlFailure::EngineOffline);
    assert_eq!(unheard(ElicitationResolution::Submitted { answer }), [offline; 2]);
    assert_eq!(unheard(ElicitationResolution::Cancelled { message: None }), [Ok(()), offline]);
}

#[test]
fn only_what_is_asked_for_is_shown_and_answered_and_a_wrong_answer_is_not_sent() {
    let mut sessions = SessionService::new();
    ask(&mut sessions, "frm_1", "ses_1", FORM);
    let shown = |sessions: &SessionService| -> Vec<usize> {
        asked(sessions, "frm_1").unwrap().active().iter().map(|(index, _)| *index).collect()
    };
    assert_eq!(shown(&sessions), [MODE, TAGS, COUNT, PAGE], "a condition on what has no answer does not hold");
    assert_eq!(answer(&sessions), None, "the mode is required");

    edit(&mut sessions, MODE, ElicitationEdit::Pick(0));
    assert_eq!(
        answer(&sessions),
        Some(serde_json::json!({ "mode": "a", "secret": "kept", "count": 2.0, "page": true }))
    );
    edit(&mut sessions, MODE, ElicitationEdit::Pick(1));
    assert_eq!(shown(&sessions), [MODE, PATH, TAGS, COUNT, PAGE]);
    for (path, fits) in
        [("", false), ("x", false), ("/x", true), ("/目录", true), ("/目录里", true), ("/目录里面", false)]
    {
        edit(&mut sessions, PATH, typed(path));
        assert_eq!(answer(&sessions).is_some(), fits, "{path}");
    }
    edit(&mut sessions, PATH, typed("/x"));
    for (count, fits) in [("0", false), ("6", false), ("2.5", false), ("三", false), ("NaN", false), (" 5 ", true)] {
        edit(&mut sessions, COUNT, typed(count));
        assert_eq!(answer(&sessions).is_some(), fits, "{count}");
    }

    // In the order they are offered, what was typed after them; a selection of its own rules.
    edit(&mut sessions, TAGS, ElicitationEdit::Pick(1));
    assert_eq!(shown(&sessions), [MODE, PATH, TAGS, EXTRA, COUNT, PAGE]);
    edit(&mut sessions, EXTRA, ElicitationEdit::Pick(0));
    edit(&mut sessions, TAGS, typed("自己的"));
    assert_eq!(
        answer(&sessions),
        Some(serde_json::json!({
            "mode": "b", "path": "/x", "tags": ["y", "自己的"], "extra": true, "secret": "kept", "count": 5.0,
            "page": true
        }))
    );
    edit(&mut sessions, TAGS, ElicitationEdit::Pick(0));
    assert_eq!(answer(&sessions), None, "two at most");
    assert_eq!(shown(&sessions), [MODE, PATH, TAGS, COUNT, PAGE]);

    // Nothing is filled in where nothing is asked for.
    edit(&mut sessions, SECRET, typed("changed"));
    assert_eq!(asked(&sessions, "frm_1").unwrap().typed("secret"), "kept");
}

/// The form of "a hidden default whose condition depends on an earlier answer applies once that answer
/// matches" in `packages/app/src/providers/connect/form-machine.test.ts`.
#[test]
fn a_hidden_default_counts_for_what_depends_on_it_and_is_sent_without_being_shown() {
    let fields = r#"[
        { "key": "region", "type": "string",
          "options": [{ "value": "eu", "label": "EU" }, { "value": "us", "label": "US" }] },
        { "key": "endpoint", "type": "string", "hidden": true, "default": "eu.example",
          "when": [{ "key": "region", "op": "eq", "value": "eu" }] },
        { "key": "tenant", "type": "string", "required": true,
          "when": [{ "key": "endpoint", "op": "eq", "value": "eu.example" }] }
    ]"#;
    let mut sessions = SessionService::new();
    ask(&mut sessions, "frm_1", "ses_1", fields);
    let shown = |sessions: &SessionService| -> Vec<String> {
        asked(sessions, "frm_1").unwrap().active().iter().map(|(_, field)| field.key.clone()).collect()
    };
    assert_eq!((shown(&sessions), answer(&sessions)), (vec![String::from("region")], Some(serde_json::json!({}))));
    edit(&mut sessions, 0, ElicitationEdit::Pick(0));
    assert_eq!(shown(&sessions), ["region", "tenant"], "what depends on a default nobody sees is asked for");
    assert_eq!(answer(&sessions), None, "and is required");
    edit(&mut sessions, 2, typed("acme"));
    let whole = serde_json::json!({ "region": "eu", "endpoint": "eu.example", "tenant": "acme" });
    assert_eq!(answer(&sessions), Some(whole));
    edit(&mut sessions, 0, ElicitationEdit::Pick(1));
    assert_eq!(shown(&sessions), ["region"], "a hidden field has conditions of its own");
    assert_eq!(answer(&sessions), Some(serde_json::json!({ "region": "us" })));
}

/// What nobody is asked says nothing by itself: the engine is the one that knows what it lacks.
#[test]
fn a_hidden_field_without_a_default_says_nothing_and_keeps_nothing_from_being_sent() {
    let fields = r#"[
        { "key": "quiet", "type": "boolean", "hidden": true, "required": true },
        { "key": "loud", "type": "boolean", "hidden": true, "default": false },
        { "key": "why", "type": "string", "required": true, "when": [{ "key": "quiet", "op": "eq", "value": false }] }
    ]"#;
    let mut sessions = SessionService::new();
    ask(&mut sessions, "frm_1", "ses_1", fields);
    assert!(asked(&sessions, "frm_1").unwrap().active().is_empty());
    assert_eq!(answer(&sessions), Some(serde_json::json!({ "loud": false })));
}

/// The form the engine makes of two questions of the assistant (`toField` of
/// `packages/core/src/tool/plugin/question.ts`), after `change`.
fn questions(change: impl FnOnce(&mut serde_json::Value)) -> Elicitation {
    let options = serde_json::json!([{ "value": "SQLite", "label": "SQLite", "description": "One file" }]);
    let mut form = serde_json::json!({ "id": "frm_1", "sessionID": "ses_1", "title": "Questions", "fields": [
        { "key": "q0", "title": "Storage", "description": "Which one?", "type": "string", "options": options, "custom": true },
        { "key": "q1", "title": "Tests", "description": "Which ones?", "type": "multiselect", "options": options, "custom": true },
    ] });
    change(&mut form);
    Elicitation::new(serde_json::from_value(form).unwrap(), EngineGeneration::new(1))
}

#[test]
fn what_the_assistant_asks_is_told_from_the_forms_of_connectors() {
    use serde_json::{Value, json};
    assert!(questions(|_| {}).is_question());
    let others: [fn(&mut Value); 6] = [
        |form| form["title"] = json!("Sign in"),
        |form| form["fields"][1]["key"] = json!("tests"),
        |form| form["fields"][0]["custom"] = json!(false),
        |form| form["fields"][1]["description"] = Value::Null,
        |form| form["fields"][0] = json!({ "key": "q0", "description": "Which one?", "type": "string" }),
        |form| form["fields"] = json!([]),
    ];
    for (index, other) in others.into_iter().enumerate() {
        assert!(!questions(other).is_question(), "{index}");
    }
}

#[test]
fn a_question_of_a_kind_this_build_does_not_know_can_only_be_cancelled() {
    let mut sessions = SessionService::new();
    ask(&mut sessions, "frm_1", "ses_1", r#"[{ "key": "photo", "type": "picture" }]"#);
    assert!(!asked(&sessions, "frm_1").unwrap().is_supported());
    assert_eq!(sessions.settle_elicitation(&id("frm_1"), ElicitationVerdict::Submit), None);
    let reply = sessions.settle_elicitation(&id("frm_1"), ElicitationVerdict::Cancel).unwrap();
    assert_eq!(reply.resolution, ElicitationResolution::Cancelled { message: None });
}

#[test]
fn an_answer_goes_out_once_and_one_the_engine_refuses_can_be_changed() {
    let fields = r#"[{ "key": "name", "type": "string", "required": true }]"#;
    let mut sessions = SessionService::new();
    ask(&mut sessions, "frm_1", "ses_1", fields);
    let submit = |sessions: &mut SessionService| sessions.settle_elicitation(&id("frm_1"), ElicitationVerdict::Submit);
    let replied = |sessions: &mut SessionService, reply: &ElicitationReply, result| {
        sessions.apply(Command::ElicitationReplied { reply: reply.clone(), result }).unwrap();
        asked(sessions, "frm_1").map(|asked| asked.state)
    };
    assert_eq!(submit(&mut sessions), None, "nothing is filled in");
    for failure in [ControlFailure::Refused, ControlFailure::Unconfirmed, ControlFailure::EngineOffline] {
        edit(&mut sessions, 0, typed("甲"));
        let reply = submit(&mut sessions).unwrap();
        assert_eq!(submit(&mut sessions), None, "it is on its way");
        edit(&mut sessions, 0, typed("乙"));
        assert_eq!(asked(&sessions, "frm_1").unwrap().typed("name"), "甲", "what is on its way does not change");
        assert_eq!(replied(&mut sessions, &reply, Err(failure)), Some(ElicitationState::Refused), "{failure:?}");
        assert_eq!(asked(&sessions, "frm_1").unwrap().typed("name"), "甲", "and is kept");
    }
    // The connection came back and asks again: what was filled in stays.
    ask(&mut sessions, "frm_1", "ses_1", fields);
    let reply = submit(&mut sessions).unwrap();
    let ElicitationResolution::Submitted { answer } = &reply.resolution else { panic!("{reply:?}") };
    assert_eq!(answer.get("name"), Some(&ElicitationValue::Text(String::from("甲"))));
    assert_eq!(replied(&mut sessions, &reply, Ok(())), None);

    // The asker still waits when its question was not taken back, so it can be taken back again.
    ask(&mut sessions, "frm_1", "ses_1", fields);
    let cancel = |sessions: &mut SessionService| sessions.settle_elicitation(&id("frm_1"), ElicitationVerdict::Cancel);
    for failure in [ControlFailure::EngineOffline, ControlFailure::Refused, ControlFailure::Unconfirmed] {
        let reply = cancel(&mut sessions).unwrap();
        assert_eq!(replied(&mut sessions, &reply, Err(failure)), Some(ElicitationState::Refused), "{failure:?}");
    }
    let reply = cancel(&mut sessions).unwrap();
    assert_eq!(replied(&mut sessions, &reply, Ok(())), None);
}

#[test]
fn a_question_that_is_over_leaves_nothing_waiting() {
    let fields = r#"[{ "key": "name", "type": "string" }]"#;
    let over = |sessions: &mut SessionService, form: &str, resolution| {
        sessions.apply(Command::ElicitationSettled { id: id(form), resolution }).unwrap();
    };
    let shown = |sessions: &SessionService, chat: Option<&str>| {
        let chat = chat.map(session);
        let asked = sessions.snapshot().elicitation_in(chat.as_ref());
        asked.map(|asked| (asked.prompt.id.as_str().to_owned(), asked.state))
    };
    let waiting = |form: &str| Some((form.to_owned(), ElicitationState::Waiting));
    let late = |form: &str| Some((form.to_owned(), ElicitationState::TimedOut));

    let mut sessions = SessionService::new();
    for chat in ["ses_1", "ses_2"] {
        sessions.apply(Command::ChatOpened { session: session(chat), directory: dir() }).unwrap();
    }
    for (form, owner) in [("frm_1", "ses_1"), ("frm_2", "ses_1"), ("frm_3", "global"), ("frm_4", "ses_of_nobody")] {
        ask(&mut sessions, form, owner, fields);
    }
    assert_eq!(
        (shown(&sessions, Some("ses_1")), shown(&sessions, Some("ses_2"))),
        (waiting("frm_1"), waiting("frm_3"))
    );
    // Answered elsewhere, and taken back by who asked.
    over(&mut sessions, "frm_1", ElicitationResolution::Submitted { answer: Default::default() });
    over(&mut sessions, "frm_3", ElicitationResolution::Cancelled { message: Some(String::from("closed")) });
    assert_eq!(shown(&sessions, Some("ses_1")), waiting("frm_2"));
    assert_eq!(shown(&sessions, None), waiting("frm_4"), "one no chat of this host has is shown wherever the user is");
    over(&mut sessions, "frm_4", ElicitationResolution::Cancelled { message: None });
    assert_eq!(shown(&sessions, None), None);

    // One that waited too long says so and takes no answer, until its chat goes on.
    over(&mut sessions, "frm_2", ElicitationResolution::TimedOut);
    assert_eq!((shown(&sessions, Some("ses_1")), shown(&sessions, Some("ses_2"))), (late("frm_2"), None));
    assert_eq!(sessions.settle_elicitation(&id("frm_2"), ElicitationVerdict::Submit), None);
    let (chat, engine) = (key(1, Some("ses_1")), ScriptedEngine::new([], ReconcileOutcome::Absent));
    sessions.apply(Command::EditDraft { key: chat.clone(), text: String::from("继续") }).unwrap();
    sessions.submit_prompt(&chat, dir(), PromptOrigin::Composer, &engine, &SequentialIdMint::default()).unwrap();
    assert_eq!(shown(&sessions, Some("ses_1")), None);

    // An engine that is gone waits for nothing.
    ask(&mut sessions, "frm_5", "ses_1", fields);
    for (generation, left) in [(1, 1), (2, 0)] {
        let generation = EngineGeneration::new(generation);
        sessions.apply(Command::StreamReconnected { generation }).unwrap();
        assert_eq!(sessions.snapshot().elicitations.len(), left);
    }
}

/// It stands in the chat the subagent works for and in no other one, and is over for that chat when it goes on.
#[test]
fn a_question_of_a_subagent_stands_in_the_chat_it_works_for() {
    let mut sessions = SessionService::new();
    for chat in ["ses_1", "ses_2"] {
        sessions.apply(Command::ChatOpened { session: session(chat), directory: dir() }).unwrap();
    }
    for (helper, works_for) in [("ses_a", "ses_1"), ("ses_b", "ses_a")] {
        let helper = Helper { session: session(helper), works_for: session(works_for), title: None };
        sessions.apply(Command::HelperFound(helper)).unwrap();
    }
    ask(&mut sessions, "frm_1", "ses_b", r#"[{ "key": "name", "type": "string" }]"#);
    let shown = |sessions: &SessionService| {
        let snapshot = sessions.snapshot();
        let chats = [Some(session("ses_1")), Some(session("ses_2")), None];
        chats.map(|chat| snapshot.elicitation_in(chat.as_ref()).map(|asked| asked.state))
    };
    assert_eq!(shown(&sessions), [Some(ElicitationState::Waiting), None, None]);
    sessions
        .apply(Command::ElicitationSettled { id: id("frm_1"), resolution: ElicitationResolution::TimedOut })
        .unwrap();
    assert_eq!(shown(&sessions), [Some(ElicitationState::TimedOut), None, None]);
    let (chat, engine) = (key(1, Some("ses_1")), ScriptedEngine::new([], ReconcileOutcome::Absent));
    sessions.apply(Command::EditDraft { key: chat.clone(), text: String::from("继续") }).unwrap();
    sessions.submit_prompt(&chat, dir(), PromptOrigin::Composer, &engine, &SequentialIdMint::default()).unwrap();
    assert_eq!(shown(&sessions), [None, None, None]);
}
