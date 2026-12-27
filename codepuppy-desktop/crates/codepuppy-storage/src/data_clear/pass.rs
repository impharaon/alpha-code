//! One pass over what a clear ends and removes: what goes at which level, in which order, who has to have ended
//! before, and what is left over.
//!
//! [`ClearPass`] does nothing itself. Whoever carries it out does [`ClearPass::step`], says with
//! [`ClearPass::report`] how that went, and asks again until there is no step any more.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use codepuppy_workspace::ClearLevel;

use super::{CLEAR_WITHIN, ClearLeftBehind, ClearWriterKind};
use crate::data_wipe::{DataWipeError, WipeReport};

/// What a pass has done next. Whatever waits does so until [`ClearPass::until`] at the latest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PassStep {
    /// End the sign-in to a connector that waits for the user. Answered by [`PassFact::SignIns`].
    EndSignIns,
    /// Wait until nobody writes to the data root, and let everybody go on.
    WaitForWrites,
    /// Have the engine forget what the connectors signed in with. Answered by [`PassFact::SignedOut`].
    SignOutOfConnectors,
    /// Wait until nobody writes to the data root, and let nobody in until the pass is over.
    ShutWrites,
    /// [`Self::EndSignIns`] once more. When one was asked for since the first, the pass begins again.
    LookForSignIns,
    /// End every writer of the level. Answered by [`PassFact::Writing`].
    StopWriters,
    /// Take the authorization for as long as the pass lasts. It is gone when somebody else removes in its place.
    TakeLeave,
    ForgetAccount,
    /// Forget what the sign-in of the account announced.
    ForgetDiscovery,
    /// Let go of the ledger of the packages, which is a file of the data root.
    CloseLedger,
    /// Whether the directory at the path of the data root is the one this application owns.
    CheckRoot,
    /// Forget every destination the user allowed, also those for this run only.
    EndGrants,
    /// Take the jobs that start the application back from the system.
    ClearWakes,
    ForgetWallets,
    ForgetConnectorKeys,
    /// Remove everything inside the data root. Answered by [`PassFact::Removed`].
    RemoveFiles,
    /// Forget what this process keeps in memory of the files that went.
    ForgetKept,
    /// Read again what the windows show.
    ReadAgain,
}

impl PassStep {
    /// Whether something the user had may be gone once this began.
    const fn removes(self) -> bool {
        match self {
            SignOutOfConnectors | ForgetAccount | ForgetDiscovery | CloseLedger | EndGrants | ClearWakes
            | ForgetWallets | ForgetConnectorKeys | RemoveFiles | ForgetKept => true,
            EndSignIns | WaitForWrites | ShutWrites | LookForSignIns | StopWriters | TakeLeave | CheckRoot
            | ReadAgain => false,
        }
    }
}

use PassStep::{
    CheckRoot, ClearWakes, CloseLedger, EndGrants, EndSignIns, ForgetAccount, ForgetConnectorKeys, ForgetDiscovery,
    ForgetKept, ForgetWallets, LookForSignIns, ReadAgain, RemoveFiles, ShutWrites, SignOutOfConnectors, StopWriters,
    TakeLeave, WaitForWrites,
};

/// The root is looked at right before the first thing goes: the logins are files in it as well, so one that is
/// another keeps those too. The document of the allowed destinations is written as they are forgotten, and the wallets are found by a list
/// in the data root: both go before its files do.
const DATA: &[PassStep] = &[
    ShutWrites,
    StopWriters,
    TakeLeave,
    CheckRoot,
    ForgetAccount,
    ForgetDiscovery,
    CloseLedger,
    EndGrants,
    ClearWakes,
    ForgetWallets,
    RemoveFiles,
    ForgetKept,
    ReadAgain,
];

/// Only the engine can sign the connectors out, so it runs once more while the others may write, and is ended
/// after it.
const CREDENTIALS: &[PassStep] = &[
    CheckRoot,
    EndSignIns,
    WaitForWrites,
    SignOutOfConnectors,
    StopWriters,
    EndSignIns,
    ShutWrites,
    LookForSignIns,
    StopWriters,
    TakeLeave,
    CheckRoot,
    ForgetAccount,
    ForgetConnectorKeys,
    ForgetWallets,
    ReadAgain,
];

