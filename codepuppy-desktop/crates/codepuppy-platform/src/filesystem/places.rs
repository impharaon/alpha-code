//! Where the places the tools of the user write are: a fence knows a place by its real path alone, and one
//! that is not there yet has to be made, with the folders above it, by the tool that wants it.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use codepuppy_contracts::entities::CanonicalDirectory;
use codepuppy_permissions::free_writes::{FreeWrite, OpenPlace};

use super::looks::{Look, Looks};

/// A place of the list as it is now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FoundPlace {
    /// As the list names it.
    pub listed: OpenPlace,
    /// Where it really is.
    pub real: OpenPlace,
    /// What is not there yet and has to be made for it, by real paths.
    pub missing: Vec<String>,
}

/// A look for places that has begun.
#[derive(Clone)]
pub struct PlacesSought(Option<Arc<Look<Vec<FoundPlace>>>>);

impl PlacesSought {
    /// Looks beside the caller where the places of `list` are for the user whose home is `home`. A link that
    /// leads nowhere is no place, nor is a file where a folder is listed or the other way round.
    ///
    /// The folders `above` what a fence protects in there, which their tools write beside it, are made where
    /// there are none: nothing in the fence can make them.
    pub fn begin(home: &str, above: [String; 2], list: Vec<FreeWrite>) -> Self {
        static UNDER_WAY: Looks<Vec<FoundPlace>> = Looks(Mutex::new(BTreeMap::new()));
        Self(UNDER_WAY.begin(home, move || {
            for folder in above {
                fs::create_dir_all(folder).ok();
            }
            list.iter().flat_map(places_of).collect()
        }))
    }

    /// What was found; `None` when the drives have not said it `limit` after the look began.
    pub fn within(&self, limit: Duration) -> Option<Vec<FoundPlace>> {
        self.0.as_ref()?.wait(limit)
    }
}

fn places_of(line: &FreeWrite) -> Vec<FoundPlace> {
    match line {
        FreeWrite::Place(place) => find_place(place).into_iter().collect(),
        FreeWrite::IfThere(folder) if Path::new(folder).is_dir() => {
            find_place(&OpenPlace::Folder(folder.clone())).into_iter().collect()
        }
        FreeWrite::IfThere(_) => Vec::new(),
        FreeWrite::EachVersion { versions, holds } => {
            let each = fs::read_dir(versions).into_iter().flatten().flatten();
            let each = each.filter_map(|version| version.file_name().into_string().ok());
            let held = each.flat_map(|version| holds.iter().map(move |held| format!("{versions}/{version}/{held}")));
            held.filter_map(|folder| find_place(&OpenPlace::Folder(folder))).collect()
        }
    }
}

/// Where `listed` is now.
pub fn find_place(listed: &OpenPlace) -> Option<FoundPlace> {
    if let OpenPlace::NamePrefix(path) = listed {
        // What begins like this lies in one folder, and that is what can be somewhere else.
        let (folder, name) = path.rsplit_once('/')?;
        let FoundPlace { real, missing, .. } = find_place(&OpenPlace::Entries(folder.to_owned()))?;
        return Some(FoundPlace {
            listed: listed.clone(),
            real: listed.at(format!("{}/{name}", real.path())),
            missing,
        });
    }
    let path = Path::new(listed.path());
    let (known, real) = path.ancestors().find_map(|known| Some((known, fs::canonicalize(known).ok()?)))?;
    let rest = path.strip_prefix(known).ok()?;
    let Some(next) = rest.components().next() else {
        let is_folder = !matches!(listed, OpenPlace::File(_));
        let place = listed.at(real.to_str()?.to_owned());
        return (real.is_dir() == is_folder).then(|| FoundPlace {
            listed: listed.clone(),
            real: place,
            missing: Vec::new(),
        });
    };
    let is_free = |name: &Path| fs::symlink_metadata(name).is_err_and(|error| error.kind() == io::ErrorKind::NotFound);
    if !real.is_dir() || !is_free(&real.join(next)) {
        return None;
    }
    let whole = real.join(rest);
    let made = whole.ancestors().skip(usize::from(!matches!(listed, OpenPlace::Entries(_))));
    let made = made.take_while(|folder| *folder != real).map(|folder| folder.to_str().map(str::to_owned));
    let missing = made.collect::<Option<Vec<_>>>()?;
    Some(FoundPlace { listed: listed.clone(), real: listed.at(whole.to_str()?.to_owned()), missing })
}

