//! The permission tier of a chat: it travels with each prompt as the agent the prompt names, and a chat
//! goes on in the tier of its last message (execution-permissions EP-08).

use codepuppy_contracts::entities::{EngineGeneration, MessageId};
use codepuppy_contracts::permissions::{ASK_AGENT, PermissionTier, READONLY_AGENT, UNSANDBOXED_AGENT};
use codepuppy_contracts::ports::{IdMintPort, SequentialIdMint, TimestampedIdMint};
use codepuppy_contracts::primitives::AmbiguousCause;
use codepuppy_contracts::session::{DefiniteSendError, PromptAdmission, PromptDelivery};

use super::timeline::message;
use super::{ScriptedEngine, ambiguous, definite, dir, key, session};
use crate::prompt::PromptOrigin;
use crate::service::{SessionService, SubmitOutcome, send_prepared};
use crate::timeline::{EventSeq, HistoryExecution, HistorySnapshot, MessageRole};
use crate::{Command, DraftKey, LastAgent, ReconcileOutcome};

fn engine() -> ScriptedEngine {
    ScriptedEngine::new([], ReconcileOutcome::Absent)
}

fn choose(sessions: &mut SessionService, key: &DraftKey, tier: PermissionTier) {
    sessions.apply(Command::SelectTier { key: key.clone(), tier }).unwrap();
}

/// Sends `text` from `key`; the agent the prompt named.
fn send(
    sessions: &mut SessionService,
    key: &DraftKey,
    text: &str,
    engine: &ScriptedEngine,
    ids: &impl IdMintPort,
) -> Option<String> {
    sessions.apply(Command::EditDraft { key: key.clone(), text: text.to_owned() }).unwrap();
    sessions.submit_prompt(key, dir(), PromptOrigin::Composer, engine, ids).unwrap();
    engine.sent.lock().unwrap().last().unwrap().agent.clone()
}

#[test]
fn a_new_chat_is_automatic_and_each_tier_is_the_agent_its_prompt_names() {
    for (tier, agent) in [
        (PermissionTier::ReadOnly, Some(READONLY_AGENT)),
        (PermissionTier::Ask, Some(ASK_AGENT)),
        (PermissionTier::Auto, None),
        (PermissionTier::FullUnsandboxed, Some(UNSANDBOXED_AGENT)),
    ] {
        let (mut sessions, engine, ids) = (SessionService::new(), engine(), SequentialIdMint::default());
        let new = key(1, None);
        assert_eq!(sessions.snapshot().tier(&new), Some(PermissionTier::Auto));
        choose(&mut sessions, &new, tier);
        assert_eq!(sessions.snapshot().tier(&new), Some(tier));
        assert_eq!(send(&mut sessions, &new, "hi", &engine, &ids).as_deref(), agent, "{tier:?}");
    }
}

#[test]
fn a_chat_goes_on_in_the_tier_of_its_last_message_in_every_window_and_no_other_chat_does() {
    let (mut sessions, engine, ids) = (SessionService::new(), engine(), SequentialIdMint::default());
    let (chat, elsewhere, other) = (key(1, Some("ses_1")), key(2, Some("ses_1")), key(1, Some("ses_2")));
    choose(&mut sessions, &chat, PermissionTier::Ask);
    assert_eq!(sessions.snapshot().tier(&elsewhere), None, "it is chosen for the next message here");
    assert_eq!(send(&mut sessions, &chat, "one", &engine, &ids).as_deref(), Some(ASK_AGENT));

    assert_eq!(send(&mut sessions, &chat, "two", &engine, &ids).as_deref(), Some(ASK_AGENT), "nobody chose anew");
    assert_eq!(sessions.snapshot().tier(&elsewhere), Some(PermissionTier::Ask));
    assert_eq!(sessions.snapshot().tier(&other), None);
    assert_eq!(send(&mut sessions, &elsewhere, "three", &engine, &ids).as_deref(), Some(ASK_AGENT));
}

/// Whoever puts the agent of a prompt in force has to know which tier the chat showed: the session may have been
/// left with another one.
#[test]
fn a_prompt_says_which_tier_its_chat_showed() {
    let (mut sessions, engine, ids) = (SessionService::new(), engine(), SequentialIdMint::default());
    let shown = |engine: &ScriptedEngine| engine.sent.lock().unwrap().last().unwrap().tier;
    let (new, unknown) = (key(1, None), key(1, Some("ses_9")));
    send(&mut sessions, &new, "hi", &engine, &ids);
    assert_eq!(shown(&engine), Some(PermissionTier::Auto));
    send(&mut sessions, &unknown, "hi", &engine, &ids);
    assert_eq!(shown(&engine), None);
    choose(&mut sessions, &unknown, PermissionTier::Ask);
    send(&mut sessions, &unknown, "hi", &engine, &ids);
    assert_eq!(shown(&engine), Some(PermissionTier::Ask));
}

