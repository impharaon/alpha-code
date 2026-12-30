//! The installs that wait for the user and those that are on their way (writer `mcp-governance`). Of one package, as the
//! very definition it was asked for as and for one project or for all of them ([`InstallSubject`]), each account has one
//! at a time: the user is asked about it in one place and once, and whoever asks for the same, on the page or in a
//! chat, waits for the answer the first of them waits for. It ends with the account it is for.

use std::collections::BTreeSet;
use std::sync::{Arc, OnceLock};

use codepuppy_contracts::entities::{AccountEpoch, AccountId, WindowId};
use codepuppy_contracts::primitives::Sha256Digest;

use crate::chat_install::Goes;
use crate::governance::{AccountStanding, InstallAccount, InstallDecision, InstallRelation, InstallSubject};

/// How an install ended. `E` says why it failed, in the words of whoever carries it out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InstallEnd<E> {
    Installed,
    Failed(E),
    /// Nothing came of it, and nothing went wrong: the user declined it, or whom it was for has gone.
    Dropped,
}

/// The end of one install, once it is there.
#[derive(Debug)]
pub struct Settlement<E>(OnceLock<InstallEnd<E>>);

impl<E: Clone> Settlement<E> {
    /// How it ended; `None` while it is on its way.
    pub fn end(&self) -> Option<InstallEnd<E>> {
        self.0.get().cloned()
    }
}

/// The side of whoever waits for an install, an engine or a page.
pub type AwaitedInstall<E> = Arc<Settlement<E>>;

/// The one answer to everybody who waits for an install. There is one for each subject from the first question or press
/// about it, and it goes with the install through every step: whoever drops it on the way, for whatever reason, has
/// answered that nothing was installed.
#[derive(Debug)]
pub struct InstallAnswer<E>(AwaitedInstall<E>);

impl<E> Default for InstallAnswer<E> {
    fn default() -> Self {
        Self(Arc::new(Settlement(OnceLock::new())))
    }
}

impl<E> InstallAnswer<E> {
    pub fn installed(self) {
        self.settle(InstallEnd::Installed);
    }

    pub fn failed(self, error: E) {
        self.settle(InstallEnd::Failed(error));
    }

    pub fn awaited(&self) -> AwaitedInstall<E> {
        Arc::clone(&self.0)
    }

    /// The first word stands.
    fn settle(&self, end: InstallEnd<E>) {
        self.0.0.set(end).ok();
    }
}

impl<E> Drop for InstallAnswer<E> {
    fn drop(&mut self) {
        self.settle(InstallEnd::Dropped);
    }
}

/// Those who wait for an install somebody else began (`W` is what each goes on with once it ends).
#[derive(Debug)]
pub struct Joined<W, E>(Vec<(W, AccountEpoch, AwaitedInstall<E>)>);

impl<W, E> Default for Joined<W, E> {
    fn default() -> Self {
        Self(Vec::new())
    }
}

impl<W, E: Clone> Joined<W, E> {
    /// `who` waits for `install`, for `account`.
    pub fn join(&mut self, who: W, account: AccountEpoch, install: AwaitedInstall<E>) {
        self.0.push((who, account, install));
    }

    pub const fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Those whose install has ended, with how it did for them, in the order they came: whoever waited for an account
    /// other than `account`, which is here now, hears of no end but that nothing comes of it any more. The others wait on.
    pub fn ended(&mut self, account: AccountEpoch) -> Vec<(W, InstallEnd<E>)> {
        let mut ended = Vec::new();
        for (who, of, install) in std::mem::take(&mut self.0) {
            match install.end() {
                None => self.0.push((who, of, install)),
                Some(end) => ended.push((who, if of == account { end } else { InstallEnd::Dropped })),
            }
        }
        ended
    }
}

/// What the user has not answered yet.
struct Question<T, E> {
    subject: InstallSubject,
    /// Who was asked. Nobody else answers it.
    account: AccountEpoch,
    /// What it goes on with once they agree.
    of: T,
    answer: InstallAnswer<E>,
}

