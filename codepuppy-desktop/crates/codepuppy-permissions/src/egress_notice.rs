//! What is said to the engine of a connection nobody had allowed (N6 of `network-egress-approval.ts`).
//!
//! The program that wanted the connection hears of a refusal, and mostly keeps it to itself: `curl` throws away what
//! a proxy says. So the assistant is told by the side: everything that ran while the connection was open is told
//! what became of it, and the extension puts one sentence beside what the tool or the chat says next. Who opened the
//! connection is not known and never claimed.

use codepuppy_contracts::entities::ApprovalRequestId;

use crate::egress_cua::EgressDestination;
use crate::network_activity::RunningWork;

/// What became of a connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EgressWord {
    /// The user has its card.
    Waiting,
    UserDenied,
    /// Nobody decided while it was open.
    TimedOut,
    /// It leads into a local network, where nothing goes that the user did not allow.
    NonPublic,
    /// It leads to this computer, where a permission for a site does not lead.
    ThisComputer,
    /// It may go on. Whatever was said before does not count any more.
    Allowed,
}

/// `word` about one connection, for everything in `to`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EgressNotice {
    /// The question it is about. A later notice about the same one takes the place of the earlier.
    pub request: ApprovalRequestId,
    pub destination: EgressDestination,
    pub word: EgressWord,
    pub to: Vec<RunningWork>,
}

/// What was said of one connection so far.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EgressTold {
    request: ApprovalRequestId,
    destination: EgressDestination,
    word: Option<EgressWord>,
    to: Vec<RunningWork>,
}

impl EgressTold {
    pub const fn new(request: ApprovalRequestId, destination: EgressDestination) -> Self {
        Self { request, destination, word: None, to: Vec::new() }
    }

    /// Has `word` said to everything in `running` and to all that heard of the connection before. `None` when that is
    /// no news to any of them, and when nothing runs that could hear it. Once it was decided nothing waits any more,
    /// and that it may go on is news only where something else was said.
    pub fn say<'a>(
        &mut self,
        word: EgressWord,
        running: impl IntoIterator<Item = &'a RunningWork>,
    ) -> Option<EgressNotice> {
        let is_past = match (self.word, word) {
            (None, EgressWord::Allowed) => true,
            (Some(said), EgressWord::Waiting) => said != EgressWord::Waiting,
            _ => false,
        };
        if is_past {
            return None;
        }
        let known = self.to.len();
        for work in running {
            if !self.to.iter().any(|told| told.key() == work.key()) {
                self.to.push(work.clone());
            }
        }
        if self.to.is_empty() || (self.word == Some(word) && self.to.len() == known) {
            return None;
        }
        self.word = Some(word);
        Some(EgressNotice {
            request: self.request.clone(),
            destination: self.destination.clone(),
            word,
            to: self.to.clone(),
        })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use codepuppy_contracts::entities::{CanonicalDirectory, SessionId};

    use super::*;
    use crate::egress_documents::EgressSessionRef;
    use crate::network_activity::WorkKind;

    fn shell(id: &str) -> RunningWork {
        let session = SessionId::new("ses_1").unwrap();
        let session = EgressSessionRef { generation: 1, session, directory: CanonicalDirectory::new("/w").unwrap() };
        RunningWork::new(WorkKind::Shell(id.to_owned()), session)
    }

    #[test]
    fn whoever_ran_while_a_connection_was_open_hears_once_what_became_of_it() {
        let request = ApprovalRequestId::new("net_1").unwrap();
        let destination = EgressDestination::new("a.test", 443).unwrap();
        let mut told = EgressTold::new(request, destination);
        let (first, second) = (shell("one"), shell("two"));
        let mut say = |word, running: &[RunningWork]| {
            let said = told.say(word, running)?;
            Some((said.word, said.to.iter().map(|work| work.shell().unwrap().to_owned()).collect::<Vec<_>>()))
        };
        assert_eq!(say(EgressWord::Waiting, &[]), None, "nothing runs");
        assert_eq!(say(EgressWord::Allowed, std::slice::from_ref(&first)), None, "nobody was told anything else");
        let waits = |to: &[&str]| Some((EgressWord::Waiting, to.iter().map(|name| (*name).to_owned()).collect()));
        assert_eq!(say(EgressWord::Waiting, std::slice::from_ref(&first)), waits(&["one"]));
        assert_eq!(say(EgressWord::Waiting, std::slice::from_ref(&first)), None, "no news");
        assert_eq!(say(EgressWord::Waiting, &[first.clone(), second.clone()]), waits(&["one", "two"]));
        // The one that opened it may have ended by then: a program that gave up.
        let (word, to) = say(EgressWord::UserDenied, std::slice::from_ref(&second)).unwrap();
        assert_eq!((word, to.len()), (EgressWord::UserDenied, 2));
        assert_eq!(say(EgressWord::UserDenied, &[]), None, "said for each connection that waited");
        assert_eq!(say(EgressWord::Waiting, &[shell("three")]), None, "it does not wait again");
    }
}
