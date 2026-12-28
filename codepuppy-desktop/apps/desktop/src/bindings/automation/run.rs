//! One run by itself, in the words of the released client (`automation-run-sheet.tsx`).

use codepuppy_automation::{RunRecord, RunStage};
use codepuppy_ui::ChoiceLabel;
use feature_automation::{RunLeft, RunSheetView};

use super::*;
use crate::application::automation::run_sheet::RunRead;

const fn stage_word(stage: RunStage) -> Message {
    match stage {
        RunStage::Prepares => Message::AutomationStagePrepares,
        RunStage::Submits => Message::AutomationStageSubmits,
        RunStage::Begins => Message::AutomationStageBegins,
        RunStage::Works => Message::AutomationStageWorks,
        RunStage::AwaitsCloud => Message::AutomationStageCloud,
        RunStage::Stops => Message::AutomationStageStops,
        RunStage::Over => Message::AutomationStageOver,
    }
}

/// `2026-12-28 09:00:05` on the clocks of `zone`.
fn to_the_second(at: UtcTimestamp, zone: &LocalZone) -> String {
    let LocalTime { year, month, day, hour, minute, .. } = zone.local(at);
    let second = at.epoch_millis().div_euclid(1000).rem_euclid(60);
    format!("{year}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02}")
}

impl Shown<'_> {
    /// The run the window looks at, while it is one of the automation `id` called `name`.
    pub(super) fn run_sheet(&self, id: &AutomationId, name: &str) -> Option<RunSheetView> {
        let sheet = self.part.sheet()?;
        let run = self.view.service()?.run(&sheet.run).filter(|run| run.automation == *id)?;
        let RunView { started, standing, time, result, is_running, .. } = self.run_view(Ran::Here(run), false);
        let is_stopping = is_running && (run.stop_wanted || self.is_being_stopped(&run.run_id));
        let is_looking = self.part.waits_for(&Press::Look(run.run_id.clone()));
        let has_chat = run.chat().is_some();
        let catalog = I18nCatalog::new(self.locale);
        let left = match &sheet.left {
            _ if run.left_in().is_none() => RunLeft::Nothing,
            RunRead::Unasked | RunRead::Reading => RunLeft::Reading,
            RunRead::Failed => {
                // What another run is remembered by may be the raw words of an error.
                let kept = run.summary.as_ref().filter(|_| matches!(run.phase, RunPhase::Succeeded { .. }));
                RunLeft::Unread(kept.map_or_else(
                    || Message::AutomationRunUnread.into(),
                    |kept| catalog.filled(Message::AutomationRunUnreadSummary, kept).into(),
                ))
            }
            RunRead::Gone => RunLeft::Gone,
            RunRead::Is { said, files, unread } => RunLeft::Is {
                said: said.clone(),
                files: files
                    .clone()
                    .map(|files| (catalog.filled(Message::AutomationRunFiles, &files.len().to_string()), files)),
                unread: (*unread > 0).then(|| catalog.filled(Message::AutomationRunHelpersUnread, &unread.to_string())),
            },
        };
        let word = catalog.text(standing.word);
        let outcome = match &run.phase {
            RunPhase::Failed { .. } => format!("{word}: {result}"),
            _ => word.to_owned(),
        };
        let mut notices = vec![self.run_notice(run, (is_stopping, is_looking, sheet.is_looked_at), result, &standing)];
        if run.phase == RunPhase::Cancelled {
            notices.push(Some((Tone::Neutral, Message::AutomationRunWasStopped.into())));
        }
        let newest = self.view.service()?.newest_run(id);
        if sheet.begun_after.is_some() && sheet.begun_after.as_ref() != newest {
            notices.push(Some((Tone::Info, Message::AutomationRunBegunAgain.into())));
        }
        let trace = if has_chat { Message::AutomationRunTraceChat } else { Message::AutomationRunTraceNone };
        let recorded = format!("{} UTC", to_the_second(run.started_at, &LocalZone::fixed(0)));
        Some(RunSheetView {
            run: run.run_id.clone(),
            title: format!("{name} · {started}"),
            at: self.view.zone().map(|zone| to_the_second(run.started_at, zone)).unwrap_or_default(),
            time: if time.is_empty() { String::from("—") } else { time },
            is_running,
            is_stopping,
            looks: run.is_unconfirmed().then_some(is_looking),
            has_chat,
            has_report: matches!(run.phase, RunPhase::Succeeded { .. }),
            notices: notices.into_iter().flatten().collect(),
            left,
            facts: vec![
                (Message::AutomationRunKind, Message::AutomationRunKindLocal.into()),
                (Message::AutomationRunStage, stage_word(run.stage()).into()),
                (Message::AutomationRunOutcome, outcome.into()),
                (Message::AutomationRunRecorded, recorded.into()),
                (Message::AutomationRunReference, run.run_id.as_str().to_owned().into()),
                (Message::AutomationRunTrace, trace.into()),
            ],
            is_copied: sheet.is_copied,
            started,
            standing,
        })
    }

    /// What is to be known first of `run`, which is in the table as `result` and `standing` say.
    fn run_notice(
        &self,
        run: &RunRecord,
        (is_stopping, is_looking, is_looked_at): (bool, bool, bool),
        result: String,
        standing: &Standing,
    ) -> Option<(Tone, ChoiceLabel)> {
        let catalog = I18nCatalog::new(self.locale);
        let filled = |message, with: Message| ChoiceLabel::Text(catalog.filled(message, catalog.text(with)));
        Some(match &run.phase {
            _ if is_stopping => (Tone::Info, Message::AutomationRunStops.into()),
            _ if is_looking => (Tone::Info, Message::AutomationRunLooking.into()),
            _ if run.is_unconfirmed() && is_looked_at => (Tone::Warning, Message::AutomationRunLookedInVain.into()),
            _ if run.is_unconfirmed() => (Tone::Warning, filled(Message::AutomationRunHalted, stage_word(run.stage()))),
            _ if is_looked_at => {
                let is_well = matches!(run.phase, RunPhase::Succeeded { .. });
                let tone = if is_well { Tone::Success } else { Tone::Warning };
                (tone, filled(Message::AutomationRunLooked, standing.word))
            }
            RunPhase::Failed { .. } => (Tone::Danger, result.into()),
            RunPhase::Queued | RunPhase::WaitsForEngine => (Tone::Info, result.into()),
            RunPhase::Succeeded { .. } | RunPhase::Cancelled => return None,
            _ => (Tone::Neutral, Message::AutomationRunGoesOn.into()),
        })
    }
}

/// What is copied of the run `run` of the automation `name`: a line for each fact.
pub fn copied(run: &RunSheetView, name: &str, locale: Locale) -> String {
    let catalog = I18nCatalog::new(locale);
    let line = |(label, value): &(Message, ChoiceLabel)| {
        let value = match value {
            ChoiceLabel::Message(key) => catalog.text_or_key(key),
            ChoiceLabel::Text(text) => text.as_str(),
        };
        format!("{}: {value}", catalog.text(*label))
    };
    std::iter::once(name.to_owned()).chain(run.facts.iter().map(line)).collect::<Vec<_>>().join("\n")
}