/// An install the user agreed to and that has not ended.
struct Running<E> {
    subject: InstallSubject,
    /// Whom it is for. It ends with them, so nobody who comes after them waits for it.
    account: AccountEpoch,
    install: AwaitedInstall<E>,
}

/// An install a tool asks for in a chat.
pub struct ChatAsk<W, C> {
    /// The name the tool gave it.
    pub request: String,
    pub subject: InstallSubject,
    pub account: AccountEpoch,
    /// What becomes of it while the user agreed to nothing ([`crate::governance::decide_install`]).
    pub decision: InstallDecision,
    /// Its code runs inside the engine. Its card in the chat says nothing of that.
    pub runs_code: bool,
    /// What it goes on with where the user allowed it on that card.
    pub allowed: Option<W>,
    /// What the page asks about otherwise.
    pub of: C,
}

/// How an install goes on that a chat asks for.
#[derive(Debug)]
pub enum ChatStep<W, E> {
    /// There is nothing more to do for it.
    Is(Goes<E>),
    /// It is installed as it is asked for, but no engine could be told so far.
    Unpublished,
    /// The user agreed to it already, and it begins with this. The answer is for everybody who waits for it, and what
    /// comes last is how it goes from then on.
    Begins(W, InstallAnswer<E>, Goes<E>),
}

/// The installs of whoever is signed in, each in one place at a time: asked of the user of a window (`W` is what it goes
/// on with once they agree), asked for by a chat and shown on the page (`C`), or on its way.
pub struct InstallDesk<W, C, E> {
    accounts: InstallAccount,
    /// The oldest first: a window is asked about one after the other.
    windows: Vec<(WindowId, Question<W, E>)>,
    /// By the name the tool gave each, the oldest first.
    chats: Vec<(String, Question<C, E>)>,
    running: Vec<Running<E>>,
}

impl<W, C, E> Default for InstallDesk<W, C, E> {
    fn default() -> Self {
        Self { accounts: InstallAccount::default(), windows: Vec::new(), chats: Vec::new(), running: Vec::new() }
    }
}

impl<W, C, E> InstallDesk<W, C, E> {
    // ── whose they are ───────────────────────────────────────────────────────────────────────

    /// The active account changed to `epoch`, from `previous` to `current`. What waits or runs for an earlier one ends
    /// at once, so that no other takes it over or shares what comes of it, and that account is told once when it is
    /// back.
    pub fn account_changed(&mut self, epoch: AccountEpoch, previous: Option<AccountId>, current: Option<AccountId>) {
        let had_waiting = self.chats.iter().any(|(_, asked)| asked.account != epoch)
            || self.windows.iter().any(|(_, asked)| asked.account != epoch);
        if self.accounts.changed(epoch, previous, current, had_waiting) {
            let is_here = |account| self.accounts.standing(account) == AccountStanding::Current;
            self.chats.retain(|(_, asked)| is_here(asked.account));
            self.windows.retain(|(_, asked)| is_here(asked.account));
            self.running.retain(|run| is_here(run.account));
        }
    }

    /// Knows whom `previous` knew, in whose place it comes. What waited or ran there ended with it.
    pub fn follow(&mut self, previous: &mut Self) {
        self.accounts = std::mem::take(&mut previous.accounts);
    }

    /// Whether what was begun for `account` still counts.
    pub fn is_here(&self, account: AccountEpoch) -> bool {
        self.accounts.standing(account) == AccountStanding::Current
    }

    /// Whether the active account is to be told that what it was asked ended while another was here.
    pub fn has_ended_notice(&self) -> bool {
        self.accounts.has_ended_notice()
    }

    /// The same, once.
    pub fn take_ended_notice(&mut self) -> bool {
        self.accounts.take_ended_notice()
    }

    /// Whether who asks for the first of these, each with the account it is for, waits for the second.
    fn is_same(
        &self,
        (subject, account): (&InstallSubject, AccountEpoch),
        (held, owner): (&InstallSubject, AccountEpoch),
    ) -> bool {
        self.accounts.relation(account, subject, owner, held) == InstallRelation::SameInstall
    }

