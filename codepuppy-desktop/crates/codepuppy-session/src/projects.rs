//! The projects the user works in with their chats, as a sidebar shows them: the rules of the released client
//! (`sidebar/use-projects.ts`, `sidebar/project-display.ts`, `shell/chat-sidebar.tsx`).
//!
//! The engine has one project for every repository, and one for everything that is in none: the chats of that
//! one stand under the folder each is in. Which chat stands where changes only with what the engine lists and
//! with what is used here, so it is arranged then and not for every frame.

use std::collections::BTreeMap;

use codepuppy_contracts::entities::{CanonicalDirectory, SessionId};
use codepuppy_contracts::primitives::UtcTimestamp;

use crate::Snapshot;
use crate::chats::{ChatEntry, KnownChat, ListedChat};
use crate::timeline::ExecutionStatus;

/// What the default folder is called, whatever its name on the disk is.
const DEFAULT_FOLDER_NAME: &str = "Code Puppy";

/// A project as the engine keeps it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListedProject {
    pub id: String,
    /// `None` for the one of everything that is in no repository.
    pub folder: Option<CanonicalDirectory>,
    /// The name the user gave it.
    pub name: Option<String>,
}

/// Everything the engine keeps of the conversations of the user.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ChatListing {
    /// In the order of the engine.
    pub projects: Vec<ListedProject>,
    pub chats: Vec<ListedChat>,
    /// The folder a chat is in for which none was chosen.
    pub default_folder: Option<CanonicalDirectory>,
}

/// A folder with its chats, the one that went on last first.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Arranged {
    folder: Option<CanonicalDirectory>,
    name: Option<String>,
    chats: Vec<SessionId>,
}

/// The projects of the user.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Projects {
    /// Those the engine listed; `None` until it did.
    listed: Option<Vec<ListedProject>>,
    default_folder: Option<CanonicalDirectory>,
    arranged: Vec<Arranged>,
}

/// A project as a sidebar shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectEntry {
    pub folder: CanonicalDirectory,
    /// No two projects are called the same.
    pub name: String,
    /// How many chats it has, and the first of them.
    pub total: usize,
    pub chats: Vec<ProjectChat>,
}

/// A chat below its project.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectChat {
    pub chat: ChatEntry,
    /// When something last happened there; `None` for one of just now that the engine has not listed yet.
    pub updated: Option<UtcTimestamp>,
    pub is_running: bool,
}

/// `/Users/<name>`: everything the user has, and never meant as a project.
fn is_home(folder: &CanonicalDirectory) -> bool {
    folder.as_str().strip_prefix("/Users/").is_some_and(|name| !name.is_empty() && !name.contains('/'))
}

impl Projects {
    /// Whether the engine said which there are.
    pub const fn is_known(&self) -> bool {
        self.listed.is_some()
    }

    /// The folder a chat is in for which none was chosen.
    pub const fn default_folder(&self) -> Option<&CanonicalDirectory> {
        self.default_folder.as_ref()
    }

    pub(crate) fn listed(&mut self, projects: Vec<ListedProject>, default_folder: Option<CanonicalDirectory>) {
        self.listed = Some(projects);
        self.default_folder = default_folder;
    }