/// A message with full access still waits as the user goes on with an automatic one. The engine is in full access by the
/// time it gets that, so the message has to say what it goes out with.
#[test]
fn an_automatic_message_behind_one_with_full_access_names_what_it_runs_with() {
    let (mut sessions, engine, ids) = (SessionService::new(), engine(), SequentialIdMint::default());
    // The engine's own agent runs the chat, and what is automatic names none.
    let new = key(1, None);
    assert_eq!(send(&mut sessions, &new, "one", &engine, &ids), None);
    let started = sessions.take_started_chats().remove(0);
    let chat = DraftKey { session: Some(started.session), ..new };
    let named = |sessions: &mut SessionService, text: &str, tier| {
        choose(sessions, &chat, tier);
        sessions.apply(Command::EditDraft { key: chat.clone(), text: text.to_owned() }).unwrap();
        let waits = sessions.prepare_prompt_submission(&chat, dir(), PromptOrigin::Composer, &ids).unwrap();
        waits.submission().agent.clone()
    };
    assert_eq!(named(&mut sessions, "two", PermissionTier::FullUnsandboxed).as_deref(), Some(UNSANDBOXED_AGENT));
    assert_eq!(named(&mut sessions, "three", PermissionTier::Auto).as_deref(), Some("build"));
}

/// The user pressed for the wider one first. Whatever is heard late of that message, by its answer, by a look-up or by
/// the event stream, the chat goes on in the tier of the last press.
#[test]
fn what_is_heard_late_of_an_earlier_message_does_not_change_the_tier_of_the_last_press() {
    let settled = |heard: fn(&mut SessionService, &MessageId)| {
        let (mut sessions, ids) = (SessionService::new(), SequentialIdMint::default());
        let chat = key(1, Some("ses_1"));
        let press = |sessions: &mut SessionService, text: &str, tier| {
            choose(sessions, &chat, tier);
            sessions.apply(Command::EditDraft { key: chat.clone(), text: text.to_owned() }).unwrap();
            sessions.prepare_prompt_submission(&chat, dir(), PromptOrigin::Composer, &ids).unwrap()
        };
        let wide = press(&mut sessions, "one", PermissionTier::FullUnsandboxed);
        let narrow = press(&mut sessions, "two", PermissionTier::ReadOnly);
        let (first, last) = (wide.submission().message_id.clone(), narrow.submission().message_id.clone());
        sessions.begin_prompt_submission(narrow);
        sessions.settle_prompt_submission(&last, PromptAdmission::Admitted.into()).unwrap();
        assert_eq!(sessions.snapshot().tier(&chat), Some(PermissionTier::ReadOnly));
        heard(&mut sessions, &first);
        sessions.snapshot().tier(&chat)
    };
    let by_its_answer = settled(|sessions, id| {
        let waits = sessions.snapshot().outgoing[id].to_prepared();
        sessions.begin_prompt_submission(waits);
        sessions.settle_prompt_submission(id, PromptAdmission::Admitted.into()).unwrap();
    });
    let by_a_look_up = settled(|sessions, id| sessions.settle_outgoing_delivered(id));
    assert_eq!([by_its_answer, by_a_look_up], [Some(PermissionTier::ReadOnly); 2]);
}

/// The engine keeps the agent of a chat until a prompt names another one, so going back to automatic
/// names one.
#[test]
fn a_chat_that_goes_back_to_automatic_names_the_agent_that_works_in_the_sandbox() {
    let (mut sessions, engine, ids) = (SessionService::new(), engine(), SequentialIdMint::default());
    let chat = key(1, Some("ses_1"));
    choose(&mut sessions, &chat, PermissionTier::FullUnsandboxed);
    assert_eq!(send(&mut sessions, &chat, "one", &engine, &ids).as_deref(), Some(UNSANDBOXED_AGENT));
    choose(&mut sessions, &chat, PermissionTier::Auto);
    assert_eq!(sessions.snapshot().tier(&chat), Some(PermissionTier::Auto));
    assert_eq!(send(&mut sessions, &chat, "two", &engine, &ids).as_deref(), Some("build"));
    assert_eq!(send(&mut sessions, &chat, "three", &engine, &ids).as_deref(), Some("build"));
}

/// A chat from before this host started may be read-only: saying it is automatic, or making it so, would
/// give the assistant more than the user left it.
#[test]
fn a_chat_nothing_is_known_of_goes_on_as_the_engine_has_it_until_a_tier_is_chosen() {
    let (mut sessions, engine, ids) = (SessionService::new(), engine(), SequentialIdMint::default());
    let chat = key(1, Some("ses_1"));
    assert_eq!(sessions.snapshot().tier(&chat), None);
    assert_eq!(send(&mut sessions, &chat, "one", &engine, &ids), None);
    assert_eq!(sessions.snapshot().tier(&chat), None);
    choose(&mut sessions, &chat, PermissionTier::Auto);
    assert_eq!(send(&mut sessions, &chat, "two", &engine, &ids).as_deref(), Some("build"));
    assert_eq!(sessions.snapshot().tier(&chat), Some(PermissionTier::Auto));
}

