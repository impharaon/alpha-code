//! What the engines said of the parts of the installed packages: how a connector does, and which plugins run (writer
//! `mcp-governance`).
//!
//! One engine runs a plugin in every folder it has open. That it loaded one it says for a single folder. Which it does
//! not run in some folder it says with each sign of life, for all folders and as it is now, and the host is told the same
//! list once. So these lists are kept apart from what came of the loads, each engine's its own, and asked first, as the
//! released client does (`view` of `packages/ui-mac/src/main/host-code-supervisor.ts`): a plugin that runs in one folder
//! and not in another is not called working. How its loads went counts once it has left the list.

use std::collections::{HashMap, HashSet};

use codepuppy_contracts::entities::{CanonicalDirectory, EngineGeneration};
use codepuppy_contracts::primitives::Sha256Digest;

use crate::key::PackageKey;
use crate::standing::{Seen, Works};

/// A part of an installed package: that, and the id of its entry in the definition.
pub type PartKey = (PackageKey, String);

#[derive(Debug, Default)]
pub struct Heard {
    /// What was said last of each part.
    said: HashMap<PartKey, Seen>,
    refused: HashMap<EngineGeneration, Refused>,
}

/// The plugins one engine does not run in some folder, each with what stands for its code.
#[derive(Debug, Default, PartialEq, Eq)]
struct Refused {
    /// By the list it said last.
    listed: HashMap<PartKey, Sha256Digest>,
    /// Those it was not let load since, and in which folder. It puts them on its next list.
    since: HashMap<(PartKey, CanonicalDirectory), Sha256Digest>,
}

impl Refused {
    fn holds(&self, part: &PartKey, revision: &Sha256Digest) -> bool {
        let since = self.since.iter().filter(|((refused, _), _)| refused == part).map(|(_, code)| code);
        self.listed.get(part).into_iter().chain(since).any(|code| code == revision)
    }
}

impl Heard {
    /// Takes in what an engine `said` of `part`, with the engine `present` running. Returns whether that is news.
    pub fn hear(&mut self, part: PartKey, said: Seen, present: Option<EngineGeneration>) -> bool {
        said.takes_over(self.said.get(&part), present) && self.said.insert(part, said) != Some(said)
    }

    /// The engine `by` was not let load the plugin `part` in `folder`, as it is installed at `revision`.
    pub fn kept_out(
        &mut self,
        by: EngineGeneration,
        part: PartKey,
        folder: CanonicalDirectory,
        revision: Sha256Digest,
    ) {
        self.refused.entry(by).or_default().since.insert((part, folder), revision);
    }

    /// It was let load it there. What it said with its last list stands until the next.
    pub fn let_in(&mut self, by: EngineGeneration, part: PartKey, folder: CanonicalDirectory) {
        if let Some(refused) = self.refused.get_mut(&by) {
            refused.since.remove(&(part, folder));
        }
    }

    /// The engine `by` says with a sign of life which plugins it does not run in some folder `now`, each with what
    /// stands for its code as it is installed. Returns whether that is news.
    pub fn listed(
        &mut self,
        by: EngineGeneration,
        now: HashMap<PartKey, Sha256Digest>,
        present: Option<EngineGeneration>,
    ) -> bool {
        let now = Refused { listed: now, since: HashMap::new() };
        let is_news = self.refused.remove(&by).unwrap_or_default() != now;
        if now != Refused::default() {
            self.refused.insert(by, now);
        }
        // Nobody asks any more for those whose place another engine took.
        self.refused.retain(|engine, _| present.is_none_or(|present| *engine >= present));
        is_news
    }

    /// How `part` works as it is installed at `revision`, with the engine `present` running.
    pub fn works(&self, part: &PartKey, revision: &Sha256Digest, present: Option<EngineGeneration>) -> Works {
        let refused = present.and_then(|present| self.refused.get(&present));
        if refused.is_some_and(|refused| refused.holds(part, revision)) {
            return Works::NotLoaded;
        }
        self.said.get(part).map_or(Works::Unseen, |said| said.now(present, revision))
    }

