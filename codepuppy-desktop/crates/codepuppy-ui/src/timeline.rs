//! Startup timeline (E3): records the six milestones compared between the old and native
//! desktops as contract [`StartupTimelineRecord`]s. Times come from the injected monotonic
//! clock, never the ambient one. Offsets never go backwards: a mark taken with an instant older
//! than the last one is pinned to the last offset, as the old desktop does. The only free text
//! is an optional outcome label, reduced to a short identifier with secret-like words removed.

use codepuppy_contracts::ports::MonotonicInstant;
use codepuppy_contracts::telemetry::{StartupMilestone, StartupTimelineRecord};

/// Longest diagnostic label kept, in bytes.
pub const MAX_LABEL_BYTES: usize = 64;

/// Words that never appear in a label, matched against its lowercase form.
const DENIED_LABEL_PARTS: [&str; 11] = [
    "apikey",
    "api-key",
    "authorization",
    "bearer",
    "cookie",
    "credential",
    "env",
    "header",
    "password",
    "secret",
    "token",
];

/// Stable kebab-case name of a milestone, the same text as its wire form.
pub const fn milestone_name(milestone: StartupMilestone) -> &'static str {
    match milestone {
        StartupMilestone::ProcessEntry => "process-entry",
        StartupMilestone::FirstFrame => "first-frame",
        StartupMilestone::InputReady => "input-ready",
        StartupMilestone::EngineHttpReady => "engine-http-ready",
        StartupMilestone::ExtensionActivated => "extension-activated",
        StartupMilestone::FirstMessageAdmitted => "first-message-admitted",
    }
}

/// A short outcome identifier attached to a milestone (`ok`, `error:econnrefused`, …).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct DiagnosticLabel(String);

impl DiagnosticLabel {
    /// Reduces `raw` to lowercase ASCII `[a-z0-9._:-]`, other characters becoming `-`, at most
    /// [`MAX_LABEL_BYTES`]. A label naming a secret-like word becomes `redacted`; an empty one
    /// becomes `unknown`.
    pub fn sanitize(raw: &str) -> DiagnosticLabel {
        let mut out = String::with_capacity(raw.len().min(MAX_LABEL_BYTES));
        for c in raw.trim().chars() {
            let c = c.to_ascii_lowercase();
            let keep = c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '_' | ':' | '-');
            let next = if keep { c } else { '-' };
            if next == '-' && out.ends_with('-') {
                continue;
            }
            if out.len() >= MAX_LABEL_BYTES {
                break;
            }
            out.push(next);
        }
        let trimmed = out.trim_matches('-');
        if trimmed.is_empty() {
            return DiagnosticLabel(String::from("unknown"));
        }
        let words = trimmed.split(['.', '_', ':', '-']);
        let compact: String = trimmed.chars().filter(char::is_ascii_alphanumeric).collect();
        let denied = DENIED_LABEL_PARTS.iter().any(|part| {
            let bare: String = part.chars().filter(char::is_ascii_alphanumeric).collect();
            // Short parts must be whole words (`env` is not `environment-ready`); long ones
            // are matched anywhere, also across separators (`api-key`, `api_key`, `apikey`).
            if bare.len() <= 3 { words.clone().any(|word| word == bare) } else { compact.contains(&bare) }
        });
        if denied { DiagnosticLabel(String::from("redacted")) } else { DiagnosticLabel(trimmed.to_owned()) }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// One recorded milestone with its optional outcome.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TimelineEntry {
    pub record: StartupTimelineRecord,
    pub outcome: Option<DiagnosticLabel>,
}

/// Why a mark or a recorded timeline was rejected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TimelineError {
    /// The milestone is already recorded; each one is recorded once.
    Duplicate(StartupMilestone),
    /// A recorded timeline does not start with process entry at offset zero.
    MissingProcessEntry,
    /// Sequence numbers must run 1, 2, 3, … without gaps.
    SequenceGap { expected: u32, found: u32 },
    /// A record's offset is earlier than the record before it.
    TimeRegressed(StartupMilestone),
}

impl core::fmt::Display for TimelineError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Duplicate(milestone) => write!(f, "{} is already recorded", milestone_name(*milestone)),
            Self::MissingProcessEntry => f.write_str("the timeline does not start with process entry at zero"),
            Self::SequenceGap { expected, found } => write!(f, "expected sequence {expected}, found {found}"),
            Self::TimeRegressed(milestone) => {
                write!(f, "{} is earlier than the record before it", milestone_name(*milestone))
            }
        }
    }
}

impl std::error::Error for TimelineError {}

/// Deterministic tracker of one process's startup.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StartupTimeline {
    entry: MonotonicInstant,
    entries: Vec<TimelineEntry>,
}