/// A history read after a restart says what the last prompt of the chat went to.
#[test]
fn a_chat_from_before_this_start_goes_on_in_the_tier_its_history_says() {
    let (mut sessions, engine, ids) = (SessionService::new(), engine(), SequentialIdMint::default());
    let user = |id: &str| message(id, MessageRole::User, Vec::new());
    let history = |before: &[MessageId], id: &str, agent: Option<&str>| HistorySnapshot {
        generation: EngineGeneration::new(1),
        seq: EventSeq::new(0),
        messages: before.iter().map(MessageId::as_str).chain([id]).map(user).collect(),
        execution: HistoryExecution::Idle,
        inbox: Vec::new(),
        checkpoint: None,
        last_agent: Some(LastAgent { message_id: MessageId::new(id).unwrap(), agent: agent.map(str::to_owned) }),
        last_model: None,
    };
    for (id, agent, tier) in [
        ("ses_ask", Some(ASK_AGENT), PermissionTier::Ask),
        ("ses_read", Some(READONLY_AGENT), PermissionTier::ReadOnly),
        ("ses_open", Some(UNSANDBOXED_AGENT), PermissionTier::FullUnsandboxed),
        ("ses_build", Some("build"), PermissionTier::Auto),
        ("ses_own", None, PermissionTier::Auto),
    ] {
        let chat = key(1, Some(id));
        assert_eq!(sessions.snapshot().tier(&chat), None, "{id}");
        sessions.apply_history(session(id), history(&[], "msg_0", agent)).unwrap();
        assert_eq!(sessions.snapshot().tier(&chat), Some(tier), "{id}");
        assert_eq!(send(&mut sessions, &chat, "one", &engine, &ids).as_deref(), agent, "{id}");
    }

    // What was sent here since is not replaced by a history that is older than that.
    let chat = key(1, Some("ses_ask"));
    choose(&mut sessions, &chat, PermissionTier::ReadOnly);
    send(&mut sessions, &chat, "two", &engine, &ids);
    sessions.apply_history(session("ses_ask"), history(&[], "msg_0", Some(ASK_AGENT))).unwrap();
    assert_eq!(sessions.snapshot().tier(&chat), Some(PermissionTier::ReadOnly));
    // Another client of the same engine sent there later.
    sessions.apply_history(session("ses_ask"), history(&engine.sent_ids(), "msg_z", Some(ASK_AGENT))).unwrap();
    assert_eq!(sessions.snapshot().tier(&chat), Some(PermissionTier::Ask));
    // The engine's own agent has a name in the history. No prompt has to name it for that.
    let own = key(1, Some("ses_own"));
    sessions.apply_history(session("ses_own"), history(&engine.sent_ids(), "msg_z", Some("build"))).unwrap();
    assert_eq!(send(&mut sessions, &own, "three", &engine, &ids), None);
}

/// `restore` (AC-12 of the four tiers): what waits in a chat goes on in the tier it was sent in, not in the one that
/// was picked since and never sent.
#[test]
fn the_tier_a_chat_was_sent_in_is_not_the_one_picked_for_the_next_prompt() {
    let (mut sessions, engine, ids) = (SessionService::new(), engine(), SequentialIdMint::default());
    let chat = key(1, Some("ses_1"));
    assert_eq!(sessions.snapshot().submitted_tier(&chat), None);
    for (sent, picked) in [
        (PermissionTier::FullUnsandboxed, PermissionTier::ReadOnly),
        (PermissionTier::Ask, PermissionTier::FullUnsandboxed),
    ] {
        choose(&mut sessions, &chat, sent);
        send(&mut sessions, &chat, "one", &engine, &ids);
        choose(&mut sessions, &chat, picked);
        let tiers = (sessions.snapshot().tier(&chat), sessions.snapshot().submitted_tier(&chat));
        assert_eq!(tiers, (Some(picked), Some(sent)));
    }
}

/// The first prompt may be learned to be admitted only after the second one was.
#[test]
fn an_admission_learned_late_does_not_bring_an_earlier_tier_back() {
    let (mut sessions, ids) = (SessionService::new(), SequentialIdMint::default());
    let engine = ScriptedEngine::new([ambiguous(AmbiguousCause::Timeout)], ReconcileOutcome::StillUnknown);
    let chat = key(1, Some("ses_1"));
    choose(&mut sessions, &chat, PermissionTier::Auto);
    send(&mut sessions, &chat, "one", &engine, &ids);
    choose(&mut sessions, &chat, PermissionTier::ReadOnly);
    send(&mut sessions, &chat, "two", &engine, &ids);
    let first = engine.sent_ids()[0].clone();
    sessions.settle_reconcile_probe(&first, ReconcileOutcome::Accepted).unwrap();
    assert_eq!(sessions.snapshot().tier(&chat), Some(PermissionTier::ReadOnly));
}

#[test]
fn a_prompt_on_its_way_keeps_the_tier_it_was_sent_with_and_the_choice_made_since_is_for_the_next() {
    let (mut sessions, engine, ids) = (SessionService::new(), engine(), SequentialIdMint::default());
    let chat = key(1, None);
    choose(&mut sessions, &chat, PermissionTier::ReadOnly);
    sessions.apply(Command::EditDraft { key: chat.clone(), text: String::from("one") }).unwrap();
    let prepared = sessions.prepare_prompt_submission(&chat, dir(), PromptOrigin::Composer, &ids).unwrap();
    let submission = prepared.submission().clone();
    sessions.begin_prompt_submission(prepared);

    choose(&mut sessions, &chat, PermissionTier::FullUnsandboxed);
    let record = &sessions.snapshot().submissions[&submission.message_id];
    assert_eq!(record.submission.agent.as_deref(), Some(READONLY_AGENT));
    let sent =
        sessions.settle_prompt_submission(&submission.message_id, send_prepared(&engine, &submission, None)).unwrap();
    let SubmitOutcome::Admitted { session_id: Some(started), .. } = sent else { panic!("{sent:?}") };

    // The new chat became a session: the choice goes along, and the next new chat starts automatic.
    let bound = DraftKey { session: Some(started.clone()), ..chat.clone() };
    assert_eq!(sessions.snapshot().tier(&bound), Some(PermissionTier::FullUnsandboxed));
    assert_eq!(sessions.snapshot().tier(&chat), Some(PermissionTier::Auto));
    let other_window = DraftKey { session: Some(started), ..key(2, None) };
    assert_eq!(
        sessions.snapshot().tier(&other_window),
        Some(PermissionTier::ReadOnly),
        "the last message was read-only"
    );
    assert_eq!(send(&mut sessions, &bound, "two", &engine, &ids).as_deref(), Some(UNSANDBOXED_AGENT));
}