    // ── one of each at a time ────────────────────────────────────────────────────────────────

    /// All that are on their way, with what each is of and whom it is for.
    pub fn running(&self) -> impl Iterator<Item = (&InstallSubject, AccountEpoch, &AwaitedInstall<E>)> {
        let running = self.running.iter().filter(|run| run.install.0.get().is_none());
        running.map(|run| (&run.subject, run.account, &run.install))
    }

    /// The install of `subject` that `account` waits for already.
    pub fn on_its_way(&self, subject: &InstallSubject, account: AccountEpoch) -> Option<AwaitedInstall<E>> {
        let mut running = self.running();
        let same = running.find(|(held, owner, _)| self.is_same((subject, account), (held, *owner)));
        same.map(|(.., install)| Arc::clone(install))
    }

    /// The install of `subject` is on its way for `account` until `answer` is given.
    pub fn begin(&mut self, subject: InstallSubject, account: AccountEpoch, answer: &InstallAnswer<E>) {
        self.running.retain(|run| run.install.0.get().is_none());
        self.running.push(Running { subject, account, install: answer.awaited() });
    }

    /// Takes back the question the user of `account` was asked about `subject`, in a window or for a chat: who asks for
    /// it now under the same account goes on with the answer whoever asked first waits for.
    pub fn take_question(&mut self, subject: &InstallSubject, account: AccountEpoch) -> InstallAnswer<E> {
        let asks = (subject, account);
        if let Some(at) = self.chats.iter().position(|(_, asked)| self.is_same(asks, (&asked.subject, asked.account))) {
            return self.chats.remove(at).1.answer;
        }
        let window = self.windows.iter().position(|(_, asked)| self.is_same(asks, (&asked.subject, asked.account)));
        window.map(|at| self.windows.remove(at).1.answer).unwrap_or_default()
    }

    // ── asking the user ──────────────────────────────────────────────────────────────────────

    /// Asks the user of `window` about the install of `subject`, and nobody else about it any more: after what the window
    /// was asked before and has not answered. `open` are the windows there are: what a closed one was asked is dropped.
    pub fn ask(
        &mut self,
        (window, account): (WindowId, AccountEpoch),
        open: &BTreeSet<WindowId>,
        subject: InstallSubject,
        of: W,
    ) {
        let answer = self.take_question(&subject, account);
        self.windows.retain(|(asked, _)| open.contains(asked));
        self.windows.push((window, Question { subject, account, of, answer }));
    }

    /// What each window is asked now.
    pub fn asked_in_windows(&self) -> impl Iterator<Item = (WindowId, &W)> {
        let is_next = |at: usize, window| self.windows[..at].iter().all(|(before, _)| *before != window);
        let asked = self.windows.iter().enumerate().filter(move |(at, (window, _))| is_next(*at, *window));
        asked.map(|(_, (window, asked))| (*window, &asked.of))
    }

    /// The place of what `window` is asked now.
    fn asked_now(&self, window: WindowId) -> Option<usize> {
        self.windows.iter().position(|(asked, _)| *asked == window)
    }

    /// The user of `window` agreed to the definition `digest` names. `None` where anything else waits there by now, or
    /// for another account: that is not what they agreed to, and waits on.
    pub fn agree(
        &mut self,
        (window, account): (WindowId, AccountEpoch),
        digest: &Sha256Digest,
    ) -> Option<(W, InstallAnswer<E>)> {
        let at = self.asked_now(window)?;
        let asked = &self.windows[at].1;
        let may_confirm = self.accounts.may_confirm(account, asked.account) == AccountStanding::Current;
        if asked.subject.digest != *digest || !may_confirm {
            return None;
        }
        let (_, asked) = self.windows.remove(at);
        Some((asked.of, asked.answer))
    }

    /// The user of `window` does not agree to what it was asked, or closed it.
    pub fn dismiss(&mut self, window: WindowId) {
        if let Some(at) = self.asked_now(window) {
            self.windows.remove(at);
        }
    }