/// How a step went.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PassFact {
    /// Whether it was done, for every step that has no answer of its own.
    Went(bool),
    /// The number of the last sign-in to a connector. Each one that begins and each one that is ended counts.
    SignIns(u64),
    /// Whether the connectors are signed out; `None` when no engine ever kept a sign-in.
    SignedOut(Option<bool>),
    /// Who still writes.
    Writing(BTreeSet<ClearWriterKind>),
    Removed(Result<WipeReport, DataWipeError>),
}

/// How a pass ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PassEnd {
    /// Nothing was removed: these still wrote, or, when there is none, somebody else has the authorization.
    Kept(BTreeSet<ClearWriterKind>),
    /// Nothing of the directory at the path of the data root was removed: it is another one.
    ForeignRoot,
    /// Everything went but this.
    Removed(ClearLeftBehind),
}

/// Where a pass is.
#[derive(Clone, Debug)]
pub struct ClearPass {
    level: ClearLevel,
    again: bool,
    /// Something was removed, by this pass or one before it, or may have been. Whoever began the pass knows it too,
    /// also when the thread that carried it out is gone.
    removed: Arc<AtomicBool>,
    until: Instant,
    steps: &'static [PassStep],
    at: usize,
    first_sign_in: Option<u64>,
    /// When it stops beginning again for the sign-ins that are asked for meanwhile.
    gives_up: Option<Instant>,
    is_signed_out: Option<bool>,
    /// Everything of the level that no step has said is gone.
    left: ClearLeftBehind,
    end: Option<PassEnd>,
}

impl ClearPass {
    /// A pass whose waits end at `until`. It is made `again` when one before it removed something already.
    pub(super) fn new(level: ClearLevel, again: bool, until: Instant) -> Self {
        let is_data = matches!(level, ClearLevel::Data);
        Self {
            level,
            again,
            removed: Arc::new(AtomicBool::new(again)),
            until,
            steps: if is_data { DATA } else { CREDENTIALS },
            at: 0,
            first_sign_in: None,
            gives_up: None,
            is_signed_out: None,
            left: ClearLeftBehind { data: is_data, credentials: true, connectors: true, wallet: true, wakes: is_data },
            end: None,
        }
    }

    /// The pass after one that was lost, `again` when that one removed something, for a thread that waits for
    /// nothing: no engine is started for it, so the connectors stay signed in.
    pub(super) fn after_a_lost_one(level: ClearLevel, again: bool, now: Instant) -> Self {
        let mut pass = Self::new(level, again, now);
        pass.at = pass.place_of(ShutWrites);
        pass.is_signed_out = (level == ClearLevel::Credentials).then_some(false);
        pass
    }

    fn place_of(&self, step: PassStep) -> usize {
        self.steps.iter().position(|planned| *planned == step).unwrap_or_default()
    }

    pub const fn level(&self) -> ClearLevel {
        self.level
    }

    pub const fn until(&self) -> Instant {
        self.until
    }

    /// Whether something was removed, asked by whoever does not carry the pass out.
    pub(super) const fn removed(&self) -> &Arc<AtomicBool> {
        &self.removed
    }

    /// What is to be done now; `None` once the pass is over.
    pub fn step(&self) -> Option<PassStep> {
        let next = self.steps.get(self.at).copied();
        if next.is_some_and(PassStep::removes) {
            self.removed.store(true, Ordering::SeqCst);
        }
        next
    }

