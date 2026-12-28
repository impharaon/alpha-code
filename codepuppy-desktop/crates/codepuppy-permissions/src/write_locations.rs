//! Where the tools of the user write outside of every project without a question, in the fences of one data root
//! (BR-07, BR-09 and BR-10), what installations were given there, and every place a fence ever left open.
//! `codepuppy_platform` finds out where the places are at a time, and `codepuppy_storage` keeps this.
//!
//! What runs in a fence may write a place, and so put a link in its stead. A place therefore stays bound to where
//! it was when it was first seen: one that leads elsewhere by now is closed (`planWritableLocations`).

use std::path::{Path, PathBuf};

use codepuppy_contracts::entities::CanonicalDirectory;
use serde::{Deserialize, Serialize};

use crate::free_writes::OpenPlace;
use crate::installs::AllowedInstall;
use crate::protected::ProtectedRoots;
use crate::rules::PolicyPartition;

/// A place of the list as it was at one time.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FoundPlace {
    /// As the list names it.
    pub listed: OpenPlace,
    /// Where it really is.
    pub real: OpenPlace,
    /// What is not there yet and has to be made for it, by real paths.
    pub missing: Vec<String>,
}

/// The places a fence opens beside the folders of the user, by their real paths.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct FreePlaces {
    /// Those nobody is asked about, and what has to be made on the way to one.
    pub places: Vec<OpenPlace>,
    /// The caches a tool keeps where it always did.
    pub caches: Vec<CanonicalDirectory>,
}

/// What Cargo keeps in the folder `home`, where its caches lie beside what nobody is to reach through one of them.
#[derive(Clone, Debug)]
pub struct CargoHome {
    pub home: String,
    pub caches: Vec<OpenPlace>,
    /// What stays closed there.
    pub kept: Vec<OpenPlace>,
}

/// Where each place was when it was first seen, and what had to be made for it when it was last.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WriteLocations {
    places: Vec<FoundPlace>,
    /// Every real place that was ever open in a fence, or may have been: what lies there may be anybody's. It allows nothing.
    #[serde(default)]
    were_open: Vec<OpenPlace>,
    /// Those of them that are there for one engine alone, which was asked to open them.
    #[serde(default)]
    asked_for: Vec<OpenPlace>,
    /// The installations somebody allowed for good.
    #[serde(default)]
    allowed: Vec<AllowedInstall>,
    /// The folders of programs that are on no PATH of the user, where the shells of the engines find them all the same.
    #[serde(default)]
    programs: Vec<String>,
}

/// What a look at the places opens.
#[derive(Debug, Default)]
pub struct LookedAt {
    /// Of the places on record.
    known: FreePlaces,
    /// Of those that were seen for the first time.
    new: FreePlaces,
}

impl LookedAt {
    /// What is open now that all of it `is_kept` or not. Of a place that is not, nobody would know the next time where
    /// it was: it stays closed with all that has to be made on the way there, where a link would say it.
    pub fn open(self, is_kept: bool) -> FreePlaces {
        let Self { known: mut open, new } = self;
        if is_kept {
            open.places.extend(new.places);
            open.caches.extend(new.caches);
        }
        open
    }
}

impl WriteLocations {
    /// What is known where the record cannot be read: any place may have been open.
    pub fn unknown() -> Self {
        Self { were_open: vec![OpenPlace::Folder("/".to_owned())], ..Self::default() }
    }

