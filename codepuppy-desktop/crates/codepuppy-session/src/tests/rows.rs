//! The rows of a timeline: what the index says of them is what walking the history says, whatever
//! happened to it, and only what a page asks for is looked at.

use codepuppy_contracts::entities::SessionId;

use super::session;
use super::timeline::{generation, live, mid, pid};
use crate::timeline::{
    CompactionSummaryPart, EventSeq, HistoryExecution, HistoryMessage, HistoryPart, HistorySnapshot, LiveOutcome,
    MessageFacts, MessageRole, PartContent, PartPayload, ReasoningPart, ScrollAnchor, SessionTimeline, TextPart,
    TimelineEvent,
};
use crate::tool_display::TrustedBindingSet;

fn id() -> SessionId {
    session("ses_1")
}

fn payload(is_reasoning: bool, text: &str) -> PartPayload {
    if is_reasoning {
        PartPayload::Reasoning(ReasoningPart { summary: text.to_owned(), ..ReasoningPart::default() })
    } else {
        PartPayload::Text(TextPart { text: text.to_owned() })
    }
}

fn history(seq: u64, messages: Vec<HistoryMessage>) -> HistorySnapshot {
    HistorySnapshot {
        generation: generation(1),
        seq: EventSeq::new(seq),
        messages,
        execution: HistoryExecution::Idle,
        inbox: Vec::new(),
        checkpoint: None,
        last_agent: None,
        last_model: None,
    }
}

/// The parts of the whole history that have a row, by walking it: message, part and the place of the part
/// in its message.
fn walked(timeline: &SessionTimeline, reasoning: bool) -> Vec<(String, String, usize)> {
    let mut rows = Vec::new();
    for message in timeline.messages() {
        for (place, part) in message.parts.iter().enumerate() {
            if reasoning || !matches!(part.content, PartContent::Reasoning(_)) {
                rows.push((message.id.as_str().to_owned(), part.id.as_str().to_owned(), place));
            }
        }
    }
    rows
}

/// Whatever is asked of the rows of `timeline`, the answer is that of a walk.
fn check(timeline: &SessionTimeline, after: &str) {
    for reasoning in [false, true] {
        let rows = walked(timeline, reasoning);
        assert_eq!(timeline.row_count(reasoning), rows.len(), "{after}");
        for start in 0..=rows.len() {
            let wanted = start..rows.len().min(start + 3);
            let read: Vec<_> = timeline.rows(wanted.clone(), reasoning);
            let read = read.iter().map(|row| (row.message.id.as_str(), row.part.id.as_str()));
            assert!(read.eq(rows[wanted].iter().map(|row| (row.0.as_str(), row.1.as_str()))), "{after}: {start}");
        }
        for (row, (message, _, place)) in rows.iter().enumerate() {
            let anchor = timeline.anchor_at(row, reasoning);
            let offset_px = -24 * i32::try_from(*place).unwrap();
            assert_eq!(anchor, ScrollAnchor::PinnedMessage { message_id: mid(message), offset_px }, "{after}");
            assert_eq!(timeline.first_row(&anchor, reasoning), Some(row), "{after}: back where it was");
        }
        assert_eq!(timeline.anchor_at(rows.len(), reasoning), ScrollAnchor::FollowTail);
        assert_eq!(timeline.first_row(&ScrollAnchor::FollowTail, reasoning), None);
    }
    let messages = timeline.messages();
    for (place, message) in messages.iter().enumerate() {
        assert_eq!(timeline.message(&message.id), Some(message), "{after}");
        let begins = messages[place + 1..].iter().position(|next| next.role == MessageRole::User);
        let end = begins.map_or(messages.len(), |begins| place + 1 + begins);
        assert!(timeline.turn_from(&message.id).eq(&messages[place..end]), "{after}: the turn of {}", message.id);
    }
    assert_eq!(timeline.turn_from(&mid("msg_none")).next(), None);
}

