//! The connectors the user wrote into the configuration themselves, beside those of the packages: which of them are on,
//! and what the engine that runs says of each. The user agreed to one by writing it, and what it is set to is theirs:
//! nothing but the engine says how it is.

use std::collections::BTreeMap;

use codepuppy_contracts::entities::EngineGeneration;
use codepuppy_contracts::primitives::Sha256Digest;

use crate::standing::{Seen, Standing, Works};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WrittenConnectors {
    /// Those that are on, by name, each with all that is written of it.
    on: BTreeMap<String, Sha256Digest>,
    seen: BTreeMap<String, Seen>,
}

impl WrittenConnectors {
    /// `on` are those that are on from now. What was heard of one that went, or that is written otherwise by now, says
    /// nothing of it any more. Returns whether it is about others than before.
    pub fn now_on(&mut self, on: BTreeMap<String, Sha256Digest>) -> bool {
        self.seen.retain(|name, seen| on.get(name) == Some(&seen.revision));
        std::mem::replace(&mut self.on, on) != self.on
    }

    /// Those that are on, by name, each with all that is written of it.
    pub const fn on(&self) -> &BTreeMap<String, Sha256Digest> {
        &self.on
    }

    /// Keeps what an engine `seen` says of the one called `name`. Returns whether that is news.
    pub fn hear(&mut self, name: &str, seen: Seen, present: Option<EngineGeneration>) -> bool {
        self.on.get(name) == Some(&seen.revision)
            && seen.takes_over(self.seen.get(name), present)
            && self.seen.insert(name.to_owned(), seen) != Some(seen)
    }

    /// How each that is on works, with the engine `present` running. One it says nothing of is as far as that engine has
    /// `read` the configuration as it is now.
    pub fn works(&self, present: Option<EngineGeneration>, read: Works) -> BTreeMap<String, Works> {
        let works = |(name, revision): (&String, &Sha256Digest)| {
            let said = self.seen.get(name).map(|seen| seen.now(present, revision));
            (name.clone(), said.filter(|said| *said != Works::Unseen).unwrap_or(read))
        };
        self.on.iter().map(works).collect()
    }
}

impl Standing {
    /// How something stands that the user wrote into the configuration themselves.
    pub const fn of_written(is_on: bool, works: Works) -> Self {
        Self { is_on, allowed: Ok(()), waits: None, is_signed_in: false, works }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::standing::{ConnectorWait, PackageRuntimeState as State};

    fn written(text: &str) -> Sha256Digest {
        Sha256Digest::hash_bytes(text.as_bytes())
    }

    fn on(connectors: &[(&str, &str)]) -> BTreeMap<String, Sha256Digest> {
        connectors.iter().map(|(name, text)| ((*name).to_owned(), written(text))).collect()
    }

    fn of(works: &[(&str, Works)]) -> BTreeMap<String, Works> {
        works.iter().map(|(name, works)| ((*name).to_owned(), *works)).collect()
    }

    #[test]
    fn what_an_engine_says_counts_for_the_connector_as_it_was_written_then() {
        let engine = Some(EngineGeneration::new(2));
        let mut own = WrittenConnectors::default();
        assert!(own.now_on(on(&[("docs", "one"), ("search", "one")])));
        assert!(!own.now_on(on(&[("docs", "one"), ("search", "one")])), "nothing else is written");
        let seen = |text: &str, works| Seen { by: engine, revision: written(text), works };
        assert!(own.hear("docs", seen("one", Works::Yes), engine));
        assert!(!own.hear("docs", seen("one", Works::Yes), engine), "it said so before");
        assert!(own.hear("search", seen("one", Works::NeedsSignIn), engine));
        let read = Works::Unseen;
        assert_eq!(own.works(engine, read), of(&[("docs", Works::Yes), ("search", Works::NeedsSignIn)]));
        assert_eq!(own.works(None, read), of(&[("docs", read), ("search", read)]), "nobody runs that says so");

        // An answer about what stood there before, one about a connector that is off by now, and one that is there no more.
        assert!(own.now_on(on(&[("docs", "two")])));
        assert_eq!(own.works(engine, Works::Loading), of(&[("docs", Works::Loading)]));
        assert!(!own.hear("docs", seen("one", Works::Failed(None)), engine));
        assert!(!own.hear("search", seen("one", Works::Yes), engine));
        assert!(own.now_on(on(&[("docs", "two"), ("search", "one")])));
        assert_eq!(own.works(engine, read), of(&[("docs", read), ("search", read)]), "it begins anew as well");
    }

    #[test]
    fn a_connector_nobody_changed_works_on_while_the_engine_reads_the_configuration() {
        let engine = Some(EngineGeneration::new(1));
        let mut own = WrittenConnectors::default();
        own.now_on(on(&[("docs", "one")]));
        assert!(own.hear("docs", Seen { by: engine, revision: written("one"), works: Works::Yes }, engine));
        own.now_on(on(&[("docs", "one"), ("search", "one")]));
        for read in [Works::Loading, Works::NotLoaded] {
            assert_eq!(own.works(engine, read), of(&[("docs", Works::Yes), ("search", read)]));
        }
    }

    #[test]
    fn it_has_the_words_of_a_package_and_waits_for_nobodys_consent() {
        for (is_on, works, state) in [
            (true, Works::Unseen, State::Active),
            (true, Works::Yes, State::Works),
            (true, Works::Loading, State::PendingReload),
            (true, Works::NotLoaded, State::NotLoaded),
            (true, Works::NeedsSignIn, State::NeedsAuth(ConnectorWait::SignIn)),
            (true, Works::Failed(None), State::Failed),
            (false, Works::Failed(None), State::Disabled),
        ] {
            assert_eq!(Standing::of_written(is_on, works).state(), state, "{works:?}");
        }
    }
}