    /// Which of the places that were `found` are open around what is `protected`, for the user whose real home is
    /// `home`. A place that was not seen before is bound to where it is now. Where nobody answered in time, each is
    /// where it was when it was first seen, and what was missing then still is.
    pub fn look(
        &mut self,
        found: Option<Vec<FoundPlace>>,
        cargo: &CargoHome,
        protected: &ProtectedRoots,
        home: &str,
    ) -> LookedAt {
        let found = found.unwrap_or_else(|| self.places.clone());
        let in_cargo = found.iter().filter(|place| place.listed.path().starts_with(&format!("{}/", cargo.home)));
        let in_cargo = in_cargo.filter(|place| !cargo.caches.contains(&place.listed)).map(|place| &place.real);
        let of_cargo: Vec<PathBuf> = in_cargo.map(|real| PathBuf::from(real.path())).collect();
        let leads_astray = |cache: &Path| of_cargo.iter().any(|own| own.starts_with(cache) || cache.starts_with(own));

        let mut looked = LookedAt::default();
        for place in found {
            let is_cache = cargo.caches.contains(&place.listed);
            let is_closed =
                cargo.kept.contains(&place.listed) || is_cache && leads_astray(Path::new(place.real.path()));
            if is_closed || !protected.may_be_free(&place.real, home) {
                continue;
            }
            let is_known = match self.places.iter_mut().find(|known| known.listed == place.listed) {
                Some(known) if known.real != place.real => continue,
                Some(known) => {
                    known.missing.clone_from(&place.missing);
                    true
                }
                None => {
                    self.places.push(place.clone());
                    false
                }
            };
            for made in place.missing.into_iter().map(OpenPlace::File) {
                // What was there the last time is as new as a place nobody has seen.
                let open = if is_known && self.were_open.contains(&made) { &mut looked.known } else { &mut looked.new };
                self.let_write(std::slice::from_ref(&made));
                open.places.push(made);
            }
            self.let_write(std::slice::from_ref(&place.real));
            let open = if is_known { &mut looked.known } else { &mut looked.new };
            if is_cache {
                open.caches.extend(CanonicalDirectory::new(place.real.path().to_owned()));
            } else {
                open.places.push(place.real);
            }
        }
        looked
    }

    /// The places that were ever open in a fence.
    pub fn were_open(&self) -> &[OpenPlace] {
        &self.were_open
    }

    /// `places` are open in a fence. Those of an installation may not be where that is not kept: what is brought there
    /// would be taken for something nobody could have changed.
    pub fn let_write(&mut self, places: &[OpenPlace]) {
        self.asked_for.retain(|asked| !places.contains(asked));
        add(&mut self.were_open, places);
    }

    /// An engine is asked to open `places`. It may have done so from now on, until it says that it did not
    /// ([`Self::refused`]).
    pub fn ask_for(&mut self, places: &[OpenPlace]) {
        let new: Vec<_> = places.iter().filter(|place| !self.were_open.contains(place)).cloned().collect();
        self.let_write(places);
        add(&mut self.asked_for, &new);
    }

    /// The engine that was asked for `places` opened none of them. One that is on record for that alone is not any more.
    pub fn refused(&mut self, places: &[OpenPlace]) {
        self.were_open.retain(|open| !(places.contains(open) && self.asked_for.contains(open)));
        self.asked_for.retain(|asked| !places.contains(asked));
    }

    /// The user allows `install` for good alongside any other approved projects or prefixes.
    pub fn allow_for_good(&mut self, install: AllowedInstall) {
        if !self.allowed.contains(&install) {
            self.allowed.push(install);
        }
    }

    /// Whether what is asked about now is what was allowed for good in its workspace, and goes where its card said.
    pub fn is_allowed_for_good(&self, now: &AllowedInstall) -> bool {
        self.allowed.iter().any(|known| known.covers(now))
    }

    /// Removes allowed installs in `partitions` belonging to the revoked shell rule `resource`.
    pub fn take_back_install(&mut self, partitions: &[PolicyPartition], resource: &str) -> bool {
        let before = self.allowed.len();
        self.allowed.retain(|known| !(known.belongs_to(partitions) && known.matches_revoked_shell(resource)));
        self.allowed.len() != before
    }

    /// Removes every allowed install in `partitions` (used when rules are reset/cleared).
    pub fn clear_installs(&mut self, partitions: &[PolicyPartition]) -> bool {
        let before = self.allowed.len();
        self.allowed.retain(|known| !known.belongs_to(partitions));
        self.allowed.len() != before
    }

    /// The folders in which the shells of the engines find programs that are on no PATH of the user.
    pub fn programs(&self) -> &[String] {
        &self.programs
    }

    /// They find the programs of `folder` too, also those of the engines to come.
    pub fn find_programs_in(&mut self, folder: String) {
        add(&mut self.programs, &[folder]);
    }
}