/// Events and histories in any order: messages come, go on, lose parts, turn into reasoning and leave, and a
/// history is put before, between and after them.
#[test]
fn the_index_says_what_a_walk_through_the_history_says_whatever_happened_to_it() {
    let trusted = TrustedBindingSet::default();
    let mut timeline = SessionTimeline::new(id());
    // The same numbers in every run.
    let mut state = 20_261_224_u64;
    let mut pick = |of: u64| {
        state = state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (state >> 33) % of
    };
    let mut seq = 0;
    for step in 0..900 {
        seq += 1;
        let (message, part) = (format!("msg_{:02}", pick(24)), format!("prt_{}", pick(5)));
        let (message_id, part_id) = (mid(&message), pid(&part));
        let what = pick(20);
        if what == 0 {
            // Every other message of the ones there may be, with those before the first that is known.
            let first = pick(2);
            let messages = (first..24).step_by(2).map(|number| HistoryMessage {
                id: mid(&format!("msg_{number:02}")),
                role: MessageRole::Assistant,
                turn_id: None,
                facts: MessageFacts::default(),
                parts: (0..pick(4))
                    .map(|part| HistoryPart { id: pid(&format!("prt_{part}")), payload: payload(part == 1, "read") })
                    .collect(),
            });
            let messages = messages.collect();
            // Some of what is known is newer than it.
            let as_of = seq - pick(seq.min(12));
            timeline.apply_history(history(as_of, messages), &trusted).unwrap();
        } else {
            let event = match what {
                1..=4 => TimelineEvent::MessageStarted { message_id, role: MessageRole::User, turn_id: None },
                5..=9 => TimelineEvent::PartUpserted { message_id, part_id, part: payload(pick(3) == 0, "said") },
                10..=15 => TimelineEvent::TextDelta { message_id, part_id, delta: String::from("more") },
                16..=18 => TimelineEvent::PartRemoved { message_id, part_id },
                _ => TimelineEvent::MessageRemoved { message_id },
            };
            timeline.apply_live(live(1, seq, event), &trusted);
        }
        check(&timeline, &format!("step {step}: {what} on {message}/{part}"));
    }
    assert!(timeline.messages().len() > 12, "there was something to look for");
}

/// A shortened history is a turn of its own, and no more of a chat is looked at than the turn is long.
#[test]
fn a_turn_ends_where_the_next_one_begins() {
    let trusted = TrustedBindingSet::default();
    let said = |number: usize| {
        let (role, part) = match number % 50 {
            0 => (MessageRole::User, payload(false, "asked")),
            40 => {
                let summary = CompactionSummaryPart { summary: String::from("kept") };
                (MessageRole::Assistant, PartPayload::CompactionSummary(summary))
            }
            _ => (MessageRole::Assistant, payload(false, "said")),
        };
        HistoryMessage {
            id: mid(&format!("msg_{number:06}")),
            role,
            turn_id: None,
            facts: MessageFacts::default(),
            parts: vec![HistoryPart { id: pid("prt_0"), payload: part }],
        }
    };
    let mut timeline = SessionTimeline::new(id());
    timeline.apply_history(history(1, (0..1_000).map(said).collect()), &trusted).unwrap();
    for (first, count) in [(0, 40), (40, 10), (950, 40), (990, 10), (7, 33)] {
        let before = timeline.visits();
        assert_eq!(timeline.turn_from(&mid(&format!("msg_{first:06}"))).count(), count);
        assert!(timeline.visits() - before <= count as u64 + 2);
    }
}

/// How many parts, messages and sums are looked at does not grow with the history, wherever the row is; a
/// message that gets one more row moves all the rows after it without a look at them.
#[test]
fn a_row_is_read_and_changed_without_a_walk_through_the_history() {
    let trusted = TrustedBindingSet::default();
    let costs = [160, 1_600, 16_000].map(|count: usize| {
        let mut timeline = SessionTimeline::new(id());
        let messages = (0..count).map(|number| HistoryMessage {
            id: mid(&format!("msg_{number:06}")),
            role: MessageRole::Assistant,
            turn_id: None,
            facts: MessageFacts::default(),
            parts: vec![HistoryPart { id: pid("prt_0"), payload: payload(false, "text") }],
        });
        timeline.apply_history(history(1, messages.collect()), &trusted).unwrap();
        let mut seq = 1;
        [0, count / 2, count - 1].map(|number| {
            let before = timeline.visits();
            for part in ["prt_0", "prt_1"] {
                seq += 1;
                let (message_id, part_id) = (mid(&format!("msg_{number:06}")), pid(part));
                let event = TimelineEvent::TextDelta { message_id, part_id, delta: String::from("more") };
                assert_eq!(timeline.apply_live(live(1, seq, event), &trusted), LiveOutcome::Applied);
            }
            let last = timeline.row_count(false) - 1;
            assert_eq!(timeline.rows(last..last + 1, false)[0].message.id, mid(&format!("msg_{:06}", count - 1)));
            timeline.visits() - before
        })
    });
    for (count, costs) in [160_usize, 1_600, 16_000].into_iter().zip(costs) {
        let depth = u64::from(count.ilog2()) + 1;
        assert!(costs.iter().all(|cost| *cost <= 4 * depth + 16), "{count} messages: {costs:?}");
    }
}