    /// `fact` came of [`Self::step`], at `now`. An answer that does not fit the step counts as "not done".
    pub fn report(&mut self, fact: PassFact, now: Instant) {
        let Some(step) = self.step() else { return };
        self.at += 1;
        let went = fact == PassFact::Went(true);
        match step {
            EndSignIns => {
                self.gives_up.get_or_insert(now + CLEAR_WITHIN);
                if let (PassFact::SignIns(turn), None) = (fact, self.first_sign_in) {
                    self.first_sign_in = Some(turn);
                }
            }
            LookForSignIns => self.look_for_sign_ins(&fact, now),
            SignOutOfConnectors => {
                let PassFact::SignedOut(signed_out) = fact else { return self.is_signed_out = Some(false) };
                self.is_signed_out = signed_out;
                if signed_out.is_some() {
                    self.until = now + CLEAR_WITHIN;
                } else {
                    self.removed.store(self.again, Ordering::SeqCst);
                }
            }
            WaitForWrites | ShutWrites if !went => self.keep(BTreeSet::from([ClearWriterKind::Storage])),
            StopWriters => match fact {
                PassFact::Writing(writers) if writers.is_empty() => {}
                PassFact::Writing(writers) => self.keep(writers),
                _ => self.keep(ClearWriterKind::ended_by(self.level).collect()),
            },
            TakeLeave if !went => self.keep(BTreeSet::new()),
            CheckRoot if !went => self.over(PassEnd::ForeignRoot, false),
            ForgetAccount => self.left.credentials = !went,
            ForgetConnectorKeys => self.left.connectors = !went || self.is_signed_out == Some(false),
            ForgetWallets => self.left.wallet = !went,
            ClearWakes => self.left.wakes = !went,
            RemoveFiles => match fact {
                PassFact::Removed(Ok(report)) => {
                    (self.left.data, self.left.connectors) = (report.data_stayed, report.connectors_stayed);
                }
                PassFact::Removed(Err(DataWipeError::ForeignRoot)) => self.over(PassEnd::ForeignRoot, false),
                _ => {}
            },
            WaitForWrites | ShutWrites | TakeLeave | CheckRoot | ForgetDiscovery | CloseLedger | EndGrants
            | ForgetKept | ReadAgain => {}
        }
    }

    /// Between the first look and this one the pass itself ended two.
    fn look_for_sign_ins(&mut self, fact: &PassFact, now: Instant) {
        let PassFact::SignIns(turn) = fact else { return };
        if self.first_sign_in.is_none_or(|first| *turn <= first + 2) {
            return;
        }
        if self.gives_up.is_some_and(|gives_up| now >= gives_up) {
            self.is_signed_out = Some(false);
        } else {
            self.at = self.place_of(EndSignIns);
            self.first_sign_in = None;
        }
    }

    /// Nobody removes beside `writers`. Once the engine signed the connectors out, that is what went.
    fn keep(&mut self, writers: BTreeSet<ClearWriterKind>) {
        let end = if self.is_signed_out.is_some() { PassEnd::Removed(self.left) } else { PassEnd::Kept(writers) };
        let shows_again = self.again || self.is_signed_out.is_some();
        self.over(end, shows_again);
    }

    fn over(&mut self, end: PassEnd, shows_again: bool) {
        (self.end, self.at) = (Some(end), 0);
        self.steps = if shows_again { &[ReadAgain] } else { &[] };
    }