    /// Puts every chat of `chats` where it stands from now on.
    pub(crate) fn arrange(&mut self, chats: &BTreeMap<SessionId, KnownChat>) {
        let listed = self.listed.as_deref().unwrap_or_default();
        let of_id: BTreeMap<&str, usize> =
            listed.iter().enumerate().map(|(at, project)| (project.id.as_str(), at)).collect();
        let of_folder: BTreeMap<&CanonicalDirectory, usize> =
            listed.iter().enumerate().filter_map(|(at, project)| Some((project.folder.as_ref()?, at))).collect();
        let loose = listed.iter().position(|project| project.folder.is_none());

        let mut within: Vec<Vec<&SessionId>> = vec![Vec::new(); listed.len()];
        let mut alone: BTreeMap<&CanonicalDirectory, Vec<&SessionId>> = BTreeMap::new();
        for (session, chat) in chats.iter().filter(|(_, chat)| chat.is_shown()) {
            let project = chat.project().map_or_else(
                || of_folder.get(&chat.directory).copied(),
                |id| of_id.get(id).copied().filter(|at| Some(*at) != loose),
            );
            match project {
                Some(at) => within[at].push(session),
                None => alone.entry(&chat.directory).or_default().push(session),
            }
        }
        let latest_first = |mut sessions: Vec<&SessionId>| -> Vec<SessionId> {
            sessions.sort_by_key(|session| std::cmp::Reverse(chats.get(*session).map(KnownChat::last)));
            sessions.into_iter().cloned().collect()
        };
        let mut alone: Vec<Arranged> = alone
            .into_iter()
            .map(|(folder, sessions)| Arranged {
                folder: Some(folder.clone()),
                name: None,
                chats: latest_first(sessions),
            })
            .collect();
        let last = |group: &Arranged| group.chats.first().and_then(|session| chats.get(session)).map(KnownChat::last);
        alone.sort_by_key(|group| std::cmp::Reverse(last(group)));

        let mut arranged = Vec::with_capacity(listed.len() + alone.len());
        for (project, sessions) in listed.iter().zip(within) {
            match &project.folder {
                Some(folder) => arranged.push(Arranged {
                    folder: Some(folder.clone()),
                    name: project.name.clone(),
                    chats: latest_first(sessions),
                }),
                None => arranged.append(&mut alone),
            }
        }
        // Without that project of the engine they stand behind the others.
        arranged.append(&mut alone);
        arranged.retain(|group| {
            group.folder.as_ref().is_some_and(|folder| {
                let is_unused_default = group.chats.is_empty() && self.default_folder.as_ref() == Some(folder);
                folder.as_str() != "/" && !is_home(folder) && !is_unused_default
            })
        });
        self.arranged = arranged;
    }

    fn name_of(&self, group: &Arranged) -> Option<(CanonicalDirectory, String)> {
        let folder = group.folder.clone()?;
        let name = if self.default_folder.as_ref() == Some(&folder) {
            DEFAULT_FOLDER_NAME.to_owned()
        } else {
            group.name.clone().unwrap_or_else(|| folder_name(&folder).to_owned())
        };
        Some((folder, name))
    }
}

impl Snapshot {
    /// The projects that are not in `archived`, each with as many of its chats as `shown` says.
    pub fn projects(
        &self,
        archived: &[CanonicalDirectory],
        shown: impl Fn(&CanonicalDirectory) -> usize,
    ) -> Vec<ProjectEntry> {
        let groups: Vec<_> = self
            .projects
            .arranged
            .iter()
            .filter(|group| group.folder.as_ref().is_some_and(|folder| !archived.contains(folder)))
            .filter_map(|group| Some((group, self.projects.name_of(group)?)))
            .collect();
        let named: Vec<_> = groups.iter().map(|(_, (folder, name))| (folder, name.clone())).collect();
        let names = distinct_names(&named);
        groups
            .iter()
            .zip(names)
            .map(|((group, (folder, _)), name)| ProjectEntry {
                folder: folder.clone(),
                name,
                total: group.chats.len(),
                chats: group.chats.iter().take(shown(folder)).filter_map(|chat| self.project_chat(chat)).collect(),
            })
            .collect()
    }

    /// The project the chat `session` stands in, and its place there.
    pub fn place_of_chat(&self, session: &SessionId) -> Option<(&CanonicalDirectory, usize)> {
        self.projects.arranged.iter().find_map(|group| {
            let place = group.chats.iter().position(|chat| chat == session)?;
            Some((group.folder.as_ref()?, place))
        })
    }

    /// The folder the chat `session` is in, which is not always the one of its project.
    pub fn chat_folder(&self, session: &SessionId) -> Option<&CanonicalDirectory> {
        self.chats.get(session).map(|chat| &chat.directory)
    }