/// Another window may have changed the tier of the chat meanwhile; the same words under another agent
/// would be another message, and the engine might answer both.
#[test]
fn a_prompt_whose_outcome_is_unknown_is_sent_again_as_the_same_message() {
    let (mut sessions, ids) = (SessionService::new(), SequentialIdMint::default());
    let engine = ScriptedEngine::new(
        [ambiguous(AmbiguousCause::Timeout), PromptAdmission::Admitted, PromptAdmission::Admitted],
        ReconcileOutcome::StillUnknown,
    );
    let (chat, elsewhere) = (key(1, Some("ses_1")), key(2, Some("ses_1")));
    send(&mut sessions, &chat, "one", &engine, &ids);
    choose(&mut sessions, &elsewhere, PermissionTier::Ask);
    send(&mut sessions, &elsewhere, "other", &engine, &ids);
    send(&mut sessions, &chat, "one", &engine, &ids);
    let sent = engine.sent_ids();
    assert_eq!((sent.len(), &sent[0]), (3, &sent[2]), "the engine admits it once");

    // U-39 (design 4.12): changing only the permission tier after a timeout keeps the same message id
    // and computes the execution agent name anew from the tier of now.
    for (index, (from, to, expected_agent)) in [
        (PermissionTier::Auto, PermissionTier::Ask, Some(ASK_AGENT)),
        (PermissionTier::Auto, PermissionTier::ReadOnly, Some(READONLY_AGENT)),
        (PermissionTier::FullUnsandboxed, PermissionTier::Auto, Some("build")),
    ]
    .into_iter()
    .enumerate()
    {
        let refused = ScriptedEngine::new([ambiguous(AmbiguousCause::Timeout)], ReconcileOutcome::StillUnknown);
        let chat_id = format!("ses_tier_retry_{index}");
        let last = key(3 + index as u64, Some(&chat_id));
        choose(&mut sessions, &last, from);
        send(&mut sessions, &last, "甲", &refused, &ids);
        choose(&mut sessions, &last, to);
        assert_eq!(send(&mut sessions, &last, "甲", &refused, &ids).as_deref(), expected_agent, "{from:?} -> {to:?}");
        let sent = refused.sent.lock().unwrap();
        assert_eq!(sent.len(), 2, "{from:?} -> {to:?}");
        assert_eq!(sent[0].message_id, sent[1].message_id, "{from:?} -> {to:?}");
        assert_eq!(sent[1].tier, Some(to), "{from:?} -> {to:?}");
        assert_eq!(
            sessions.snapshot().admitted.get(&session(&chat_id)),
            Some(&vec![sent[0].message_id.clone()]),
            "{from:?} -> {to:?}"
        );
    }
}

#[test]
fn a_tier_overrides_the_agent_the_user_picked_until_the_chat_is_automatic_again() {
    let (mut sessions, engine, ids) = (SessionService::new(), engine(), SequentialIdMint::default());
    let chat = key(1, Some("ses_1"));
    let pick = |sessions: &mut SessionService| {
        let agent = Some(String::from("reviewer"));
        sessions.apply(Command::SetDraftAgent { key: chat.clone(), agent }).unwrap();
    };
    pick(&mut sessions);
    choose(&mut sessions, &chat, PermissionTier::Ask);
    assert_eq!(send(&mut sessions, &chat, "one", &engine, &ids).as_deref(), Some(ASK_AGENT));
    pick(&mut sessions);
    choose(&mut sessions, &chat, PermissionTier::Auto);
    assert_eq!(send(&mut sessions, &chat, "two", &engine, &ids).as_deref(), Some("reviewer"));
    assert_eq!(sessions.snapshot().tier(&chat), Some(PermissionTier::Auto));
    assert_eq!(send(&mut sessions, &chat, "three", &engine, &ids).as_deref(), Some("reviewer"), "it stays");
}