    /// How it ended. Whatever it did not come to is named as left over.
    pub fn end(self) -> PassEnd {
        self.end.unwrap_or(PassEnd::Removed(self.left))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOTHING: ClearLeftBehind =
        ClearLeftBehind { data: false, credentials: false, connectors: false, wallet: false, wakes: false };

    /// The answer of a step that went as it should.
    fn went(step: PassStep, turn: &mut u64) -> PassFact {
        match step {
            EndSignIns | LookForSignIns => {
                *turn += 1;
                PassFact::SignIns(*turn)
            }
            SignOutOfConnectors => PassFact::SignedOut(Some(true)),
            StopWriters => PassFact::Writing(BTreeSet::new()),
            RemoveFiles => PassFact::Removed(Ok(WipeReport::default())),
            _ => PassFact::Went(true),
        }
    }

    /// Carries `pass` out at `at`, where `other` answers what does not go as it should.
    fn carry_out(
        mut pass: ClearPass,
        at: Instant,
        mut other: impl FnMut(PassStep) -> Option<PassFact>,
    ) -> (Vec<PassStep>, PassEnd) {
        let (mut done, mut turn) = (Vec::new(), 0);
        while let Some(step) = pass.step() {
            pass.report(other(step).unwrap_or_else(|| went(step, &mut turn)), at);
            done.push(step);
        }
        (done, pass.end())
    }

    fn pass(level: ClearLevel, at: Instant) -> ClearPass {
        ClearPass::new(level, false, at + CLEAR_WITHIN)
    }

    const REMOVES: [PassStep; 9] = [
        ForgetAccount,
        ForgetDiscovery,
        CloseLedger,
        EndGrants,
        ClearWakes,
        ForgetWallets,
        ForgetConnectorKeys,
        RemoveFiles,
        ForgetKept,
    ];

    #[test]
    fn nothing_goes_before_every_writer_has_ended_and_the_leave_was_taken() {
        let at = Instant::now();
        for level in [ClearLevel::Data, ClearLevel::Credentials] {
            let (done, end) = carry_out(pass(level, at), at, |_| None);
            assert_eq!(end, PassEnd::Removed(NOTHING));
            let first = done.iter().position(|step| REMOVES.contains(step)).unwrap_or_default();
            assert!([StopWriters, TakeLeave, CheckRoot].iter().eq(&done[first - 3..first]), "{level:?} {done:?}");
            assert_eq!(done.last(), Some(&ReadAgain));

            for (refused, fact, writers) in [
                (ShutWrites, PassFact::Went(false), vec![ClearWriterKind::Storage]),
                (
                    StopWriters,
                    PassFact::Writing(BTreeSet::from([ClearWriterKind::Engine])),
                    vec![ClearWriterKind::Engine],
                ),
                (TakeLeave, PassFact::Went(false), vec![]),
            ] {
                let (done, end) = carry_out(pass(level, at), at, |step| match step {
                    SignOutOfConnectors => Some(PassFact::SignedOut(None)),
                    step => (step == refused).then(|| fact.clone()),
                });
                assert_eq!(end, PassEnd::Kept(writers.into_iter().collect()), "{level:?} {refused:?}");
                assert!(!done.iter().any(|step| REMOVES.contains(step) || *step == ReadAgain), "{done:?}");
            }
        }
        // What was drawn after an earlier pass is read again, because that one removed something.
        let retried = ClearPass::new(ClearLevel::Data, true, at);
        let (done, _) = carry_out(retried, at, |step| (step == ShutWrites).then_some(PassFact::Went(false)));
        assert_eq!(done, [ShutWrites, ReadAgain]);
    }

    /// Whoever began it knows whether the first thing went, step by step.
    #[test]
    fn a_pass_says_from_its_first_removal_on_that_something_went() {
        let at = Instant::now();
        for (level, signed_out, first) in [
            (ClearLevel::Data, None, ForgetAccount),
            (ClearLevel::Credentials, None, ForgetAccount),
            (ClearLevel::Credentials, Some(false), SignOutOfConnectors),
        ] {
            let mut pass = pass(level, at);
            let (removed, mut seen, mut turn) = (Arc::clone(pass.removed()), Vec::new(), 0);
            while let Some(step) = pass.step() {
                let signs_out = step == SignOutOfConnectors;
                pass.report(if signs_out { PassFact::SignedOut(signed_out) } else { went(step, &mut turn) }, at);
                seen.extend(removed.load(Ordering::SeqCst).then_some(step));
            }
            assert_eq!(seen.first(), Some(&first), "{level:?} {signed_out:?}");
            assert_eq!(seen.last(), Some(&ReadAgain), "it is never taken back: {seen:?}");
        }
    }

    #[test]
    fn a_data_clear_takes_what_the_data_root_lists_before_the_files() {
        let at = Instant::now();
        let (done, _) = carry_out(pass(ClearLevel::Data, at), at, |_| None);
        let place = |step| done.iter().position(|done| *done == step);
        for before in [CloseLedger, CheckRoot, EndGrants, ClearWakes, ForgetWallets] {
            assert!(place(before).is_some() && place(before) < place(RemoveFiles), "{before:?} {done:?}");
        }
        assert!(place(ForgetKept) > place(RemoveFiles) && !done.contains(&ForgetConnectorKeys));
        let (done, _) = carry_out(pass(ClearLevel::Credentials, at), at, |_| None);
        for of_data in [ForgetDiscovery, EndGrants, ClearWakes, RemoveFiles, ForgetKept] {
            assert!(!done.contains(&of_data), "a clear of the credentials leaves the rest: {done:?}");
        }
    }

    #[test]
    fn whatever_no_step_said_is_gone_is_named_as_left() {
        let at = Instant::now();
        let refused = |step, part: ClearLeftBehind| (step, PassFact::Went(false), part);
        let stayed = |data_stayed, connectors_stayed| {
            PassFact::Removed(Ok(WipeReport { removed: 1, data_stayed, connectors_stayed }))
        };
        for (level, step, fact, left) in [
            refused(ForgetAccount, ClearLeftBehind { credentials: true, ..NOTHING }),
            refused(ForgetWallets, ClearLeftBehind { wallet: true, ..NOTHING }),
            refused(ClearWakes, ClearLeftBehind { wakes: true, ..NOTHING }),
            (RemoveFiles, stayed(true, false), ClearLeftBehind { data: true, ..NOTHING }),
            (RemoveFiles, stayed(false, true), ClearLeftBehind { connectors: true, ..NOTHING }),
            (
                RemoveFiles,
                PassFact::Removed(Err(DataWipeError::UnsafeRoot)),
                ClearLeftBehind { data: true, connectors: true, ..NOTHING },
            ),
        ]
        .map(|(step, fact, left)| (ClearLevel::Data, step, fact, left))
        .into_iter()
        .chain(
            [
                refused(ForgetAccount, ClearLeftBehind { credentials: true, ..NOTHING }),
                refused(ForgetConnectorKeys, ClearLeftBehind { connectors: true, ..NOTHING }),
                refused(ForgetWallets, ClearLeftBehind { wallet: true, ..NOTHING }),
                (
                    SignOutOfConnectors,
                    PassFact::SignedOut(Some(false)),
                    ClearLeftBehind { connectors: true, ..NOTHING },
                ),
            ]
            .map(|(step, fact, left)| (ClearLevel::Credentials, step, fact, left)),
        ) {
            let (_, end) = carry_out(pass(level, at), at, |next| (next == step).then(|| fact.clone()));
            assert_eq!(end, PassEnd::Removed(left), "{level:?} {step:?}");
        }
        let not_begun = pass(ClearLevel::Credentials, at).end();
        assert_eq!(
            not_begun,
            PassEnd::Removed(ClearLeftBehind {
                data: false,
                wakes: false,
                credentials: true,
                connectors: true,
                wallet: true
            })
        );
    }

    #[test]
    fn another_directory_at_the_data_root_ends_the_pass_with_nothing_removed() {
        let at = Instant::now();
        for level in [ClearLevel::Data, ClearLevel::Credentials] {
            let mut looks = 0;
            let (done, end) = carry_out(pass(level, at), at, |step| {
                looks += usize::from(step == CheckRoot);
                // It is swapped as late as it can be seen.
                let is_swapped = step == CheckRoot && (level == ClearLevel::Data || looks == 2);
                is_swapped.then_some(PassFact::Went(false))
            });
            assert_eq!((done.last(), end), (Some(&CheckRoot), PassEnd::ForeignRoot), "{level:?}");
            assert!(!done.iter().any(|step| REMOVES.contains(step)), "{level:?} {done:?}");
        }
        let refused = |step| (step == CheckRoot).then_some(PassFact::Went(false));
        let (done, _) = carry_out(pass(ClearLevel::Credentials, at), at, refused);
        assert_eq!(done, [CheckRoot], "no engine is started for the sign-ins of another root");
        let swapped = PassFact::Removed(Err(DataWipeError::ForeignRoot));
        let (done, end) =
            carry_out(pass(ClearLevel::Data, at), at, |step| (step == RemoveFiles).then(|| swapped.clone()));
        assert_eq!((done.last(), end), (Some(&RemoveFiles), PassEnd::ForeignRoot));
    }

    /// A sign-in that is asked for while the engine signs the others out would be left behind.
    #[test]
    fn a_sign_in_asked_for_meanwhile_begins_the_pass_again_until_its_time_is_up() {
        let at = Instant::now();
        let mut asked_for = Some(PassFact::SignIns(90));
        let (done, end) = carry_out(pass(ClearLevel::Credentials, at), at, |step| {
            (step == LookForSignIns).then(|| asked_for.take()).flatten()
        });
        assert_eq!(done.iter().filter(|step| **step == SignOutOfConnectors).count(), 2);
        assert_eq!(end, PassEnd::Removed(NOTHING));

        let mut asked_all_the_time = pass(ClearLevel::Credentials, at);
        let (mut now, mut turn, mut times) = (at, 0, 0);
        while let Some(step) = asked_all_the_time.step() {
            times += usize::from(step == SignOutOfConnectors);
            now += CLEAR_WITHIN / 16;
            let fact = if step == LookForSignIns { PassFact::SignIns(turn + 9) } else { went(step, &mut turn) };
            asked_all_the_time.report(fact, now);
        }
        assert_eq!(times, 3, "seven steps each, sixteen of them in the time there is");
        assert_eq!(asked_all_the_time.end(), PassEnd::Removed(ClearLeftBehind { connectors: true, ..NOTHING }));
    }

    #[test]
    fn signing_out_gives_the_writers_their_time_again_and_counts_as_removed() {
        let at = Instant::now();
        let later = at + CLEAR_WITHIN / 2;
        for (signed_out, until, end) in [
            (None, at + CLEAR_WITHIN, PassEnd::Kept(BTreeSet::from([ClearWriterKind::Engine]))),
            (
                Some(true),
                later + CLEAR_WITHIN,
                PassEnd::Removed(ClearLeftBehind { credentials: true, connectors: true, wallet: true, ..NOTHING }),
            ),
        ] {
            let mut pass = pass(ClearLevel::Credentials, at);
            let mut turn = 0;
            while let Some(step) = pass.step().filter(|step| *step != StopWriters) {
                let signs_out = step == SignOutOfConnectors;
                pass.report(if signs_out { PassFact::SignedOut(signed_out) } else { went(step, &mut turn) }, later);
            }
            assert_eq!(pass.until(), until);
            pass.report(PassFact::Writing(BTreeSet::from([ClearWriterKind::Engine])), later);
            assert_eq!(pass.step(), signed_out.map(|_| ReadAgain));
            assert_eq!(pass.end(), end);
        }
    }

    /// What the sign-in of the account announced is kept in the data root: it is forgotten after that account and
    /// before the files go, and whoever clears the credentials keeps it.
    #[test]
    fn a_data_clear_forgets_what_the_sign_in_announced_once_and_a_credentials_clear_does_not() {
        let at = Instant::now();
        let (done, _) = carry_out(pass(ClearLevel::Data, at), at, |_| None);
        let of = |step| done.iter().filter(|done| **done == step).count();
        assert_eq!([of(ForgetAccount), of(ForgetDiscovery), of(RemoveFiles)], [1; 3], "each happens once: {done:?}");
        let place = |step| done.iter().position(|done| *done == step);
        assert!(
            place(ForgetAccount) < place(ForgetDiscovery) && place(ForgetDiscovery) < place(RemoveFiles),
            "{done:?}"
        );
        let (done, _) = carry_out(pass(ClearLevel::Credentials, at), at, |_| None);
        assert!(!done.contains(&ForgetDiscovery), "{done:?}");
    }

    /// The thread that draws starts no engine and waits for none.
    #[test]
    fn a_pass_after_a_lost_one_signs_no_connector_out_and_says_so() {
        let at = Instant::now();
        let (done, end) = carry_out(ClearPass::after_a_lost_one(ClearLevel::Credentials, true, at), at, |_| None);
        assert!(!done.contains(&SignOutOfConnectors) && done.contains(&ForgetAccount), "{done:?}");
        assert_eq!(end, PassEnd::Removed(ClearLeftBehind { connectors: true, ..NOTHING }));
        let (done, end) = carry_out(ClearPass::after_a_lost_one(ClearLevel::Data, true, at), at, |_| None);
        assert_eq!((&done[..], end), (DATA, PassEnd::Removed(NOTHING)));
    }
}
