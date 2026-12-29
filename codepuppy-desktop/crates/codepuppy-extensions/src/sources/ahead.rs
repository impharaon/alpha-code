//! What chats want to install from outside the catalogue, read before the user is asked about it: the card says what is in
//! it, and what the user agrees to is what is installed (`captureCandidate`, `installPlan` and `release` of
//! `packages/ui-mac/src/main/plugin-sources.ts`).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, TryLockError};

use super::search::Hit;
use super::searched::{Remembered, make_room};
use super::{Found, SourcePorts, SourceRefusal};
use crate::conversion::local::ConvertedLocal;

/// How many are kept beside those a card rests on. The oldest is forgotten first, and is read again where it is installed
/// all the same.
const KEPT: usize = 16;

/// Why what an install would be of is not there.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub(crate) enum Unread {
    #[error("its source was not read")]
    NotRead,
    #[error("its source does not have it")]
    Missing,
    /// A command of its source says where it is, which runs once the user agreed to the install.
    #[error("what this installs was not shown; ask again")]
    Waits,
    #[error("{0}")]
    Refused(SourceRefusal),
}

/// What came of reading one.
type Read = Result<Arc<ConvertedLocal>, Unread>;

#[derive(Debug, Default)]
pub(crate) struct One {
    /// Who reads it holds this until it is there. Everybody else who wants it waits for that.
    reads: Mutex<()>,
    /// As its source lists it, as soon as that is known.
    hit: Mutex<Option<Arc<Hit>>>,
    read: Mutex<Option<Read>>,
    /// An install has it. From then on it is there only for the cards of others that rest on it.
    is_had: AtomicBool,
}

/// What is known of one of them.
#[derive(Clone, Debug)]
pub(crate) struct Known {
    /// As its source lists it.
    pub hit: Option<Arc<Hit>>,
    pub read: Read,
}

/// Those that chats want, by the id that names each, the oldest first.
#[derive(Clone, Debug, Default)]
pub struct Ahead(Arc<Mutex<Remembered<One>>>);

fn held<T>(one: &Mutex<T>) -> MutexGuard<'_, T> {
    one.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether nothing more is to be read of one that this `came` of.
const fn is_over(came: Option<&Read>, has_waited: bool, has_agreed: bool) -> bool {
    match came {
        None => false,
        Some(Ok(_)) => true,
        // Its command runs now.
        Some(Err(Unread::Waits)) => !has_agreed,
        // What did not come is asked for again, but not by who waited for it just now.
        Some(Err(_)) => has_waited,
    }
}

impl Ahead {
    /// Reads the one that `id` names, unless that was done. Whoever comes while another reads it waits for that and takes
    /// what comes of it. `has_agreed` says that the user agreed to install it.
    pub(crate) fn read(&self, id: &str, has_agreed: bool, ports: &dyn SourcePorts) {
        if Hit::is_named(id) {
            self.one(id).read(id, has_agreed, ports);
        }
    }

    fn all(&self) -> MutexGuard<'_, Remembered<One>> {
        let mut all = held(&self.0);
        all.retain(|(_, one)| !one.is_had.load(Ordering::Relaxed) || Arc::strong_count(one) > 1);
        all
    }

    fn one(&self, id: &str) -> Arc<One> {
        let mut all = self.all();
        if let Some((_, one)) = all.iter().find(|(own, _)| own == id) {
            return Arc::clone(one);
        }
        let one = Arc::<One>::default();
        make_room(&mut all, KEPT);
        all.push_back((id.to_owned(), Arc::clone(&one)));
        one
    }

    /// What there is by now of the one that `id` names. It is not forgotten as long as somebody has it.
    pub(crate) fn of(&self, id: &str) -> Option<Arc<One>> {
        self.all().iter().find(|(own, _)| own == id).map(|(_, one)| Arc::clone(one))
    }

    /// What is known by now of the one that `id` names. It waits for nobody.
    pub(crate) fn known(&self, id: &str) -> Known {
        let one = self.of(id);
        let hit = one.as_ref().and_then(|one| held(&one.hit).clone());
        let read = one.as_ref().and_then(|one| held(&one.read).clone());
        Known { hit, read: read.unwrap_or(Err(Unread::NotRead)) }
    }

    /// An install has it. Whoever wants it after that reads its source again, but for a card that rests on it already.
    pub(crate) fn forget(&self, id: &str) {
        let all = self.all();
        all.iter().filter(|(own, _)| own == id).for_each(|(_, one)| one.is_had.store(true, Ordering::Relaxed));
    }
}