    /// The same of a chat of the user's own. One that works for another chat or for an automation is none, also
    /// once they looked into it, until they write there themselves.
    pub fn own_chat_folder(&self, session: &SessionId) -> Option<&CanonicalDirectory> {
        self.chats.get(session).filter(|chat| chat.is_shown()).map(|chat| &chat.directory)
    }

    /// What the projects in `folders` are called, whether or not the engine still lists them.
    pub fn folder_names(&self, folders: &[CanonicalDirectory]) -> Vec<String> {
        let called = |folder: &CanonicalDirectory| {
            let is_default = self.projects.default_folder.as_ref() == Some(folder);
            if is_default { DEFAULT_FOLDER_NAME } else { folder_name(folder) }.to_owned()
        };
        distinct_names(&folders.iter().map(|folder| (folder, called(folder))).collect::<Vec<_>>())
    }

    fn project_chat(&self, session: &SessionId) -> Option<ProjectChat> {
        let chat = self.chats.get(session)?;
        let status = self.timeline(session).map(|timeline| timeline.status());
        let is_in_turn = matches!(status, Some(ExecutionStatus::Running { .. } | ExecutionStatus::Stopping));
        Some(ProjectChat {
            chat: ChatEntry { session: session.clone(), title: self.chat_name(session) },
            updated: chat.updated(),
            is_running: is_in_turn || self.call_in(session).is_some(),
        })
    }
}

const MINUTE_MS: i64 = 60_000;
const HOUR_MS: i64 = 60 * MINUTE_MS;
const DAY_MS: i64 = 24 * HOUR_MS;

/// How long ago a chat went on, on the calendar of the user.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChatAge {
    JustNow,
    Minutes(i64),
    /// Today, that many hours ago.
    Hours(i64),
    Yesterday,
    /// Two or three days ago.
    Days(i64),
    /// Earlier this year.
    Date {
        month: u8,
        day: u8,
    },
    /// In an earlier year.
    DateOfYear {
        year: i32,
        month: u8,
        day: u8,
    },
}

impl ChatAge {
    /// The age at `now` of what happened at `updated`; `offset_minutes` is how far the clock on the wall is
    /// ahead of UTC.
    pub fn of(updated: UtcTimestamp, now: UtcTimestamp, offset_minutes: i16) -> ChatAge {
        let local = |at: UtcTimestamp| at.epoch_millis() + i64::from(offset_minutes) * MINUTE_MS;
        let (then, now) = (local(updated), local(now));
        let since = now - then;
        if since < MINUTE_MS {
            return Self::JustNow;
        }
        if since < HOUR_MS {
            return Self::Minutes(since / MINUTE_MS);
        }
        let (that_day, today) = (then.div_euclid(DAY_MS), now.div_euclid(DAY_MS));
        match today - that_day {
            0 => Self::Hours(since / HOUR_MS),
            1 => Self::Yesterday,
            days @ 2..=3 => Self::Days(days),
            _ => {
                let (year, month, day) = date(that_day);
                if year == date(today).0 { Self::Date { month, day } } else { Self::DateOfYear { year, month, day } }
            }
        }
    }
}

/// When a chat went on, in as few letters as a list of all of them has room for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChatDay {
    Today { hour: u8, minute: u8 },
    Yesterday,
    Date { month: u8, day: u8 },
}

impl ChatDay {
    /// The day of what happened at `updated`, on the calendar [`ChatAge::of`] goes by.
    pub fn of(updated: UtcTimestamp, now: UtcTimestamp, offset_minutes: i16) -> ChatDay {
        let local = |at: UtcTimestamp| at.epoch_millis() + i64::from(offset_minutes) * MINUTE_MS;
        let (that_day, today) = (local(updated).div_euclid(DAY_MS), local(now).div_euclid(DAY_MS));
        match today - that_day {
            ..=0 => {
                let minutes = local(updated).rem_euclid(DAY_MS) / MINUTE_MS;
                let part = |part: i64| u8::try_from(part).unwrap_or_default();
                Self::Today { hour: part(minutes / 60), minute: part(minutes % 60) }
            }
            1 => Self::Yesterday,
            _ => {
                let (_, month, day) = date(that_day);
                Self::Date { month, day }
            }
        }
    }
}