/// An unconfirmed message read from the disk belongs to an earlier run (`handed_over_at`), so neither its presence nor
/// finding it admitted later overrides a tier the user chose in this run.
#[test]
fn a_message_read_from_the_disk_does_not_override_a_tier_chosen_in_this_run() {
    use crate::UnsentTexts;

    let (mut earlier, ids) = (SessionService::new(), SequentialIdMint::default());
    let unanswered = ScriptedEngine::new([ambiguous(AmbiguousCause::Timeout)], ReconcileOutcome::StillUnknown);
    let chat = key(1, Some("ses_1"));
    choose(&mut earlier, &chat, PermissionTier::FullUnsandboxed);
    send(&mut earlier, &chat, "from-before", &unanswered, &ids);
    let old_id = unanswered.sent_ids()[0].clone();
    earlier.keep_drafts();
    let on_disk = earlier.snapshot().unsent.encode();

    // 1. User already sent in ReadOnly during staged startup before UnsentRead arrives.
    let (mut sessions, live) = (SessionService::new(), engine());
    choose(&mut sessions, &chat, PermissionTier::ReadOnly);
    send(&mut sessions, &chat, "chosen-now", &live, &ids);
    sessions.apply(Command::UnsentRead { texts: UnsentTexts::decode(&on_disk).unwrap() }).unwrap();
    assert_eq!(sessions.snapshot().submitted_tier(&chat), Some(PermissionTier::ReadOnly));
    sessions.settle_reconcile_probe(&old_id, ReconcileOutcome::Accepted).unwrap();
    assert_eq!(
        (sessions.snapshot().tier(&chat), sessions.snapshot().submitted_tier(&chat)),
        (Some(PermissionTier::ReadOnly), Some(PermissionTier::ReadOnly)),
    );

    // 2. User pressed Compact in ReadOnly before UnsentRead; old message reconciles before CompactAnswered returns.
    let mut sessions = SessionService::new();
    choose(&mut sessions, &chat, PermissionTier::ReadOnly);
    assert!(sessions.compact_chat(&chat, dir()).is_some());
    sessions.apply(Command::UnsentRead { texts: UnsentTexts::decode(&on_disk).unwrap() }).unwrap();
    sessions.settle_reconcile_probe(&old_id, ReconcileOutcome::Accepted).unwrap();
    sessions
        .apply(Command::CompactAnswered {
            session: session("ses_1"),
            tier: Some(PermissionTier::ReadOnly),
            result: Ok(()),
        })
        .unwrap();
    assert_eq!(sessions.snapshot().tier(&chat), Some(PermissionTier::ReadOnly));
}

/// What an earlier run sent last holds after a restart, whatever a message before it was sent in and whatever is heard
/// of that one: also before the history of the chat is read, and also for one that was sent once more.
#[test]
fn after_a_restart_a_chat_goes_on_in_the_tier_of_the_last_press() {
    use crate::outgoing::{OutgoingStep, QueuedProbe, StepOutcome};
    use crate::unsent::UnsentTexts;

    let timed_out = || ScriptedEngine::new([ambiguous(AmbiguousCause::Timeout)], ReconcileOutcome::StillUnknown);
    let (chat, elsewhere) = (key(1, Some("ses_1")), key(2, Some("ses_1")));
    let (read_only, open) = (PermissionTier::ReadOnly, PermissionTier::FullUnsandboxed);
    for (first, last, is_sent_again) in [(open, read_only, false), (read_only, open, false), (read_only, open, true)] {
        let (mut earlier, ids) = (SessionService::new(), SequentialIdMint::default());
        let silent = timed_out();
        choose(&mut earlier, &chat, first);
        send(&mut earlier, &chat, "tidy up", &silent, &ids);
        let old = silent.sent_ids()[0].clone();
        let from = if is_sent_again { &elsewhere } else { &chat };
        choose(&mut earlier, from, last);
        let live = engine();
        send(&mut earlier, from, "look at it", &live, &ids);
        let new = live.sent_ids()[0].clone();
        earlier.settle_outgoing_delivered(&new);
        let expected = if is_sent_again { first } else { last };
        if is_sent_again {
            let silent = timed_out();
            send(&mut earlier, &chat, "tidy up", &silent, &ids);
            assert_eq!(silent.sent_ids(), std::slice::from_ref(&old), "it is the same message");
        }
        earlier.keep_drafts();
        let kept = earlier.snapshot().unsent.encode();

        for heard in [QueuedProbe::Absent, QueuedProbe::StillQueued, QueuedProbe::Delivered] {
            let mut sessions = SessionService::new();
            sessions.apply(Command::UnsentRead { texts: UnsentTexts::decode(&kept).unwrap() }).unwrap();
            let what = format!("{first:?}, then {last:?}, sent again: {is_sent_again}, {heard:?}");
            assert_eq!(sessions.snapshot().tier(&elsewhere), Some(expected), "{what}: nothing is read yet");
            let last_agent = LastAgent { message_id: new.clone(), agent: last.agent_name().map(str::to_owned) };
            let history = HistorySnapshot {
                generation: EngineGeneration::new(2),
                seq: EventSeq::new(0),
                messages: Vec::new(),
                execution: HistoryExecution::Idle,
                inbox: Vec::new(),
                checkpoint: None,
                last_agent: Some(last_agent),
                last_model: None,
            };
            sessions.apply_history(session("ses_1"), history).unwrap();
            assert_eq!(sessions.snapshot().tier(&elsewhere), Some(expected), "{what}: its history is read");
            if !is_sent_again {
                // The engine took the later one in after it, so it is in that one's tier.
                assert_eq!(sessions.snapshot().submitted_tier(&elsewhere), Some(expected), "{what}");
            }
            let (id, engine) = (old.clone(), EngineGeneration::new(2));
            let ask = OutgoingStep::Ask { id: id.clone(), engine, session: session("ses_1") };
            sessions.begin_outgoing_step(&ask);
            sessions.settle_step_outcome(StepOutcome::Asked { id, engine, probe: heard, fence_revoked: false }, 0);
            // Where nobody has the one that was sent again, what holds is with its words in the composer.
            if !(is_sent_again && heard == QueuedProbe::Absent) {
                assert_eq!(sessions.snapshot().tier(&elsewhere), Some(expected), "{what}: it was looked for");
            }
        }
    }
}