/// The folder `name` of `parent`, a real folder of this application, made where it is not there yet. What runs in
/// a fence writes it and may have put a link in its stead, which goes.
pub fn own_folder(parent: &CanonicalDirectory, name: &str) -> Option<CanonicalDirectory> {
    let folder = Path::new(parent.as_str()).join(name);
    if fs::symlink_metadata(&folder).is_ok_and(|there| there.is_symlink()) {
        fs::remove_file(&folder).ok()?;
    }
    fs::create_dir_all(&folder).ok()?;
    CanonicalDirectory::new(folder.into_os_string().into_string().ok()?).ok()
}

#[cfg(all(test, unix))]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;

    /// Links are followed, what is missing is told apart from what leads nowhere, and each version is looked at.
    #[test]
    fn a_place_is_known_by_where_it_really_is_and_by_what_has_to_be_made_for_it() {
        let base = fs::canonicalize(std::env::temp_dir()).unwrap();
        let base = base.join(format!("cp-places-{}", std::process::id()));
        for folder in ["home/versions/v1/bin", "home/there", "elsewhere/python3"] {
            fs::create_dir_all(base.join(folder)).unwrap();
        }
        fs::write(base.join("elsewhere/rc"), "").unwrap();
        for (link, to) in [("rc", "elsewhere/rc"), ("lib", "elsewhere"), ("lost", "elsewhere/nothing")] {
            symlink(base.join(to), base.join("home").join(link)).unwrap();
        }
        let own = |name: &str| base.join(name).to_str().unwrap().to_owned();
        let (file, folder) = (|name| OpenPlace::File(own(name)), |name| OpenPlace::Folder(own(name)));
        let place = |real: OpenPlace, missing: &[&str]| Some((real, missing.iter().map(|name| own(name)).collect()));
        let found = |listed: OpenPlace| {
            let found = find_place(&listed)?;
            assert_eq!(found.listed, listed);
            Some((found.real, found.missing))
        };
        assert_eq!(found(file("home/rc")), place(file("elsewhere/rc"), &[]));
        assert_eq!(found(folder("home/there")), place(folder("home/there"), &[]));
        assert_eq!(found(file("home/a/b/rc")), place(file("home/a/b/rc"), &["home/a/b", "home/a"]));
        assert_eq!(found(OpenPlace::Entries(own("home/a"))), place(OpenPlace::Entries(own("home/a")), &["home/a"]));
        // `lib` is a link, and there is a folder by the very name others only begin with.
        let python = |name| OpenPlace::NamePrefix(own(name));
        assert_eq!(found(python("home/lib/python3")), place(python("elsewhere/python3"), &[]));
        for no_place in
            [file("home/lost"), file("home/lost/rc"), folder("home/rc"), file("home/there"), file("home/rc/x")]
        {
            assert_eq!(found(no_place), None);
        }
        let versions = FreeWrite::EachVersion { versions: own("home/versions"), holds: &["bin", "lib/node_modules"] };
        let each: Vec<_> = places_of(&versions).into_iter().map(|found| (found.real, found.missing)).collect();
        assert_eq!(
            each,
            [
                (folder("home/versions/v1/bin"), Vec::new()),
                (folder("home/versions/v1/lib/node_modules"), vec![own("home/versions/v1/lib")]),
            ]
        );
        assert!(places_of(&FreeWrite::IfThere(own("home/nobody"))).is_empty());
        assert_eq!(places_of(&FreeWrite::IfThere(own("home/there"))).len(), 1);

        // What runs in a fence may put a link where this application keeps what it lets it write.
        let parent = CanonicalDirectory::new(own("home")).unwrap();
        symlink(own("elsewhere"), base.join("home/caches")).unwrap();
        let caches = own_folder(&parent, "caches").unwrap();
        assert!(fs::symlink_metadata(caches.as_str()).unwrap().is_dir());
        assert!(base.join("elsewhere/rc").exists());
        fs::remove_dir_all(base).unwrap();
    }
}