    /// How an install goes on that a chat asks for. One that is there or on its way is not asked about again. One the
    /// user allowed on its card in the chat goes on at once, unless it brings along code of which that says nothing. The
    /// page asks about any other, once for everybody who wants the same.
    pub fn ask_in_chat(&mut self, ask: ChatAsk<W, C>) -> ChatStep<W, E> {
        let ChatAsk { request, subject, account, decision, runs_code, allowed, of } = ask;
        match decision {
            InstallDecision::IsThere => return ChatStep::Is(Goes::WasThere(subject)),
            InstallDecision::Unpublished => return ChatStep::Unpublished,
            _ => {}
        }
        if let Some(install) = self.on_its_way(&subject, account) {
            return ChatStep::Is(Goes::OnItsWay(subject, install));
        }
        if let Some(allowed) = allowed.filter(|_| !runs_code) {
            let answer = self.take_question(&subject, account);
            let goes = Goes::OnItsWay(subject, answer.awaited());
            return ChatStep::Begins(allowed, answer, goes);
        }
        let in_chats = self.chats.iter().map(|(_, asked)| (&asked.subject, asked.account, &asked.answer));
        let in_windows = self.windows.iter().map(|(_, asked)| (&asked.subject, asked.account, &asked.answer));
        let mut asked = in_chats.chain(in_windows);
        let same = asked.find(|(held, owner, _)| self.is_same((&subject, account), (held, *owner)));
        if let Some(install) = same.map(|(.., answer)| answer.awaited()) {
            return ChatStep::Is(Goes::Asks(subject, install));
        }
        let answer = InstallAnswer::default();
        let install = answer.awaited();
        self.chats.push((request, Question { subject: subject.clone(), account, of, answer }));
        ChatStep::Is(Goes::Asks(subject, install))
    }

    /// What chats asked for that the page asks about, the oldest first, by the name the tool gave each.
    pub fn asked_in_chats(&self) -> impl Iterator<Item = (&str, &InstallSubject, &C)> {
        self.chats.iter().map(|(request, asked)| (request.as_str(), &asked.subject, &asked.of))
    }

    /// The user of `account` agreed on the page to what a chat asked for as `request`. `None` where nobody waits for
    /// that any more, or another account does.
    pub fn confirm(&mut self, request: &str, account: AccountEpoch) -> Option<(C, InstallAnswer<E>)> {
        let is_it = |(name, asked): &(String, Question<C, E>)| {
            name == request && self.accounts.may_confirm(account, asked.account) == AccountStanding::Current
        };
        let at = self.chats.iter().position(is_it)?;
        let (_, asked) = self.chats.remove(at);
        Some((asked.of, asked.answer))
    }

    /// Nothing comes of what a chat asked for as `request`: the user declined it, or nobody can be asked any more.
    pub fn decline(&mut self, request: &str) {
        self.chats.retain(|(name, _)| name != request);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use codepuppy_contracts::entities::{CanonicalDirectory, PackageId};

    use super::*;

    type Desk = InstallDesk<&'static str, &'static str, &'static str>;
    type Step = ChatStep<&'static str, &'static str>;

    const ALICE: AccountEpoch = AccountEpoch::new(1);
    const BOB: AccountEpoch = AccountEpoch::new(2);

    fn notes(project: Option<&str>) -> InstallSubject {
        InstallSubject {
            id: PackageId::new("package:notes").unwrap(),
            digest: Sha256Digest::hash_bytes(b"as offered"),
            project: project.map(|project| CanonicalDirectory::new(project).unwrap()),
        }
    }

    /// A chat asks for `subject`, which the user allowed on no card.
    fn ask(request: &str, subject: InstallSubject, account: AccountEpoch) -> ChatAsk<&'static str, &'static str> {
        ChatAsk {
            request: request.to_owned(),
            subject,
            account,
            decision: InstallDecision::AsksUser,
            runs_code: false,
            allowed: None,
            of: "asked for",
        }
    }

    /// Who waits for the end of what the page asks about.
    fn waits(step: Step) -> AwaitedInstall<&'static str> {
        let ChatStep::Is(Goes::Asks(_, install)) = step else { panic!("the page does not ask: {step:?}") };
        install
    }