/// A message whose outcome nobody knows was sent with full access, and then the application was started again. The
/// history names the message that ran last, and with that what came before it: whatever was pressed before that, by which
/// the clock says nothing. Where nobody here knows a press of it, full access may still be on. A press of this run is
/// after all of them, also when the clock was turned back meanwhile.
#[test]
fn after_a_restart_the_history_says_which_message_was_the_last() {
    use crate::unsent::UnsentTexts;

    let (read, full) = (PermissionTier::ReadOnly, PermissionTier::FullUnsandboxed);
    let ids = |started: i64| TimestampedIdMint::new(1_798_000_000_000 + started, 7);
    let silent = ScriptedEngine::new([ambiguous(AmbiguousCause::Timeout)], ReconcileOutcome::StillUnknown);
    let (chat, elsewhere) = (key(1, Some("ses_1")), key(2, Some("ses_1")));
    let mut earlier = SessionService::new();
    choose(&mut earlier, &chat, full);
    send(&mut earlier, &chat, "tidy up", &silent, &ids(500));
    let ours = |started: i64| ids(started).mint_message_id().unwrap().as_str().to_owned();
    for (last, was_pressed_since, chosen, bound) in [
        (ours(900), true, read, read),
        (ours(100), true, read, read),
        (ours(100), false, full, full),
        (String::from("msg_2b6f0c1de001q3w9"), false, full, full),
        (String::from("msg_00000c1de001q3w9"), false, full, full),
    ] {
        let mut earlier = earlier.clone();
        if was_pressed_since {
            choose(&mut earlier, &chat, read);
            let started = if last == ours(900) { 900 } else { 100 };
            send(&mut earlier, &chat, "look at it", &engine(), &ids(started));
            earlier.settle_outgoing_delivered(&MessageId::new(&*last).unwrap());
        }
        earlier.keep_drafts();
        let kept = earlier.snapshot().unsent.encode();
        let mut sessions = SessionService::new();
        sessions.apply(Command::UnsentRead { texts: UnsentTexts::decode(&kept).unwrap() }).unwrap();
        let message_id = MessageId::new(&*last).unwrap();
        let history = HistorySnapshot {
            generation: EngineGeneration::new(2),
            seq: EventSeq::new(0),
            messages: Vec::new(),
            execution: HistoryExecution::Idle,
            inbox: Vec::new(),
            checkpoint: None,
            last_agent: Some(LastAgent { message_id, agent: Some(READONLY_AGENT.to_owned()) }),
            last_model: None,
        };
        sessions.apply_history(session("ses_1"), history).unwrap();
        let of = |sessions: &SessionService| {
            let snapshot = sessions.snapshot();
            (snapshot.tier(&elsewhere), snapshot.submitted_tier(&elsewhere))
        };
        assert_eq!(of(&sessions), (Some(chosen), Some(bound)), "{last}");

        choose(&mut sessions, &elsewhere, PermissionTier::Ask);
        send(&mut sessions, &elsewhere, "and now", &engine(), &ids(200));
        assert_eq!(of(&sessions), (Some(PermissionTier::Ask), Some(PermissionTier::Ask)), "{last}: this run is later");
    }
}

/// Which press came later is written down: neither the ids say it nor the clock, which was turned back between two runs.
/// The tier that was chosen last holds however often the application starts again, and so it does where a history names a
/// message of before that.
#[test]
fn a_tier_that_was_left_does_not_come_back_with_the_clock() {
    use crate::unsent::UnsentTexts;

    let (read, full) = (PermissionTier::ReadOnly, PermissionTier::FullUnsandboxed);
    let ids = |started: i64| TimestampedIdMint::new(1_798_000_000_000 + started, 7);
    let restarted = |sessions: &mut SessionService| {
        sessions.keep_drafts();
        let texts = UnsentTexts::decode(&sessions.snapshot().unsent.encode()).unwrap();
        let mut next = SessionService::new();
        next.apply(Command::UnsentRead { texts }).unwrap();
        next
    };
    let (chat, elsewhere) = (key(1, Some("ses_1")), key(2, Some("ses_1")));
    let silent = ScriptedEngine::new([ambiguous(AmbiguousCause::Timeout)], ReconcileOutcome::StillUnknown);
    let (mut sessions, first) = (SessionService::new(), ids(500));
    choose(&mut sessions, &chat, full);
    send(&mut sessions, &chat, "hello", &engine(), &first);
    send(&mut sessions, &chat, "tidy up", &silent, &first);
    let mut sessions = restarted(&mut sessions);
    choose(&mut sessions, &elsewhere, read);
    let live = engine();
    send(&mut sessions, &elsewhere, "look at it", &live, &ids(200));
    sessions.settle_outgoing_delivered(&live.sent_ids()[0]);
    assert_eq!(sessions.snapshot().tier(&elsewhere), Some(read), "it was pressed last");
    for start in 2..=3 {
        sessions = restarted(&mut sessions);
        assert_eq!(sessions.snapshot().tier(&elsewhere), Some(read), "start {start}");
    }
}