impl StartupTimeline {
    /// Starts a timeline at process entry, recorded as sequence 1 at offset zero.
    pub fn start(entry: MonotonicInstant) -> StartupTimeline {
        let record = StartupTimelineRecord::at(1, StartupMilestone::ProcessEntry, entry, entry);
        StartupTimeline { entry, entries: vec![TimelineEntry { record, outcome: None }] }
    }

    /// Records `milestone` at `now` with an optional outcome. An instant older than the last
    /// record is pinned to the last offset so the offsets never decrease.
    pub fn mark(
        &mut self,
        milestone: StartupMilestone,
        now: MonotonicInstant,
        outcome: Option<&str>,
    ) -> Result<StartupTimelineRecord, TimelineError> {
        if self.entries.iter().any(|entry| entry.record.milestone == milestone) {
            return Err(TimelineError::Duplicate(milestone));
        }
        let last = self.entries.last().map_or(0, |entry| entry.record.elapsed_nanos);
        let seq = u32::try_from(self.entries.len()).unwrap_or(u32::MAX).saturating_add(1);
        let mut record = StartupTimelineRecord::at(seq, milestone, self.entry, now);
        record.elapsed_nanos = record.elapsed_nanos.max(last);
        self.entries.push(TimelineEntry { record, outcome: outcome.map(DiagnosticLabel::sanitize) });
        Ok(record)
    }

    pub fn entries(&self) -> &[TimelineEntry] {
        &self.entries
    }

    /// The contract records, in sequence order.
    pub fn records(&self) -> Vec<StartupTimelineRecord> {
        self.entries.iter().map(|entry| entry.record).collect()
    }

    /// Offset of `milestone` from process entry, in nanoseconds.
    pub fn elapsed_nanos(&self, milestone: StartupMilestone) -> Option<u64> {
        self.entries.iter().find(|entry| entry.record.milestone == milestone).map(|entry| entry.record.elapsed_nanos)
    }

    /// Milestones not yet recorded, in canonical order.
    pub fn missing(&self) -> Vec<StartupMilestone> {
        StartupMilestone::ALL.into_iter().filter(|milestone| self.elapsed_nanos(*milestone).is_none()).collect()
    }

    pub fn is_complete(&self) -> bool {
        self.missing().is_empty()
    }

    /// One line per record: `seq milestone elapsed-ms [outcome]`, for diagnostics exports.
    pub fn summary_lines(&self) -> Vec<String> {
        self.entries
            .iter()
            .map(|entry| {
                let record = entry.record;
                let millis = record.elapsed_nanos / 1_000_000;
                let micros = (record.elapsed_nanos / 1_000) % 1_000;
                let base = format!("{} {} {millis}.{micros:03}ms", record.seq, milestone_name(record.milestone));
                match &entry.outcome {
                    Some(outcome) => format!("{base} {}", outcome.as_str()),
                    None => base,
                }
            })
            .collect()
    }
}