    fn windows(desk: &Desk) -> Vec<(WindowId, &'static str)> {
        desk.asked_in_windows().map(|(window, of)| (window, *of)).collect()
    }

    fn chats(desk: &Desk) -> Vec<&str> {
        desk.asked_in_chats().map(|(request, ..)| request).collect()
    }

    #[test]
    fn whoever_asks_for_the_same_is_asked_once_where_it_was_asked_last_and_hears_the_one_answer() {
        let mut desk = Desk::default();
        let (one, other) = (WindowId::new(1), WindowId::new(2));
        let open = BTreeSet::from([one, other]);
        let digest = notes(None).digest;

        let first = waits(desk.ask_in_chat(ask("first", notes(None), ALICE)));
        let second = waits(desk.ask_in_chat(ask("second", notes(None), ALICE)));
        assert_eq!(chats(&desk), ["first"], "one question for both");
        let elsewhere = waits(desk.ask_in_chat(ask("elsewhere", notes(Some("/work/shop")), ALICE)));
        assert_eq!(chats(&desk), ["first", "elsewhere"], "for one project it is another install");

        // The window that was pressed last has the question.
        desk.ask((one, ALICE), &open, notes(None), "in the one");
        assert_eq!((chats(&desk), windows(&desk)), (vec!["elsewhere"], vec![(one, "in the one")]));
        desk.ask((other, ALICE), &open, notes(None), "in the other");
        assert_eq!(windows(&desk), [(other, "in the other")]);
        let third = waits(desk.ask_in_chat(ask("third", notes(None), ALICE)));
        assert_eq!((chats(&desk), windows(&desk).len()), (vec!["elsewhere"], 1), "a window asks it already");

        assert!(desk.agree((other, ALICE), &Sha256Digest::hash_bytes(b"changed since")).is_none());
        assert!(desk.agree((one, ALICE), &digest).is_none(), "that window was asked nothing any more");
        let (of, answer) = desk.agree((other, ALICE), &digest).unwrap();
        assert_eq!((of, windows(&desk).len()), ("in the other", 0));
        assert!([&first, &second, &third].iter().all(|install| install.end().is_none()));
        answer.installed();
        assert!([&first, &second, &third].iter().all(|install| install.end() == Some(InstallEnd::Installed)));
        assert_eq!(elsewhere.end(), None);
        desk.decline("elsewhere");
        assert_eq!((elsewhere.end(), chats(&desk).len()), (Some(InstallEnd::Dropped), 0));

        // What was lost on the way, dismissed or asked in a window that closed since is an answer as well.
        let lost = waits(desk.ask_in_chat(ask("lost", notes(None), ALICE)));
        drop(desk.confirm("lost", ALICE).unwrap());
        let dismissed = waits(desk.ask_in_chat(ask("dismissed", notes(None), ALICE)));
        desk.ask((one, ALICE), &open, notes(None), "in the one");
        desk.dismiss(one);
        let closed = waits(desk.ask_in_chat(ask("closed", notes(None), ALICE)));
        desk.ask((one, ALICE), &open, notes(None), "in the one");
        desk.ask((other, ALICE), &BTreeSet::from([other]), notes(Some("/work/shop")), "in the other");
        assert_eq!(windows(&desk), [(other, "in the other")]);
        assert_eq!([lost, dismissed, closed].map(|install| install.end()), [const { Some(InstallEnd::Dropped) }; 3]);
    }