/// A window can be there before the document of the runs before is read. What is sent from it by then was pressed after
/// everything in that.
#[test]
fn what_is_sent_before_the_document_is_read_was_pressed_after_all_of_it() {
    use crate::unsent::UnsentTexts;

    let (read, full) = (PermissionTier::ReadOnly, PermissionTier::FullUnsandboxed);
    let (chat, ids) = (key(1, Some("ses_1")), SequentialIdMint::default());
    let mut earlier = SessionService::new();
    choose(&mut earlier, &chat, full);
    send(&mut earlier, &chat, "one", &engine(), &ids);
    let silent = ScriptedEngine::new([ambiguous(AmbiguousCause::Timeout)], ReconcileOutcome::StillUnknown);
    send(&mut earlier, &chat, "two", &silent, &ids);
    earlier.keep_drafts();
    let kept = UnsentTexts::decode(&earlier.snapshot().unsent.encode()).unwrap();

    let mut sessions = SessionService::new();
    choose(&mut sessions, &chat, read);
    sessions.apply(Command::EditDraft { key: chat.clone(), text: String::from("three") }).unwrap();
    sessions.prepare_prompt_submission(&chat, dir(), PromptOrigin::Composer, &ids).unwrap();
    sessions.apply(Command::UnsentRead { texts: kept }).unwrap();
    assert_eq!(sessions.snapshot().tier(&key(2, Some("ses_1"))), Some(read));
}

/// The chat is in `Ask`. A switch to another tier, by sending a waiting message now or by summing up, was asked for and
/// nobody knows whether the engine did it: until something confirms a tier it may be in either, so the next press names
/// its own.
#[test]
fn a_switch_nobody_confirmed_counts_until_a_tier_is_confirmed() {
    use codepuppy_contracts::entities::InboxItemId;

    use super::timeline::live;
    use crate::dock::{DockEffect, InboxEvent, QueuedPrompt};
    use crate::timeline::TimelineEvent;
    use crate::{ControlFailure, EngineControl, SessionEffect};

    let ways = [("sent now", false), ("summed up", true)];
    let mut seen = Vec::new();
    for (way, sums_up) in ways {
        let mut sessions = SessionService::new();
        let (chat, ses) = (key(1, Some("ses_1")), session("ses_1"));
        let engine = ScriptedEngine::new([PromptAdmission::Admitted], ReconcileOutcome::StillUnknown);
        let ids = SequentialIdMint::default();
        sessions.apply_live_event(ses.clone(), live(1, 1, TimelineEvent::ExecutionStarted { turn_id: None }));
        sessions.apply(Command::SelectTier { key: chat.clone(), tier: PermissionTier::Ask }).unwrap();
        sessions.apply(Command::EditDraft { key: chat.clone(), text: String::from("waits") }).unwrap();
        sessions.submit_prompt(&chat, dir(), PromptOrigin::Composer, &engine, &ids).unwrap();
        let item = InboxItemId::new("msg_elsewhere").unwrap();
        let queued = QueuedPrompt {
            id: item.clone(),
            text: String::from("waits"),
            files: Vec::new(),
            delivery: PromptDelivery::Queue,
        };
        sessions.apply_live_event(ses.clone(), live(1, 2, TimelineEvent::Inbox(InboxEvent::Enqueued { item: queued })));
        sessions.take_effects();

        let choose = |sessions: &mut SessionService, tier| {
            sessions.apply(Command::SelectTier { key: chat.clone(), tier }).unwrap();
        };
        let now = |sessions: &mut SessionService| {
            sessions.apply(Command::SendNow { key: chat.clone(), directory: dir(), item: item.clone() }).unwrap();
            let effects = sessions.take_effects();
            let [SessionEffect::Dock(DockEffect::SendNow(request))] = effects.as_slice() else { panic!("{effects:?}") };
            request.clone()
        };
        let may_be_in = |sessions: &SessionService| sessions.snapshot().submitted_tier(&chat);
        choose(&mut sessions, PermissionTier::FullUnsandboxed);
        let lost = Err(ControlFailure::Unconfirmed);
        let answered = if sums_up {
            let asked = sessions.compact_chat(&chat, dir());
            let Some(EngineControl::Compact { session, tier, .. }) = asked else { panic!("{asked:?}") };
            Command::CompactAnswered { session, tier, result: lost }
        } else {
            Command::SendNowAnswered { request: now(&mut sessions), result: lost }
        };
        sessions.apply(answered).unwrap();
        choose(&mut sessions, PermissionTier::Ask);
        let widest = may_be_in(&sessions);
        let request = now(&mut sessions);
        let named = (request.tier, request.is_chosen);
        sessions.apply(Command::SendNowAnswered { request, result: Ok(()) }).unwrap();
        seen.push((way, widest, named, may_be_in(&sessions)));
    }
    let (ask, open) = (Some(PermissionTier::Ask), Some(PermissionTier::FullUnsandboxed));
    assert_eq!(seen, ways.map(|(way, _)| (way, open, (ask, true), ask)));
}