/// Checks a recorded timeline: process entry first at offset zero, sequence numbers without
/// gaps, each milestone once, offsets never decreasing.
pub fn validate_records(records: &[StartupTimelineRecord]) -> Result<(), TimelineError> {
    match records.first() {
        Some(first) if first.milestone == StartupMilestone::ProcessEntry && first.elapsed_nanos == 0 => {}
        _ => return Err(TimelineError::MissingProcessEntry),
    }
    let mut last = 0;
    for (index, record) in records.iter().enumerate() {
        let expected = u32::try_from(index).unwrap_or(u32::MAX).saturating_add(1);
        if record.seq != expected {
            return Err(TimelineError::SequenceGap { expected, found: record.seq });
        }
        if records.iter().take(index).any(|earlier| earlier.milestone == record.milestone) {
            return Err(TimelineError::Duplicate(record.milestone));
        }
        if record.elapsed_nanos < last {
            return Err(TimelineError::TimeRegressed(record.milestone));
        }
        last = record.elapsed_nanos;
    }
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use codepuppy_contracts::ports::{ClockPort, ManualClock};
    use codepuppy_contracts::primitives::UtcTimestamp;

    use super::*;

    #[test]
    fn six_milestones_are_recorded_in_order_from_the_injected_clock() {
        let clock = ManualClock::starting_at(UtcTimestamp::from_epoch_millis(0));
        let mut timeline = StartupTimeline::start(clock.monotonic());
        assert_eq!(timeline.missing().len(), 5);
        for (step, milestone) in StartupMilestone::ALL.into_iter().skip(1).enumerate() {
            clock.advance_millis(10);
            let outcome = (milestone == StartupMilestone::EngineHttpReady).then_some("ok");
            let record = timeline.mark(milestone, clock.monotonic(), outcome).unwrap();
            assert_eq!(record.seq, u32::try_from(step).unwrap() + 2);
            assert_eq!(record.elapsed_nanos, (u64::try_from(step).unwrap() + 1) * 10_000_000);
        }
        assert!(timeline.is_complete());
        assert_eq!(validate_records(&timeline.records()), Ok(()));
        assert_eq!(timeline.elapsed_nanos(StartupMilestone::FirstMessageAdmitted), Some(50_000_000));
        let lines = timeline.summary_lines();
        assert_eq!(lines.first().unwrap(), "1 process-entry 0.000ms");
        assert_eq!(lines.get(3).unwrap(), "4 engine-http-ready 30.000ms ok");
        let wire = codepuppy_contracts::telemetry::StartupMilestone::ALL.map(milestone_name);
        assert_eq!(wire.last(), Some(&"first-message-admitted"));
    }

    #[test]
    fn duplicates_are_refused_and_offsets_never_decrease() {
        let mut timeline = StartupTimeline::start(MonotonicInstant::from_nanos(1_000));
        timeline.mark(StartupMilestone::FirstFrame, MonotonicInstant::from_nanos(5_000), None).unwrap();
        assert_eq!(
            timeline.mark(StartupMilestone::FirstFrame, MonotonicInstant::from_nanos(9_000), None),
            Err(TimelineError::Duplicate(StartupMilestone::FirstFrame))
        );
        assert_eq!(
            timeline.mark(StartupMilestone::ProcessEntry, MonotonicInstant::from_nanos(9_000), None),
            Err(TimelineError::Duplicate(StartupMilestone::ProcessEntry))
        );
        // An instant taken before the last mark is pinned, never recorded as going backwards.
        let pinned = timeline.mark(StartupMilestone::InputReady, MonotonicInstant::from_nanos(2_000), None).unwrap();
        assert_eq!(pinned.elapsed_nanos, 4_000);
        assert_eq!(validate_records(&timeline.records()), Ok(()));
    }

    #[test]
    fn recorded_timelines_are_validated() {
        let entry = MonotonicInstant::from_nanos(0);
        let at = |seq, milestone, nanos| {
            StartupTimelineRecord::at(seq, milestone, entry, MonotonicInstant::from_nanos(nanos))
        };
        assert_eq!(validate_records(&[]), Err(TimelineError::MissingProcessEntry));
        assert_eq!(
            validate_records(&[at(1, StartupMilestone::FirstFrame, 0)]),
            Err(TimelineError::MissingProcessEntry)
        );
        let gap = [at(1, StartupMilestone::ProcessEntry, 0), at(3, StartupMilestone::FirstFrame, 5)];
        assert_eq!(validate_records(&gap), Err(TimelineError::SequenceGap { expected: 2, found: 3 }));
        let back = [
            at(1, StartupMilestone::ProcessEntry, 0),
            at(2, StartupMilestone::FirstFrame, 9),
            at(3, StartupMilestone::InputReady, 4),
        ];
        assert_eq!(validate_records(&back), Err(TimelineError::TimeRegressed(StartupMilestone::InputReady)));
        let twice = [at(1, StartupMilestone::ProcessEntry, 0), at(2, StartupMilestone::ProcessEntry, 3)];
        assert_eq!(validate_records(&twice), Err(TimelineError::Duplicate(StartupMilestone::ProcessEntry)));
        assert!(TimelineError::TimeRegressed(StartupMilestone::InputReady).to_string().contains("input-ready"));
    }

    #[test]
    fn diagnostic_labels_are_short_identifiers_without_secrets() {
        assert_eq!(DiagnosticLabel::sanitize("error:ECONNREFUSED").as_str(), "error:econnrefused");
        assert_eq!(DiagnosticLabel::sanitize("  spawn failed (exit 3)\n").as_str(), "spawn-failed-exit-3");
        assert_eq!(DiagnosticLabel::sanitize("Bearer abc123").as_str(), "redacted");
        assert_eq!(DiagnosticLabel::sanitize("api_key=sk-1").as_str(), "redacted");
        assert_eq!(DiagnosticLabel::sanitize("OPENAI_API_KEY missing").as_str(), "redacted");
        assert_eq!(DiagnosticLabel::sanitize("env missing").as_str(), "redacted");
        assert_eq!(DiagnosticLabel::sanitize("environment-ready").as_str(), "environment-ready");
        assert_eq!(DiagnosticLabel::sanitize("模型 ready").as_str(), "ready");
        assert_eq!(DiagnosticLabel::sanitize("\t\n").as_str(), "unknown");
        assert_eq!(DiagnosticLabel::sanitize(&"x".repeat(200)).as_str().len(), MAX_LABEL_BYTES);
        let mut timeline = StartupTimeline::start(MonotonicInstant::from_nanos(0));
        timeline.mark(StartupMilestone::EngineHttpReady, MonotonicInstant::from_nanos(1), Some("token=abc")).unwrap();
        assert_eq!(timeline.entries().last().unwrap().outcome.as_ref().map(DiagnosticLabel::as_str), Some("redacted"));
    }
}