    /// Whether the service of the connector `part` wanted the user to sign in when it was heard of last. That stays so
    /// with another engine.
    pub fn wants_sign_in(&self, part: &PartKey) -> bool {
        self.said.get(part).is_some_and(|said| said.works == Works::NeedsSignIn)
    }

    /// Whether nothing was said of any part yet that runs.
    pub fn is_empty(&self) -> bool {
        self.said.is_empty()
    }

    /// Drops what was said of the parts `is_meant` picks by package and entry, which are started anew.
    pub fn forget(&mut self, is_meant: impl Fn(&PackageKey, &str) -> bool) {
        self.said.retain(|(package, entry), _| !is_meant(package, entry));
    }

    /// Drops everything about parts that are not `in_use`. One that is switched on again starts anew: another engine
    /// follows the one that runs without it.
    pub fn keep(&mut self, in_use: &HashSet<PartKey>) {
        self.said.retain(|part, _| in_use.contains(part));
        for refused in self.refused.values_mut() {
            refused.listed.retain(|part, _| in_use.contains(part));
            refused.since.retain(|(part, _), _| in_use.contains(part));
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use codepuppy_contracts::entities::{InstallScope, PackageId};

    use super::*;

    const FIRST: EngineGeneration = EngineGeneration::new(1);
    const NEXT: EngineGeneration = EngineGeneration::new(2);
    const NOW: Option<EngineGeneration> = Some(FIRST);

    fn part(name: &str) -> PartKey {
        (PackageKey { id: PackageId::new("package:kit").unwrap(), scope: InstallScope::Global }, name.to_owned())
    }

    fn folder(name: &str) -> CanonicalDirectory {
        CanonicalDirectory::new(format!("/projects/{name}")).unwrap()
    }

    fn code(name: &str) -> Sha256Digest {
        Sha256Digest::hash_bytes(name.as_bytes())
    }

    /// The code of every plugin here as it is installed.
    fn installed() -> Sha256Digest {
        code("installed")
    }

    fn list(names: &[&str]) -> HashMap<PartKey, Sha256Digest> {
        names.iter().map(|name| (part(name), installed())).collect()
    }

    /// The engine `by` loaded the plugin `name` in some folder.
    fn loaded(heard: &mut Heard, by: EngineGeneration, name: &str, present: Option<EngineGeneration>) -> bool {
        heard.hear(part(name), Seen { by: Some(by), revision: installed(), works: Works::Yes }, present)
    }

    fn works(heard: &Heard, name: &str, present: Option<EngineGeneration>) -> Works {
        heard.works(&part(name), &installed(), present)
    }

    #[test]
    fn a_plugin_an_engine_does_not_run_in_one_folder_is_not_working_though_it_loads_in_another() {
        let mut heard = Heard::default();
        assert!(heard.listed(FIRST, list(&["plugin"]), NOW));
        assert_eq!(works(&heard, "plugin", NOW), Works::NotLoaded);
        // It loads in another folder, and the engine goes on saying what it said before.
        assert!(loaded(&mut heard, FIRST, "plugin", NOW));
        assert_eq!(works(&heard, "plugin", NOW), Works::NotLoaded);
        assert!(!heard.listed(FIRST, list(&["plugin"]), NOW), "the same list is no news");
        assert_eq!(works(&heard, "plugin", NOW), Works::NotLoaded);
        // Off the list, it is as its loads went, and one that never loaded is as nobody saw it.
        assert!(heard.listed(FIRST, list(&["other"]), NOW));
        assert_eq!([works(&heard, "plugin", NOW), works(&heard, "other", NOW)], [Works::Yes, Works::NotLoaded]);
        assert!(heard.listed(FIRST, list(&[]), NOW));
        assert_eq!([works(&heard, "plugin", NOW), works(&heard, "other", NOW)], [Works::Yes, Works::Unseen]);
        assert!(!heard.listed(FIRST, list(&[]), NOW));
    }

    #[test]
    fn a_plugin_that_was_not_let_load_waits_for_its_own_folder_or_the_next_list() {
        let mut heard = Heard::default();
        loaded(&mut heard, FIRST, "plugin", NOW);
        let keep_out = |heard: &mut Heard| heard.kept_out(FIRST, part("plugin"), folder("one"), installed());
        keep_out(&mut heard);
        assert_eq!(works(&heard, "plugin", NOW), Works::NotLoaded, "before the engine says it");
        heard.let_in(FIRST, part("plugin"), folder("two"));
        loaded(&mut heard, FIRST, "plugin", NOW);
        assert_eq!(works(&heard, "plugin", NOW), Works::NotLoaded, "that was another folder");
        heard.let_in(FIRST, part("plugin"), folder("one"));
        assert_eq!(works(&heard, "plugin", NOW), Works::Yes);

        // What the engine said stands until it says something else, though it was let load it meanwhile.
        keep_out(&mut heard);
        heard.listed(FIRST, list(&["plugin"]), NOW);
        heard.let_in(FIRST, part("plugin"), folder("one"));
        assert_eq!(works(&heard, "plugin", NOW), Works::NotLoaded);
        heard.listed(FIRST, list(&[]), NOW);
        assert_eq!(works(&heard, "plugin", NOW), Works::Yes);

        keep_out(&mut heard);
        assert!(heard.listed(FIRST, list(&[]), NOW));
        assert_eq!(works(&heard, "plugin", NOW), Works::Yes, "a later list says all there is to say");
    }

    #[test]
    fn every_engine_has_a_list_of_its_own_and_the_one_that_runs_is_asked() {
        let mut heard = Heard::default();
        heard.listed(FIRST, list(&["plugin"]), NOW);
        // The next one says its list before it has taken the place of the first, and the same one for good.
        heard.listed(NEXT, list(&["other"]), NOW);
        assert_eq!([works(&heard, "plugin", NOW), works(&heard, "other", NOW)], [Works::NotLoaded, Works::Unseen]);
        let next = Some(NEXT);
        assert_eq!([works(&heard, "plugin", next), works(&heard, "other", next)], [Works::Unseen, Works::NotLoaded]);
        assert_eq!(works(&heard, "other", None), Works::Unseen, "none runs");
        // What comes late from the first says nothing any more.
        heard.listed(FIRST, list(&["plugin", "other"]), next);
        heard.listed(NEXT, list(&[]), next);
        assert_eq!([works(&heard, "plugin", next), works(&heard, "other", next)], [Works::Unseen; 2]);
        assert!(heard.refused.is_empty());
    }

    #[test]
    fn what_an_engine_does_not_run_is_said_of_the_code_that_was_installed_then() {
        let mut heard = Heard::default();
        heard.listed(FIRST, list(&["plugin"]), NOW);
        heard.kept_out(FIRST, part("other"), folder("one"), installed());
        for name in ["plugin", "other"] {
            assert_eq!(works(&heard, name, NOW), Works::NotLoaded, "{name}");
            assert_eq!(heard.works(&part(name), &code("updated"), NOW), Works::Unseen, "{name}");
        }
    }

    #[test]
    fn what_was_out_of_use_starts_anew_and_a_new_sign_in_changes_nothing_for_a_plugin_that_is_not_run() {
        let mut heard = Heard::default();
        let wants = Seen { by: NOW, revision: installed(), works: Works::NeedsSignIn };
        let fill = |heard: &mut Heard| {
            heard.hear(part("connector"), wants, NOW);
            heard.listed(FIRST, list(&["plugin"]), NOW);
            heard.kept_out(FIRST, part("other"), folder("one"), installed());
        };
        let all = ["connector", "plugin", "other"];
        let how = |heard: &Heard| all.map(|name| works(heard, name, NOW));
        fill(&mut heard);
        assert!(heard.wants_sign_in(&part("connector")) && !heard.wants_sign_in(&part("plugin")));
        heard.forget(|package, _| package == &part("connector").0);
        assert_eq!(how(&heard), [Works::Unseen, Works::NotLoaded, Works::NotLoaded]);
        assert!(heard.is_empty() && !heard.wants_sign_in(&part("connector")));

        fill(&mut heard);
        heard.keep(&all.map(part).into());
        assert_eq!(how(&heard), [Works::NeedsSignIn, Works::NotLoaded, Works::NotLoaded]);
        heard.keep(&HashSet::from([part("connector")]));
        assert_eq!(how(&heard), [Works::NeedsSignIn, Works::Unseen, Works::Unseen]);
    }
}
