//! What was made in an open folder, as its page in the rail has it.

use codepuppy_cloud::Trouble;
use codepuppy_contracts::primitives::UtcTimestamp;
use codepuppy_session::tool_display::sanitize;
use codepuppy_ui::{I18nCatalog, Locale, Message};
use codepuppy_workspace::{ChatFound, FileState, FinishedFile, Made, ProjectFound, SavedFile, SavedRun};
use feature_workspace::{
    ProducedFileView, ProducedScope, ProducedState, RunFileState, RunFileView, RunView, RunsState, TasksView,
};

use super::cloud_task::disk_words;
use super::wall_time::WallTime;

/// How much of the name of a file is said.
const MAX_NAME: usize = 200;

/// What is known of what was made.
pub(crate) struct Produced<'a> {
    pub made: Made,
    pub project: &'a ProjectFound,
    /// Why the files of a task are not all here, though it is over.
    pub trouble: &'a dyn Fn(&str) -> Option<Trouble>,
}

/// The clock on the wall, now and at any time.
pub(crate) struct Clock<'a> {
    pub now: UtcTimestamp,
    pub offset: &'a dyn Fn(UtcTimestamp) -> i16,
}

const fn in_the_way(trouble: Trouble) -> Message {
    match trouble {
        Trouble::Disk(failure) => disk_words(failure),
        _ => Message::WorkspaceRunOwed,
    }
}

/// The documents and the tasks a page about `scope` lists.
pub(crate) fn produced(
    scope: ProducedScope,
    Produced { made, project, trouble }: Produced<'_>,
    clock: &Clock<'_>,
    catalog: &I18nCatalog,
) -> (ProducedState, TasksView) {
    let view = |FinishedFile { path, is_checked }| ProducedFileView { path, is_checked };
    let documents = match made.documents {
        ChatFound::Is(files) => ProducedState::Files(files.into_iter().map(view).collect()),
        ChatFound::Failed => ProducedState::Failed,
        ChatFound::Reading => ProducedState::Reading,
    };
    let task = |run: SavedRun| RunView {
        title: title_of(run.updated_at, clock, catalog.locale()),
        files: run.files.into_iter().map(file).collect(),
        is_readable: run.is_readable,
        trouble: trouble(&run.run).map(in_the_way),
        run: run.run,
    };
    let runs = match project {
        ProjectFound::Reading => RunsState::Reading,
        ProjectFound::Failed => RunsState::Failed,
        ProjectFound::Is(project) => {
            let usage = project.usage();
            let count = catalog.text(Message::WorkspaceTurnFiles).replace("{count}", &usage.files.to_string());
            let usage = format!("{} · {count}", size_of(usage.bytes));
            RunsState::Read { usage, runs: made.runs.into_iter().map(task).collect() }
        }
    };
    (documents, TasksView { scope, runs })
}

fn file(file: SavedFile) -> RunFileView {
    RunFileView {
        name: sanitize(&file.name, MAX_NAME),
        path: file.path,
        size: file.bytes.map(size_of),
        state: match file.state {
            Some(FileState::Verified) => RunFileState::Verified,
            Some(FileState::Unverified) => RunFileState::Unverified,
            Some(FileState::Mismatch) => RunFileState::Mismatch,
            Some(FileState::Missing) => RunFileState::Missing,
            None => RunFileState::Unlisted,
        },
    }
}

/// A size as the released client says it of the files of tasks.
#[allow(clippy::cast_precision_loss, reason = "it is rounded to a few digits")]
fn size_of(bytes: u64) -> String {
    let mut size = bytes as f64;
    let mut unit = "B";
    for larger in ["KiB", "MiB", "GiB"] {
        if size < 1024.0 {
            break;
        }
        (size, unit) = (size / 1024.0, larger);
    }
    if unit == "B" || size >= 100.0 { format!("{size:.0} {unit}") } else { format!("{size:.1} {unit}") }
}

/// A task by when it saved its files last; nobody knows the task by its number.
fn title_of(at: Option<UtcTimestamp>, clock: &Clock<'_>, locale: Locale) -> String {
    const DAY_MS: i64 = 86_400_000;
    let Some(at) = at else {
        return String::from(match locale {
            Locale::ZhCn => "一次任务",
            Locale::EnUs => "A task",
        });
    };
    let day_of = |at: UtcTimestamp| {
        let offset = i64::from((clock.offset)(at)) * 60_000;
        at.epoch_millis().saturating_add(offset).div_euclid(DAY_MS)
    };
    let WallTime { year, month, day, hour, minute, .. } = WallTime::at(at, (clock.offset)(at));
    let this_year = WallTime::at(clock.now, (clock.offset)(clock.now)).year;
    let day = match (day_of(clock.now) - day_of(at), locale) {
        (0, Locale::ZhCn) => String::from("今天"),
        (0, Locale::EnUs) => String::from("today"),
        (1, Locale::ZhCn) => String::from("昨天"),
        (1, Locale::EnUs) => String::from("yesterday"),
        (_, Locale::ZhCn) if year == this_year => format!("{month} 月 {day} 日"),
        (_, Locale::EnUs) if year == this_year => format!("{month}/{day}"),
        (_, Locale::ZhCn) => format!("{year} 年 {month} 月 {day} 日"),
        (_, Locale::EnUs) => format!("{year}/{month}/{day}"),
    };
    match locale {
        Locale::ZhCn => format!("{day} {hour:02}:{minute:02} 的任务"),
        Locale::EnUs => format!("Task from {day}, {hour:02}:{minute:02}"),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn a_task_is_called_by_the_day_it_ended_and_a_size_is_said_as_in_the_released_client() {
        let at = |words: &str| codepuppy_platform::release_manifest::parse_rfc3339(words).unwrap();
        // Eight hours ahead of UTC: a day begins at four in the afternoon there.
        let clock = Clock { now: at("2026-12-28T02:00:00.000Z"), offset: &|_| 480 };
        let title = |words: &str| title_of(Some(at(words)), &clock, Locale::ZhCn);
        assert_eq!(title("2026-12-27T16:05:00.000Z"), "今天 00:05 的任务");
        assert_eq!(title("2026-12-27T15:59:00.000Z"), "昨天 23:59 的任务");
        assert_eq!(title("2026-12-20T01:02:00.000Z"), "12 月 20 日 09:02 的任务");
        assert_eq!(title("2025-12-31T15:00:00.000Z"), "2025 年 12 月 31 日 23:00 的任务");
        assert_eq!(title_of(None, &clock, Locale::ZhCn), "一次任务");
        assert_eq!(title_of(Some(clock.now), &clock, Locale::EnUs), "Task from today, 10:00");
        let sizes = [0, 1023, 1024, 150 * 1024, 3 << 20, 5 << 30].map(size_of);
        assert_eq!(sizes, ["0 B", "1023 B", "1.0 KiB", "150 KiB", "3.0 MiB", "5.0 GiB"]);
    }
}