    #[test]
    fn a_window_that_is_asked_about_several_answers_one_after_the_other() {
        let (one, other) = (WindowId::new(1), WindowId::new(2));
        let open = BTreeSet::from([one, other]);
        let digest = notes(None).digest;
        let mut desk = Desk::default();
        desk.ask((one, ALICE), &open, notes(None), "first");
        desk.ask((one, ALICE), &open, notes(Some("/work/shop")), "second");
        desk.ask((other, ALICE), &open, notes(Some("/work/till")), "elsewhere");
        desk.ask((one, ALICE), &open, notes(Some("/work/yard")), "third");
        assert_eq!(windows(&desk), [(one, "first"), (other, "elsewhere")]);
        assert_eq!(desk.agree((one, ALICE), &digest).unwrap().0, "first");
        assert_eq!(windows(&desk), [(one, "second"), (other, "elsewhere")]);
        // What is pressed for again waits behind the others.
        desk.ask((one, ALICE), &open, notes(Some("/work/shop")), "second again");
        assert_eq!(windows(&desk), [(other, "elsewhere"), (one, "third")]);
        desk.dismiss(one);
        assert_eq!(desk.agree((one, ALICE), &digest).unwrap().0, "second again");
        assert_eq!(windows(&desk), [(other, "elsewhere")]);
    }