/// Adds those of `more` to `all` that are not there.
fn add<T: PartialEq + Clone>(all: &mut Vec<T>, more: &[T]) {
    for one in more {
        if !all.contains(one) {
            all.push(one.clone());
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn file(path: &str) -> OpenPlace {
        OpenPlace::File(path.into())
    }

    fn folder(path: &str) -> OpenPlace {
        OpenPlace::Folder(path.into())
    }

    fn found(listed: OpenPlace, real: OpenPlace, missing: &[&str]) -> FoundPlace {
        FoundPlace { listed, real, missing: missing.iter().map(|path| (*path).to_owned()).collect() }
    }

    fn cargo() -> CargoHome {
        CargoHome {
            home: "/u/.cargo".into(),
            caches: vec![folder("/u/.cargo/registry"), file("/u/.cargo/.global-cache")],
            kept: vec![file("/u/.cargo/credentials.toml")],
        }
    }

    /// What is open of `seen`, and of what comes to be missing for it.
    fn open(known: &mut WriteLocations, seen: Option<Vec<FoundPlace>>, is_kept: bool) -> Vec<String> {
        let protected = ProtectedRoots::new(vec![CanonicalDirectory::new("/u/data").unwrap()]);
        let FreePlaces { places, caches } = known.look(seen, &cargo(), &protected, "/u").open(is_kept);
        let caches = caches.iter().map(|cache| format!("cache {}", cache.as_str()));
        places.iter().map(|place| place.path().to_owned()).chain(caches).collect()
    }

    /// BR-07 to BR-10: a case for each reason a place is closed, beside the same one that is open.
    #[test]
    fn a_place_is_open_unless_it_leads_to_what_is_protected() {
        let credentials = || found(file("/u/.cargo/credentials.toml"), file("/u/.cargo/credentials.toml"), &[]);
        for (seen, is_open) in [
            (vec![found(file("/u/.npmrc"), file("/u/dotfiles/npmrc"), &[])], &["/u/dotfiles/npmrc"][..]),
            // What a tool has to make on the way there opens with it.
            (vec![found(folder("/u/go/bin"), folder("/u/go/bin"), &["/u/go"])], &["/u/go", "/u/go/bin"]),
            // It leads to the home, into a data root or to what holds one.
            (vec![found(folder("/u/go/bin"), folder("/u"), &[])], &[]),
            (vec![found(folder("/u/go/bin"), folder("/u/data/x"), &[])], &[]),
            (vec![found(folder("/u/go/bin"), folder("/"), &[])], &[]),
            // What Cargo signs in with, and a cache that is no other file than that or holds it.
            (vec![credentials()], &[]),
            (vec![found(folder("/u/.cargo/registry"), folder("/disk/registry"), &[])], &["cache /disk/registry"]),
            (vec![credentials(), found(file("/u/.cargo/.global-cache"), file("/u/.cargo/credentials.toml"), &[])], &[]),
            (vec![credentials(), found(folder("/u/.cargo/registry"), folder("/u/.cargo"), &[])], &[]),
        ] {
            assert_eq!(open(&mut WriteLocations::default(), Some(seen.clone()), true), is_open, "{seen:?}");
        }
    }

    /// What runs in a fence can put a link where a place was: the place stays closed until it is where it was.
    #[test]
    fn a_place_stays_bound_to_where_it_was_first_seen() {
        let at = |real: &str, missing: &[&str]| Some(vec![found(file("/u/.npmrc"), file(real), missing)]);
        let mut known = WriteLocations::default();
        assert!(open(&mut known, None, true).is_empty(), "nobody has seen it");
        assert_eq!(open(&mut known, at("/u/.npmrc", &["/u/new"]), true), ["/u/new", "/u/.npmrc"]);
        let first = known.clone();
        assert!(open(&mut known, at("/u/.ssh/config", &[]), true).is_empty());
        assert_eq!(known, first, "nothing of where it leads now is kept");
        // A drive that does not answer says nothing against it.
        assert_eq!(open(&mut known, None, true), ["/u/new", "/u/.npmrc"]);
        assert_eq!(open(&mut known, at("/u/.npmrc", &[]), true), ["/u/.npmrc"]);
        assert_eq!(open(&mut known, None, true), ["/u/.npmrc"], "what was missing is there");
    }

    #[test]
    fn a_new_place_opens_only_when_it_is_kept_where_it_was() {
        let (npm, git) = (|| found(file("/u/.npmrc"), file("/u/.npmrc"), &[]), file("/u/.gitconfig"));
        let mut known = WriteLocations::default();
        open(&mut known, Some(vec![npm()]), true);
        let both = Some(vec![npm(), found(git.clone(), git, &[])]);
        assert_eq!(open(&mut known.clone(), both.clone(), false), ["/u/.npmrc"]);
        assert_eq!(open(&mut known, both, true), ["/u/.npmrc", "/u/.gitconfig"]);
    }

    /// What runs in the fence would say where it is: a link laid on the way there is where it is first seen the next time.
    #[test]
    fn nothing_is_made_on_the_way_to_a_place_that_is_not_kept() {
        let at = |path: &str, missing: &str| found(folder(path), folder(path), &[missing]);
        let (bin, lib) = (|| at("/u/.local/bin", "/u/.local"), || at("/u/.local/lib", "/u/.local"));
        let go = || at("/u/go/bin", "/u/go");
        let mut known = WriteLocations::default();
        assert!(open(&mut known.clone(), Some(vec![go()]), false).is_empty());
        open(&mut known, Some(vec![bin()]), true);
        // For one that is on record it is, also where one needs it that is not.
        let more = Some(vec![bin(), lib(), go()]);
        assert_eq!(open(&mut known.clone(), more.clone(), false), ["/u/.local", "/u/.local/bin"]);
        let all = ["/u/.local", "/u/.local/bin", "/u/.local", "/u/.local/lib", "/u/go", "/u/go/bin"];
        assert_eq!(open(&mut known, more, true), all);
    }

    /// The document as it lies in the data roots.
    #[test]
    fn what_is_kept_reads_back() {
        let written = r#"{"places":[{"listed":{"file":"/u/.npmrc"},"real":{"file":"/u/npmrc"},"missing":["/u/x"]}],
            "were_open":[{"file":"/u/x"},{"file":"/u/npmrc"}]}"#;
        let mut known: WriteLocations = serde_json::from_str(written).unwrap();
        assert_eq!(open(&mut known, None, true), ["/u/x", "/u/npmrc"]);
        assert!(known.programs().is_empty());
        for _ in 0..2 {
            known.let_write(&[folder("/u/npm")]);
            known.find_programs_in("/u/npm/bin".into());
        }
        let known: WriteLocations = serde_json::from_slice(&serde_json::to_vec(&known).unwrap()).unwrap();
        assert_eq!(known.were_open(), [file("/u/x"), file("/u/npmrc"), folder("/u/npm")]);
        assert_eq!(known.programs(), ["/u/npm/bin"]);
    }

    /// AC-14: what was open once was open, also when it is closed or gone by now, and what had to be made for it was too.
    #[test]
    fn every_place_that_was_open_stays_on_record() {
        let at = |real: &str, missing: &[&str]| Some(vec![found(folder("/u/go/bin"), folder(real), missing)]);
        let mut known = WriteLocations::default();
        open(&mut known, at("/u/go/bin", &["/u/go"]), true);
        assert!(open(&mut known, at("/u/elsewhere", &[]), true).is_empty());
        open(&mut known, at("/u/go/bin", &[]), true);
        open(&mut known, Some(vec![found(folder("/u/.cargo/registry"), folder("/disk/registry"), &[])]), true);
        assert_eq!(known.were_open(), [file("/u/go"), folder("/u/go/bin"), folder("/disk/registry")]);
        // Its folder went, and could not be put on record as one that is made again.
        let mut other = WriteLocations::default();
        open(&mut other, at("/u/go/bin", &[]), true);
        assert_eq!(open(&mut other.clone(), at("/u/go/bin", &["/u/go"]), false), ["/u/go/bin"]);
        assert_eq!(open(&mut other, at("/u/go/bin", &["/u/go"]), true), ["/u/go/bin", "/u/go"]);
        assert_eq!(WriteLocations::unknown().were_open(), [folder("/")]);
    }

    /// AC-14. An engine that opened nothing leaves nothing behind but what others opened, or may have.
    #[test]
    fn what_an_engine_did_not_open_is_on_record_only_where_it_was_open_otherwise() {
        type Step = fn(&mut WriteLocations, &[OpenPlace]);
        let [ask, refuse, open]: [Step; 3] =
            [WriteLocations::ask_for, WriteLocations::refused, |known, places| known.let_write(places)];
        for (what, steps, is_known) in [
            ("asked, and nobody has heard", &[ask][..], true),
            ("refused", &[ask, refuse], false),
            ("refused and asked again", &[ask, refuse, ask], true),
            ("open before", &[open, ask, refuse], true),
            ("open since", &[ask, open, refuse], true),
            ("another was asked before", &[ask, ask, refuse], true),
        ] {
            let mut known = WriteLocations::default();
            known.let_write(&[folder("/u/other")]);
            for step in steps {
                step(&mut known, &[folder("/u/x"), folder("/u/other")]);
                known = serde_json::from_slice(&serde_json::to_vec(&known).unwrap()).unwrap();
            }
            let all = [folder("/u/other"), folder("/u/x")];
            assert_eq!(known.were_open(), &all[..if is_known { 2 } else { 1 }], "{what}");
        }
    }
}
