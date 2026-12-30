//! From when the engines that run work by the user's own configuration as it is stored now. They read a copy of it
//! ([`crate::project_user_engine_config`]) and load that again when asked to: what is stored counts for them neither
//! by being saved nor by being copied.

/// What handing the stored configuration to the engines that run came to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HandOver {
    /// None runs. The next one is handed it as it starts.
    NoneRuns,
    /// Their copy says the same already.
    Same,
    Changed,
    /// The copy could not be written, or other connectors were written since whose names nobody has settled: they have
    /// the one before.
    Failed,
}

/// From when what is stored counts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum InEffect {
    #[default]
    Now,
    /// Once nothing runs in the engines: they load it then.
    OnceIdle,
    /// With the next message: the engine that runs could not load it, and another takes its place then.
    NextMessage,
    /// With the next start: the engines that run could not be handed it.
    NextStart,
}

/// How the engines that run stand to the configuration that is stored.
#[derive(Debug, Default)]
pub struct ConfigurationUse(Standing);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Standing {
    #[default]
    Loaded,
    /// They were asked to load it, as the change of this number.
    Asked(u64),
    /// One of them was asked for this change and could not load it.
    NotLoaded(u64),
    NotHanded,
}

impl ConfigurationUse {
    /// Takes what a hand-over came to. Returns whether the engines have to load again for it, which
    /// [`Self::asked`] hears.
    pub fn handed(&mut self, came_to: HandOver) -> bool {
        match (came_to, self.0) {
            (HandOver::NoneRuns, _) => self.0 = Standing::Loaded,
            (HandOver::Failed, _) => self.0 = Standing::NotHanded,
            (HandOver::Same, Standing::Loaded | Standing::Asked(_) | Standing::NotLoaded(_)) => {}
            // A copy whose write failed may be there all the same, and nobody was asked to load that.
            (HandOver::Changed, _) | (HandOver::Same, Standing::NotHanded) => return true,
        }
        false
    }

    /// The engines were asked to load it as `change`; `None` when none runs any more.
    pub fn asked(&mut self, change: Option<u64>) {
        self.0 = change.map_or(Standing::Loaded, Standing::Asked);
    }

    /// Every engine that runs works by what there was with `change`. Returns whether that is news here.
    pub fn loaded(&mut self, change: u64) -> bool {
        let is_news = matches!(self.0, Standing::Asked(wanted) | Standing::NotLoaded(wanted) if wanted <= change);
        if is_news {
            self.0 = Standing::Loaded;
        }
        is_news
    }

    /// An engine that runs could not load what there was with `change`. Returns whether that is news here.
    pub fn not_loaded(&mut self, change: u64) -> bool {
        let is_news = matches!(self.0, Standing::Asked(wanted) if wanted <= change);
        if is_news {
            self.0 = Standing::NotLoaded(change);
        }
        is_news
    }

    pub const fn in_effect(&self) -> InEffect {
        match self.0 {
            Standing::Loaded => InEffect::Now,
            Standing::Asked(_) => InEffect::OnceIdle,
            Standing::NotLoaded(_) => InEffect::NextMessage,
            Standing::NotHanded => InEffect::NextStart,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_changed_counts_once_the_last_change_was_loaded() {
        let mut configuration = ConfigurationUse::default();
        assert!(!configuration.handed(HandOver::Same), "nobody has to load what they have");
        assert!(configuration.handed(HandOver::Changed));
        configuration.asked(Some(3));
        assert!(!configuration.handed(HandOver::Same), "they were asked already");
        assert_eq!(configuration.in_effect(), InEffect::OnceIdle);
        assert!(configuration.handed(HandOver::Changed));
        configuration.asked(Some(4));
        assert!(!configuration.loaded(3));
        assert_eq!(configuration.in_effect(), InEffect::OnceIdle);
        assert!(configuration.loaded(5));
        assert!(!configuration.loaded(5));
        assert_eq!(configuration.in_effect(), InEffect::Now);
    }

    #[test]
    fn what_could_not_be_handed_over_is_loaded_once_it_was() {
        let mut configuration = ConfigurationUse::default();
        assert!(!configuration.handed(HandOver::Failed));
        assert!(!configuration.loaded(9));
        assert_eq!(configuration.in_effect(), InEffect::NextStart);
        assert!(configuration.handed(HandOver::Same), "it was written after all");
        configuration.asked(Some(1));
        assert_eq!(configuration.in_effect(), InEffect::OnceIdle);
    }

    #[test]
    fn what_an_engine_could_not_load_waits_for_the_one_that_takes_its_place() {
        let mut configuration = ConfigurationUse::default();
        assert!(!configuration.not_loaded(1), "it was asked for nothing of the user");
        assert!(configuration.handed(HandOver::Changed));
        configuration.asked(Some(3));
        assert!(!configuration.not_loaded(2), "that was before");
        assert!(configuration.not_loaded(3));
        assert_eq!(configuration.in_effect(), InEffect::NextMessage);
        assert!(!configuration.handed(HandOver::Same) && !configuration.loaded(2));
        assert_eq!(configuration.in_effect(), InEffect::NextMessage);
        assert!(configuration.loaded(3), "the next engine began with it");
        assert_eq!(configuration.in_effect(), InEffect::Now);
    }

    #[test]
    fn without_an_engine_there_is_nothing_to_wait_for() {
        for before in [Standing::Asked(2), Standing::NotLoaded(2), Standing::NotHanded] {
            let mut configuration = ConfigurationUse(before);
            assert!(!configuration.handed(HandOver::NoneRuns));
            assert_eq!(configuration.in_effect(), InEffect::Now);
        }
        let mut configuration = ConfigurationUse::default();
        assert!(configuration.handed(HandOver::Changed));
        configuration.asked(None);
        assert_eq!(configuration.in_effect(), InEffect::Now, "it ended in between");
    }
}