    #[test]
    fn whoever_joined_hears_the_end_once_and_only_for_the_account_that_is_here() {
        let mut joined = Joined::default();
        let [lost, installed, failed, runs] = [(); 4].map(|()| InstallAnswer::<&'static str>::default());
        for (who, account, answer) in [
            ("lost", ALICE, &lost),
            ("installed", ALICE, &installed),
            ("of bob", BOB, &installed),
            ("failed", ALICE, &failed),
            ("runs", ALICE, &runs),
        ] {
            joined.join(who, account, answer.awaited());
        }
        assert_eq!(joined.ended(ALICE), [], "nothing has ended");
        installed.installed();
        failed.failed("the network");
        drop(lost);
        let ended = [
            ("lost", InstallEnd::Dropped),
            ("installed", InstallEnd::Installed),
            ("of bob", InstallEnd::Dropped),
            ("failed", InstallEnd::Failed("the network")),
        ];
        assert_eq!(joined.ended(ALICE), ended);
        assert_eq!((joined.ended(ALICE), joined.is_empty()), (Vec::new(), false), "one still waits");
        runs.installed();
        assert_eq!((joined.ended(ALICE), joined.is_empty()), (vec![("runs", InstallEnd::Installed)], true));
    }

    #[test]
    fn what_is_on_its_way_is_joined_until_it_ends_and_begun_anew_after_that() {
        let mut desk = Desk::default();
        assert!(desk.on_its_way(&notes(None), ALICE).is_none());
        let answer = InstallAnswer::default();
        desk.begin(notes(None), ALICE, &answer);
        let joined = desk.on_its_way(&notes(None), ALICE).unwrap();
        assert!(desk.on_its_way(&notes(Some("/work/shop")), ALICE).is_none());
        assert_eq!(desk.running().count(), 1);
        answer.failed("the network");
        assert_eq!(joined.end(), Some(InstallEnd::Failed("the network")), "the first word stands");
        assert!(desk.on_its_way(&notes(None), ALICE).is_none() && desk.running().next().is_none());

        let lost = InstallAnswer::default();
        desk.begin(notes(None), ALICE, &lost);
        drop(lost);
        assert!(desk.on_its_way(&notes(None), ALICE).is_none(), "nobody waits for one that cannot end any more");
    }

    #[test]
    fn a_chat_asks_the_user_only_about_what_is_neither_there_nor_on_its_way_nor_allowed_on_its_card() {
        use InstallDecision::{AsksUser, IsThere, Unpublished};
        let went = |is_running: bool, decision, allowed, runs_code| {
            let (mut desk, running) = (Desk::default(), InstallAnswer::default());
            if is_running {
                desk.begin(notes(None), ALICE, &running);
            }
            let of = ChatAsk { decision, runs_code, allowed, ..ask("asked", notes(None), ALICE) };
            let word = match desk.ask_in_chat(of) {
                ChatStep::Unpublished => "untold",
                ChatStep::Begins("allowed", _, Goes::OnItsWay(subject, _)) if subject == notes(None) => "begins",
                ChatStep::Is(Goes::WasThere(subject)) if subject == notes(None) => "was there",
                ChatStep::Is(Goes::OnItsWay(subject, _)) if subject == notes(None) => "is joined",
                ChatStep::Is(Goes::Asks(subject, _)) if subject == notes(None) => "asks",
                step => panic!("{step:?}"),
            };
            (word, chats(&desk).len())
        };
        let allowed = Some("allowed");
        for (is_running, decision, allowed, runs_code, goes) in [
            (false, AsksUser, None, false, ("asks", 1)),
            (false, AsksUser, allowed, false, ("begins", 0)),
            // Its card says nothing of code of its own.
            (false, AsksUser, allowed, true, ("asks", 1)),
            (true, AsksUser, None, false, ("is joined", 0)),
            (true, AsksUser, allowed, false, ("is joined", 0)),
            (true, IsThere, allowed, false, ("was there", 0)),
            (false, IsThere, None, true, ("was there", 0)),
            (false, Unpublished, allowed, false, ("untold", 0)),
        ] {
            let case = format!("on its way: {is_running}, {decision:?}, {allowed:?}, runs code: {runs_code}");
            assert_eq!(went(is_running, decision, allowed, runs_code), goes, "{case}");
        }

        // What the user allows on its card answers whoever was asked about the same before.
        let mut desk = Desk::default();
        let first = waits(desk.ask_in_chat(ask("first", notes(None), ALICE)));
        let allowed = ChatAsk { allowed, ..ask("second", notes(None), ALICE) };
        let ChatStep::Begins(_, answer, Goes::OnItsWay(_, second)) = desk.ask_in_chat(allowed) else { panic!() };
        assert!(chats(&desk).is_empty() && first.end().is_none());
        answer.installed();
        assert_eq!([first, second].map(|install| install.end()), [const { Some(InstallEnd::Installed) }; 2]);
    }

    #[test]
    fn an_install_is_answered_by_and_told_to_the_account_it_is_for_and_ends_with_it() {
        let (window, digest) = (WindowId::new(1), notes(None).digest);
        let open = BTreeSet::from([window]);
        let [alice, bob] = ["acct_alice", "acct_bob"].map(|id| Some(AccountId::new(id).unwrap()));
        let mut desk = Desk::default();
        desk.account_changed(ALICE, None, alice.clone());
        let hers = waits(desk.ask_in_chat(ask("hers", notes(None), ALICE)));
        assert!(desk.confirm("hers", BOB).is_none() && desk.confirm("another", ALICE).is_none());
        desk.ask((window, ALICE), &open, notes(None), "in her window");
        assert!(desk.agree((window, BOB), &digest).is_none());
        let running = InstallAnswer::default();
        desk.begin(notes(Some("/work/shop")), ALICE, &running);
        assert!(desk.is_here(ALICE) && !desk.is_here(BOB));
        desk.account_changed(ALICE, None, alice.clone());
        assert_eq!((windows(&desk).len(), desk.running().count(), hers.end()), (1, 1, None), "nobody else came");

        // Somebody else signs in.
        desk.account_changed(BOB, alice.clone(), bob.clone());
        assert_eq!(hers.end(), Some(InstallEnd::Dropped));
        assert!(windows(&desk).is_empty() && desk.running().next().is_none());
        assert!(!desk.is_here(ALICE) && !desk.has_ended_notice(), "it is not his to know");
        let his = waits(desk.ask_in_chat(ask("his", notes(None), BOB)));
        assert!(desk.on_its_way(&notes(Some("/work/shop")), BOB).is_none() && his.end().is_none());

        // In the place of the one that was here, as after a clear: what it asked ends with that, whom it knew does not.
        let mut next = Desk::default();
        next.follow(&mut desk);
        drop(desk);
        assert_eq!((his.end(), next.is_here(ALICE), next.is_here(BOB)), (Some(InstallEnd::Dropped), false, true));
        next.account_changed(AccountEpoch::new(3), bob, alice);
        assert!(next.has_ended_notice() && next.take_ended_notice());
        assert!(!next.take_ended_notice(), "she is told once");
    }
}