/// "Send now" is a press as any other. The message goes on in the tier that was chosen then, also where the engine is in
/// that already and is asked for none: the next engine gets it in that, and not in the wider one it was written in. With
/// the same tier it goes on as it is, with the agent it names.
#[test]
fn a_message_that_is_sent_now_goes_on_in_the_tier_of_that_press() {
    use codepuppy_contracts::entities::InboxItemId;

    use super::timeline::live;
    use crate::SessionEffect;
    use crate::dock::{DockEffect, InboxEvent, QueuedPrompt};
    use crate::timeline::TimelineEvent;

    let ways = [
        (PermissionTier::FullUnsandboxed, None, PermissionTier::ReadOnly),
        (PermissionTier::FullUnsandboxed, None, PermissionTier::FullUnsandboxed),
        (PermissionTier::Auto, Some("explains"), PermissionTier::Auto),
    ];
    let seen = ways.map(|(written_in, agent, now_in)| {
        let (mut sessions, ids) = (SessionService::new(), SequentialIdMint::default());
        let (chat, ses) = (key(1, Some("ses_1")), session("ses_1"));
        let engine = ScriptedEngine::new([], ReconcileOutcome::StillUnknown);
        sessions.apply_live_event(ses.clone(), live(1, 1, TimelineEvent::ExecutionStarted { turn_id: None }));
        let mut items = Vec::new();
        for (text, tier) in [("waits", written_in), ("and this", now_in)] {
            choose(&mut sessions, &chat, tier);
            if let Some(agent) = agent {
                sessions.apply(Command::SetDraftAgent { key: chat.clone(), agent: Some(agent.to_owned()) }).unwrap();
            }
            send(&mut sessions, &chat, text, &engine, &ids);
            let id = InboxItemId::new(engine.sent_ids().pop().unwrap().as_str()).unwrap();
            let item = QueuedPrompt {
                id: id.clone(),
                text: text.to_owned(),
                files: Vec::new(),
                delivery: PromptDelivery::Queue,
            };
            let seq = 2 + items.len() as u64;
            sessions.apply_live_event(ses.clone(), live(1, seq, TimelineEvent::Inbox(InboxEvent::Enqueued { item })));
            items.push(id);
        }
        sessions.take_effects();
        sessions.apply(Command::SendNow { key: chat, directory: dir(), item: items[0].clone() }).unwrap();
        let effects = sessions.take_effects();
        let [SessionEffect::Dock(DockEffect::SendNow(request))] = effects.as_slice() else { panic!("{effects:?}") };
        let goes_on = &sessions.snapshot().outgoing[&engine.sent_ids()[0]].submission;
        (request.is_chosen, goes_on.tier, goes_on.agent.clone())
    });
    let agents = [READONLY_AGENT, UNSANDBOXED_AGENT, "explains"].map(|agent| Some(agent.to_owned()));
    let expected = ways.iter().zip(agents).map(|((_, _, now_in), agent)| (false, Some(*now_in), agent));
    assert_eq!(seen.to_vec(), expected.collect::<Vec<_>>());
}

/// A retry that is refused for certain takes back only itself, and one nobody heard of nothing of the one before. What
/// the first went out in counts until it is known, and is what the chat ran in once it is found. Of several nobody heard
/// of the widest counts.
#[test]
fn a_later_attempt_leaves_what_the_one_before_went_out_in() {
    let (open, read) = (PermissionTier::FullUnsandboxed, PermissionTier::ReadOnly);
    let refused = || definite(DefiniteSendError::SelectionFailed);
    let lost = || ambiguous(AmbiguousCause::Timeout);
    let ways = [
        ("refused", [open, read], vec![lost(), refused()]),
        ("refused, then lost", [open, read], vec![lost(), refused(), lost()]),
        ("lost, then lost", [open, read], vec![lost(), lost()]),
        ("lost, then refused twice", [open, read], vec![lost(), refused(), refused()]),
        ("a wider one refused, then lost", [read, open], vec![lost(), refused(), lost()]),
        ("a wider one lost, then lost", [read, open], vec![lost(), lost(), lost()]),
    ];
    let seen = ways.map(|(way, tiers, answers)| {
        let (mut sessions, ids, chat) = (SessionService::new(), SequentialIdMint::default(), key(1, Some("ses_1")));
        let presses = answers.len();
        let engine = ScriptedEngine::new(answers, ReconcileOutcome::StillUnknown);
        sessions.apply(Command::EditDraft { key: chat.clone(), text: String::from("reads and writes") }).unwrap();
        for press in 0..presses {
            choose(&mut sessions, &chat, tiers.get(press).copied().unwrap_or(read));
            sessions.submit_prompt(&chat, dir(), PromptOrigin::Composer, &engine, &ids).unwrap();
        }
        let may_be_in = sessions.snapshot().submitted_tier(&chat);
        engine.set_probe(ReconcileOutcome::Accepted);
        let id = engine.sent_ids().remove(0);
        assert_eq!(sessions.reconcile(&id, &engine).unwrap(), ReconcileOutcome::Accepted);
        let snapshot = sessions.snapshot();
        (way, may_be_in, snapshot.submitted_tier(&chat), snapshot.tier(&chat))
    });
    let expected = [
        ("refused", open),
        ("refused, then lost", open),
        ("lost, then lost", open),
        ("lost, then refused twice", open),
        ("a wider one refused, then lost", read),
        ("a wider one lost, then lost", open),
    ];
    assert_eq!(seen, expected.map(|(way, tier)| (way, Some(tier), Some(tier), Some(read))));
}