impl One {
    fn read(&self, id: &str, has_agreed: bool, ports: &dyn SourcePorts) {
        let (_reads, has_waited) = match self.reads.try_lock() {
            Ok(reads) => (reads, false),
            Err(TryLockError::Poisoned(reads)) => (reads.into_inner(), false),
            Err(TryLockError::WouldBlock) => (held(&self.reads), true),
        };
        let came = held(&self.read).clone();
        if !is_over(came.as_ref(), has_waited, has_agreed) {
            // The user agreed to the very one they were shown.
            let shown = held(&self.hit).clone().filter(|_| matches!(came, Some(Err(Unread::Waits))));
            let read = self.fetched(id, shown, has_agreed, ports);
            *held(&self.read) = Some(read);
        }
    }

    fn fetched(&self, id: &str, shown: Option<Arc<Hit>>, has_agreed: bool, ports: &dyn SourcePorts) -> Read {
        let hit = match shown {
            None => Hit::find(id, ports).map_err(Unread::Refused)?,
            shown => shown,
        };
        held(&self.hit).clone_from(&hit);
        let hit = hit.ok_or(Unread::Missing)?;
        if hit.runs_command() && !has_agreed {
            return Err(Unread::Waits);
        }
        match hit.take(ports).map_err(Unread::Refused)? {
            Found::Plugin(plugin) => Ok(Arc::new(plugin.made)),
            Found::Market(_) => Err(Unread::Refused(SourceRefusal::Nothing)),
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::thread;

    use super::super::FetchFault;
    use super::super::tests::{CLAUDE_PAGE, HUB_ID, Web, XCODE_ID};
    use super::*;

    const NOTHING: [&str; 0] = [];
    /// What npm says of the package is asked for as it is looked up and as it is fetched, and then the package.
    const READ: usize = 3;

    #[test]
    fn what_a_chat_wants_is_read_once_and_kept_until_an_install_has_it() {
        let (web, ahead) = (Web::recorded(), Ahead::default());
        assert_eq!(ahead.known(HUB_ID).read.unwrap_err(), Unread::NotRead);
        ahead.read(HUB_ID, false, &web);
        let Known { hit, read } = ahead.known(HUB_ID);
        assert_eq!(hit.unwrap().found.id, HUB_ID);
        assert_eq!(web.urls().len(), READ);
        ahead.read(HUB_ID, true, &web);
        assert!(Arc::ptr_eq(&read.unwrap(), &ahead.known(HUB_ID).read.unwrap()));
        ahead.forget(HUB_ID);
        assert_eq!(ahead.known(HUB_ID).read.unwrap_err(), Unread::NotRead);
        // The catalogue is here already.
        ahead.read("mcp:git", false, &web);
        assert_eq!((web.urls().as_slice(), ahead.known("mcp:git").hit), (NOTHING.map(String::from).as_slice(), None));

        ahead.read(HUB_ID, false, &web);
        for at in 0..KEPT {
            assert!(ahead.known(HUB_ID).read.is_ok(), "{at}");
            ahead.one(&at.to_string());
        }
        assert_eq!(ahead.known(HUB_ID).read.unwrap_err(), Unread::NotRead, "the oldest goes first");
        // Not while a card rests on it, whatever is read or installed meanwhile: the user may take their time.
        ahead.read(HUB_ID, false, &web);
        let cards = [ahead.of(HUB_ID), ahead.of(HUB_ID)];
        (0..KEPT * 2).for_each(|at| drop(ahead.one(&at.to_string())));
        assert!(ahead.known(HUB_ID).read.is_ok() && held(&ahead.0).len() == KEPT + 1);
        ahead.forget(HUB_ID);
        let [first, second] = cards;
        drop(first);
        assert!(ahead.known(HUB_ID).read.is_ok(), "one of the two is installed, the other still waits");
        drop(second);
        assert_eq!(ahead.known(HUB_ID).read.unwrap_err(), Unread::NotRead);
    }

    #[test]
    fn whoever_wants_what_another_reads_waits_for_it() {
        let ahead = Ahead::default();
        let read = || {
            let web = Web::recorded();
            ahead.read(HUB_ID, false, &web);
            assert!(ahead.known(HUB_ID).read.is_ok());
            web.urls().len()
        };
        let asked = thread::scope(|scope| {
            let all = [(); 4].map(|()| scope.spawn(read));
            all.map(|one| one.join().unwrap()).iter().sum::<usize>()
        });
        assert_eq!(asked, READ, "one of them asked for it");
        // The page waits for nobody, and what is there is there while somebody reads it again.
        for (id, is_there) in [(HUB_ID, true), (XCODE_ID, false)] {
            let one = ahead.one(id);
            let _reads = one.reads.lock().unwrap();
            let Known { hit, read } = ahead.known(id);
            assert_eq!((hit.is_some(), read.is_ok()), (is_there, is_there), "{id}");
        }

        let failed: Read = Err(Unread::Refused(SourceRefusal::Unreadable));
        assert!(is_over(Some(&failed), true, true), "who waited for it hears the same");
        assert!(!is_over(Some(&failed), false, false), "who comes later has it asked for again");
    }

    /// The one entry of the official marketplaces that is like that (`xcode`).
    #[test]
    fn a_command_runs_once_and_not_before_the_user_agreed() {
        let (web, ahead) = (Web::recorded(), Ahead::default());
        let ran = |web: &Web| web.urls().into_iter().filter(|url| url.starts_with("run ")).collect::<Vec<_>>();
        for _ in 0..2 {
            ahead.read(XCODE_ID, false, &web);
            let Known { hit, read } = ahead.known(XCODE_ID);
            assert_eq!((hit.unwrap().found.name.as_str(), read.unwrap_err()), ("xcode", Unread::Waits));
        }
        assert_eq!(ran(&web), NOTHING);
        ahead.read(XCODE_ID, true, &web);
        let command = "xcrun agent plugin path --plugin-format claude";
        assert_eq!(ran(&web), [format!("run {command}")]);
        let made = ahead.known(XCODE_ID).read.unwrap();
        assert_eq!(made.plugin.files.keys().collect::<Vec<_>>(), ["skills/one/SKILL.md"], "what it found");
        // Its list is where it is found again, and the command tells whether that is the one the user agreed to.
        let says = ["locator", "entryName", "command"].map(|field| made.plugin.definition["source"][field].as_str());
        assert_eq!(says, [CLAUDE_PAGE, "xcode", command].map(Some));
        ahead.read(XCODE_ID, true, &web);
        assert_eq!(ran(&web), NOTHING, "what it found is kept");
    }

    #[test]
    fn what_did_not_come_is_asked_for_again_and_what_its_source_does_not_have_is_missing() {
        let (web, ahead) = (Web::recorded(), Ahead::default());
        let archive = "npmjs/opencode-skills-hub/-/opencode-skills-hub-0.0.5.tgz";
        web.fail(&Web::here(archive), FetchFault::Http(503));
        ahead.read(HUB_ID, false, &web);
        let Known { hit, read } = ahead.known(HUB_ID);
        assert!(hit.is_some(), "what it is called is known");
        assert_eq!(read.unwrap_err(), Unread::Refused(SourceRefusal::Fetch(FetchFault::Network)));
        ahead.read(HUB_ID, false, &Web::recorded());
        assert!(ahead.known(HUB_ID).read.is_ok());

        let gone = XCODE_ID.replace("xcode", "gone");
        ahead.read(&gone, false, &web);
        let Known { hit, read } = ahead.known(&gone);
        assert_eq!((hit, read.unwrap_err()), (None, Unread::Missing));
    }
}