/// The date that is `days` after 1970-01-01 (the civil calendar, in eras of 400 years from a March).
fn date(days: i64) -> (i32, u8, u8) {
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let of_era = shifted.rem_euclid(146_097);
    let year_of_era = (of_era - of_era / 1_460 + of_era / 36_524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let from_march = (5 * of_year + 2) / 153;
    let day = of_year - (153 * from_march + 2) / 5 + 1;
    let month = if from_march < 10 { from_march + 3 } else { from_march - 9 };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    // A date outside of what the types hold is none a computer's clock gives.
    (i32::try_from(year).unwrap_or(i32::MAX), u8::try_from(month).unwrap_or(1), u8::try_from(day).unwrap_or(1))
}

/// The last part of `folder`, which it is called by.
pub fn folder_name(folder: &CanonicalDirectory) -> &str {
    let path = folder.as_str();
    path.rsplit('/').find(|part| !part.is_empty()).unwrap_or(path)
}

/// The folder `folder` is in, by its name.
fn parent_name(folder: &CanonicalDirectory) -> Option<&str> {
    folder.as_str().rsplit('/').filter(|part| !part.is_empty()).nth(1)
}

/// How each of `folders` is called so that no two read alike: two of one name say the folder they are in as
/// well, and two that agree in that too, their whole path.
pub fn distinct_names(folders: &[(&CanonicalDirectory, String)]) -> Vec<String> {
    let mut called: BTreeMap<&str, Vec<&CanonicalDirectory>> = BTreeMap::new();
    for (folder, name) in folders {
        called.entry(name).or_default().push(folder);
    }
    let name = |(folder, name): &(&CanonicalDirectory, String)| {
        let twins = called.get(name.as_str()).map_or(&[][..], Vec::as_slice);
        if twins.len() < 2 {
            return name.clone();
        }
        match parent_name(folder) {
            Some(above) if twins.iter().filter(|twin| parent_name(twin) == Some(above)).count() < 2 => {
                format!("{name} · {above}")
            }
            _ => folder.as_str().to_owned(),
        }
    };
    folders.iter().map(name).collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use codepuppy_contracts::entities::{WindowId, WorkspaceId};
    use codepuppy_contracts::ports::SequentialIdMint;

    use super::*;
    use crate::prompt::PromptOrigin;
    use crate::service::SessionService;
    use crate::{Command, DraftKey};

    /// 2026-12-24T01:30:00 on a wall eight hours ahead.
    const NOW: i64 = 1_798_047_000_000;
    const AHEAD: i16 = 480;

    fn folder(path: &str) -> CanonicalDirectory {
        CanonicalDirectory::new(path).unwrap()
    }

    fn chat(id: &str, updated_ms: u64, path: &str, project: &str) -> ListedChat {
        let title = Some(format!("chat {id}"));
        let project = Some(project.to_owned());
        ListedChat { session: SessionId::new(id).unwrap(), title, updated_ms, directory: folder(path), project }
    }

    fn project(id: &str, path: &str, name: Option<&str>) -> ListedProject {
        let of_folder = (path != "/").then(|| folder(path));
        ListedProject { id: id.to_owned(), folder: of_folder, name: name.map(str::to_owned) }
    }

    /// Every project with the chats it shows.
    fn shown(sessions: &SessionService, archived: &[&str], most: usize) -> Vec<(String, usize, Vec<String>)> {
        let archived: Vec<_> = archived.iter().map(|path| folder(path)).collect();
        let projects = sessions.snapshot().projects(&archived, |_| most).into_iter();
        let ids = |chats: Vec<ProjectChat>| chats.into_iter().map(|chat| chat.chat.session.as_str().to_owned());
        projects.map(|project| (project.name, project.total, ids(project.chats).collect())).collect()
    }

    fn listing() -> ChatListing {
        ChatListing {
            projects: vec![
                project("prj_shop", "/work/shop", Some("小店")),
                project("prj_home", "/Users/tide", None),
                project("prj_all", "/", None),
                project("prj_docs", "/work/docs", None),
                project("prj_default", "/Users/tide/Code Puppy Files", None),
            ],
            chats: vec![
                chat("ses_1", 10, "/work/shop", "prj_shop"),
                chat("ses_2", 30, "/work/shop/worktree", "prj_shop"),
                chat("ses_3", 20, "/work/notes", "prj_all"),
                chat("ses_4", 50, "/tmp/loose", "prj_all"),
                chat("ses_5", 40, "/work/notes", "prj_all"),
                chat("ses_6", 60, "/", "prj_all"),
                chat("ses_7", 70, "/Users/tide", "prj_home"),
            ],
            default_folder: Some(folder("/Users/tide/Code Puppy Files")),
        }
    }

    #[test]
    fn a_chat_stands_in_its_project_and_one_of_no_repository_under_its_folder() {
        let mut sessions = SessionService::new();
        assert!(!sessions.snapshot().projects.is_known());
        sessions.apply(Command::ChatsListed(listing())).unwrap();
        assert!(sessions.snapshot().projects.is_known());
        let of = |name: &str, total, chats: &[&str]| {
            (name.to_owned(), total, chats.iter().map(|id| (*id).to_owned()).collect::<Vec<_>>())
        };
        let all = [
            of("小店", 2, &["ses_2", "ses_1"]),
            of("loose", 1, &["ses_4"]),
            of("notes", 2, &["ses_5", "ses_3"]),
            of("docs", 0, &[]),
        ];
        assert_eq!(shown(&sessions, &[], 5), all, "neither the whole disk, nor the home folder, nor an unused default");
        assert_eq!(shown(&sessions, &[], 1)[0], of("小店", 2, &["ses_2"]));
        // Put away is exactly this folder, not the ones in it.
        assert_eq!(shown(&sessions, &["/work", "/work/notes"], 5), [&all[..2], &all[3..]].concat());

        // One that was only just started is there at once, in the default folder as well.
        let ids = SequentialIdMint::default();
        for (window, path) in [(1, "/work/docs"), (2, "/Users/tide/Code Puppy Files")] {
            let slot =
                DraftKey { window: WindowId::new(window), workspace: WorkspaceId::new("ws").unwrap(), session: None };
            sessions.apply(Command::EditDraft { key: slot.clone(), text: String::from("你好") }).unwrap();
            let prepared =
                sessions.prepare_prompt_submission(&slot, folder(path), PromptOrigin::Composer, &ids).unwrap();
            sessions.begin_prompt_submission(prepared);
        }
        let now = shown(&sessions, &[], 5);
        assert_eq!((now[3].0.as_str(), now[3].1), ("docs", 1));
        assert_eq!((now[4].0.as_str(), now[4].1), ("Code Puppy", 1));
        let projects = sessions.snapshot().projects(&[], |_| 5);
        assert_eq!(projects[3].chats[0].updated, None, "the engine has not listed it");
        assert_eq!(projects[0].chats[0].updated, Some(UtcTimestamp::from_epoch_millis(30)));
    }

    #[test]
    fn a_chat_is_found_in_its_project_and_a_project_by_its_folder() {
        let mut sessions = SessionService::new();
        sessions.apply(Command::ChatsListed(listing())).unwrap();
        let snapshot = sessions.snapshot();
        let id = |id: &str| SessionId::new(id).unwrap();
        assert_eq!(snapshot.place_of_chat(&id("ses_1")), Some((&folder("/work/shop"), 1)));
        assert_eq!(snapshot.place_of_chat(&id("ses_2")), Some((&folder("/work/shop"), 0)));
        assert_eq!(snapshot.chat_folder(&id("ses_2")), Some(&folder("/work/shop/worktree")), "where it works");
        assert_eq!(snapshot.place_of_chat(&id("ses_7")), None, "it is in nothing that is shown");
        assert_eq!(snapshot.chat_folder(&id("ses_none")), None);
        // Also one the engine does not list any more, and two of one name can be told apart.
        let away = ["/gone/shop", "/work/shop", "/Users/tide/Code Puppy Files"].map(folder);
        assert_eq!(snapshot.folder_names(&away), ["shop · gone", "shop · work", "Code Puppy"]);
    }

    #[test]
    fn without_the_projects_of_the_engine_every_chat_stands_under_its_folder() {
        let mut sessions = SessionService::new();
        let opened = Command::ChatsListed(ChatListing { projects: Vec::new(), ..listing() });
        sessions.apply(opened).unwrap();
        let names: Vec<_> = shown(&sessions, &[], 5).into_iter().map(|(name, ..)| name).collect();
        assert_eq!(names, ["loose", "notes", "worktree", "shop"], "the one that went on last first");
    }

    fn age(before_ms: i64) -> ChatAge {
        let at = UtcTimestamp::from_epoch_millis;
        ChatAge::of(at(NOW - before_ms), at(NOW), AHEAD)
    }

    #[test]
    fn an_age_is_told_on_the_calendar_of_the_user() {
        assert_eq!(age(59_999), ChatAge::JustNow);
        assert_eq!(age(-5_000), ChatAge::JustNow, "a clock that was set back");
        assert_eq!(age(MINUTE_MS), ChatAge::Minutes(1));
        assert_eq!(age(HOUR_MS - 1), ChatAge::Minutes(59));
        assert_eq!(age(HOUR_MS), ChatAge::Hours(1), "still the same day");
        assert_eq!(age(2 * HOUR_MS), ChatAge::Yesterday, "two hours ago was the day before");
        assert_eq!(age(26 * HOUR_MS), ChatAge::Days(2));
        assert_eq!(age(3 * DAY_MS), ChatAge::Days(3));
        assert_eq!(age(4 * DAY_MS), ChatAge::Date { month: 12, day: 20 });
        assert_eq!(age(400 * DAY_MS), ChatAge::DateOfYear { year: 2025, month: 11, day: 19 });
    }

    #[test]
    fn a_day_is_told_in_a_word_and_today_by_the_clock() {
        let day = |before_ms: i64| {
            let at = UtcTimestamp::from_epoch_millis;
            ChatDay::of(at(NOW - before_ms), at(NOW), AHEAD)
        };
        let local = (NOW + i64::from(AHEAD) * MINUTE_MS).rem_euclid(DAY_MS) / MINUTE_MS;
        let now = ChatDay::Today { hour: (local / 60) as u8, minute: (local % 60) as u8 };
        assert_eq!((day(0), day(2 * HOUR_MS)), (now, ChatDay::Yesterday));
        assert!(matches!(day(-HOUR_MS), ChatDay::Today { .. }), "a clock that was set back");
        assert_eq!(day(4 * DAY_MS), ChatDay::Date { month: 12, day: 20 });
        assert_eq!(day(400 * DAY_MS), ChatDay::Date { month: 11, day: 19 }, "without the year");
    }

    #[test]
    fn dates_are_those_of_the_calendar() {
        assert_eq!(date(0), (1970, 1, 1));
        assert_eq!(date(-1), (1969, 12, 31));
        assert_eq!(date(11_016), (2000, 2, 29));
        assert_eq!(date(11_017), (2000, 3, 1));
        assert_eq!(date(20_811), (2026, 12, 24));
    }

    #[test]
    fn folders_of_one_name_say_where_they_are() {
        let folders = ["/a/report", "/b/report", "/b/notes", "/x/c/logs", "/y/c/logs", "/"];
        let folders = folders.map(|path| CanonicalDirectory::new(path).unwrap());
        let named: Vec<_> = folders.iter().map(|folder| (folder, folder_name(folder).to_owned())).collect();
        let names = distinct_names(&named);
        assert_eq!(names, ["report · a", "report · b", "notes", "/x/c/logs", "/y/c/logs", "/"]);
    }
}
