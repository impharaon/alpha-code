//! What the add-on of an application writes. The extension that brings one says which application it is for and what
//! installs it, and names no folder: it goes where that application keeps what is its own, in a folder of its name.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use codepuppy_permissions::fingerprint::sensitive_path;
use codepuppy_permissions::installs::DeclaredAddon;

use crate::fs_identity::canonical_path;

/// Where applications alone keep things, by folders of the home of the user. In the home itself they hide them.
const KEPT_IN: [&str; 3] = ["Library/Application Support", "Library/Preferences", ".config"];
/// Where others have theirs too, the user first of all: only what is called just like an application is one of its own
/// there. Nobody lists these: before that the system asks the user.
const AMONG_OTHERS: [&str; 3] = ["Library", "Documents", "Music"];
/// What is hidden in the home and is that of no application, whatever one is called: each has its own in there.
const OF_ALL: [&str; 3] = [".config", ".local", ".cache"];

/// The folders in `home` that are those of the application of `addon`, each where it really is. An application that has
/// none is started later, and has the first of them by its name. As a name only lets one guess, a folder of keys is never
/// among them, nor one from which the system starts something by itself.
pub(super) fn folders_of(addon: &DeclaredAddon, home: &Path) -> Vec<PathBuf> {
    let in_folder = |folder: PathBuf| std::fs::read_dir(folder).into_iter().flatten().flatten();
    let name_of = |entry: &std::fs::DirEntry| entry.file_name().into_string().unwrap_or_default();
    let kept = KEPT_IN.iter().flat_map(|folder| in_folder(home.join(folder)));
    let is_hidden = |name: String| name.starts_with('.') && !OF_ALL.contains(&name.as_str());
    let hidden = in_folder(home.to_path_buf()).filter(|entry| is_hidden(name_of(entry)));
    let kept = kept.chain(hidden).filter(|entry| belongs(addon, &name_of(entry))).map(|entry| entry.path());

    let version = |letter: char| letter.is_numeric() || [' ', '.'].contains(&letter);
    let names = addon.names.iter().flat_map(|name| [name.as_str(), name.trim_end_matches(version)]);
    let maker = addon.identifier.iter().filter_map(|identifier| identifier.split('.').nth(1));
    let names: Vec<_> = names.chain(maker).filter(|name| is_plain(name)).collect();
    let others = AMONG_OTHERS.iter().flat_map(|folder| names.iter().map(move |name| home.join(folder).join(name)));

    let is_kept_closed = |path: &Path| path.to_str().is_none_or(|path| sensitive_path(path, false));
    // Each where it really is, with whether that or a way to it is such a place.
    let mut found = BTreeMap::new();
    for folder in kept.chain(others) {
        if let Some(real) = canonical_path(&folder).ok().filter(|real| real.is_dir()) {
            let is_closed = is_kept_closed(&folder) || is_kept_closed(&real);
            *found.entry(real).or_insert(false) |= is_closed;
        }
    }
    let own = addon.application.iter().filter(|name| found.is_empty() && is_plain(name));
    let own: Vec<_> = own.map(|name| home.join(KEPT_IN[0]).join(name)).collect();
    found.into_iter().filter(|(_, is_closed)| !is_closed).map(|(real, _)| real).chain(own).collect()
}

/// Whether `name` is that of a folder, and no way to another one.
fn is_plain(name: &str) -> bool {
    !name.is_empty() && !name.starts_with('.') && !name.contains('/')
}

/// Whether `folder` is what the application of `addon` calls one of its own: by its name, by the beginning of one or
/// with a version or something else behind it, by a part of its identifier, as that of its maker is, or by all of that.
fn belongs(addon: &DeclaredAddon, folder: &str) -> bool {
    /// Two names with fewer letters in common may be those of anything.
    const TELLS: usize = 4;
    let own = words(folder);
    let is_whole = |words: &[String]| words.concat() == own.concat();
    let is_named = |name: &String| {
        let name = words(name);
        let (short, long) = if own.len() < name.len() { (&own, &name) } else { (&name, &own) };
        let is_told = |rest: &[String]| {
            short.concat().chars().count() >= TELLS || rest.iter().all(|word| word.chars().all(char::is_numeric))
        };
        is_whole(&name) || !short.is_empty() && long.strip_prefix(short.as_slice()).is_some_and(is_told)
    };
    let identifies = |identifier: &String| {
        // The first part is that of a country or a kind of maker, and a number is that of a version.
        let tells = |part: &&str| part.contains(char::is_alphabetic);
        identifier.split('.').skip(1).filter(tells).chain([identifier.as_str()]).any(|part| is_whole(&words(part)))
    };
    !own.is_empty() && (addon.names.iter().any(is_named) || addon.identifier.iter().any(identifies))
}

/// The words of `name` in small letters, and its numbers: `SketchUp 2025` begins with another word than `Sketch`, and
/// `Anki2` with the same as `Anki`.
fn words(name: &str) -> Vec<String> {
    let mut words: Vec<String> = Vec::new();
    let mut before = None;
    for letter in name.chars() {
        let kind = letter.is_alphanumeric().then(|| letter.is_numeric());
        if kind.is_some() && kind != before {
            words.push(String::new());
        }
        if let Some(word) = words.last_mut().filter(|_| kind.is_some()) {
            word.extend(letter.to_lowercase());
        }
        before = kind;
    }
    words
}

/// The folders that `words` of a command name by their whole path: one that is there, or can be made there.
pub(super) fn named_in(words: &[String]) -> Vec<PathBuf> {
    let named = words.iter().skip(1).map(|word| word.split_once('=').map_or(word.as_str(), |(_, value)| value));
    let is_folder = |path: &PathBuf| {
        let there = path.ancestors().find(|part| part.exists());
        path.is_absolute() && !path.is_file() && there.is_some_and(|part| part.parent().is_some())
    };
    named.map(PathBuf::from).filter(is_folder).collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn addon(application: Option<&str>, names: &[&str], identifier: Option<&str>) -> DeclaredAddon {
        let owned = |text: &str| text.to_owned();
        DeclaredAddon {
            command: Vec::new(),
            application: application.map(owned),
            names: application.iter().chain(names).map(|name| owned(name)).collect(),
            identifier: identifier.map(owned),
        }
    }

    /// The folders these applications have on a Mac, as their own handbooks name them.
    #[test]
    fn an_application_is_known_by_the_names_it_gives_its_folders() {
        for (name, identifier, own, others) in [
            ("Blender", Some("org.blenderfoundation.blender"), &["Blender", "blender"][..], &["Blend", "Render"][..]),
            ("Ableton Live 12 Suite", Some("com.ableton.live"), &["Ableton"], &["Able", "Live Home"]),
            ("SketchUp 2025", None, &["SketchUp 2025", "SketchUp"], &["Sketch"]),
            ("Sketch", Some("com.bohemiancoding.sketch3"), &["com.bohemiancoding.sketch3"], &["SketchUp 2025"]),
            ("Cinema 4D 2025", Some("net.maxon.cinema4d"), &["Maxon", "Cinema 4D"], &["Cinnamon"]),
            ("DaVinci Resolve", Some("com.blackmagic-design.DaVinciResolve"), &["Blackmagic Design"], &["Magic"]),
            ("Rhino 8", Some("com.mcneel.rhinoceros.8"), &["McNeel"], &["8"]),
            ("Visual Studio Code", Some("com.microsoft.VSCode"), &[".vscode"], &["Code Puppy", "Visualizer"]),
            ("Anki", None, &["Anki2"], &["Ankh"]),
            ("Houdini", None, &["houdini", "houdini20.5"], &["Hou"]),
            ("OBS", Some("com.obsproject.obs-studio"), &["obs-studio"], &["obs tools"]),
            ("Max 9", Some("com.cycling74.Max"), &["Max 9", "Max"], &["Maxon", "Max Planner"]),
            ("Inkscape", Some("org.inkscape.Inkscape"), &["org.inkscape.Inkscape"], &["Ink"]),
        ] {
            let addon = addon(Some(name), &[], identifier);
            for folder in own {
                assert!(belongs(&addon, folder), "{folder} is one of {name}");
            }
            for folder in others.iter().chain(&["", "...", "Other", "com", "2025"]) {
                assert!(!belongs(&addon, folder), "{folder} is none of {name}");
            }
        }
        // Without an application the connector says it.
        assert!(belongs(&addon(None, &["ableton-osc"], None), "Ableton"));
        assert!(!belongs(&addon(None, &["app"], None), "App Store"));
        assert!(!belongs(&addon(None, &[""], None), "2025"));
    }

    #[cfg(unix)]
    #[test]
    fn the_folders_of_an_application_are_looked_for_and_the_first_is_made_when_there_is_none() {
        let base = std::env::temp_dir().join(format!("cp-addons-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let home = std::fs::canonicalize(&base).unwrap();
        for folder in [
            "Library/Application Support/Sketchpad",
            "Library/Application Support/Sketchpad Helper",
            "Library/Application Support/Other",
            "Library/Preferences/com.pads.sketch",
            "Library/Sketchpad",
            "Library/Sketch",
            "secrets",
            ".sketchpad",
            "sketchpad",
            ".config/sketchpad",
            ".local/share/other",
            ".cache/other",
            "Documents/Sketchpad Live",
            "Documents/Sketchpad Drafts",
            "Music/Pads",
            "Music/Other",
        ] {
            std::fs::create_dir_all(home.join(folder)).unwrap();
        }
        std::fs::write(home.join("Library/Preferences/sketchpad.plist"), "").unwrap();
        std::os::unix::fs::symlink(home.join("Music/Other"), home.join("Library/Preferences/Sketchpad")).unwrap();
        let folders = |addon: &DeclaredAddon| -> Vec<String> {
            let short = |path: PathBuf| path.strip_prefix(&home).unwrap().display().to_string();
            folders_of(addon, &home).into_iter().map(short).collect()
        };
        let sketchpad = addon(Some("Sketchpad Live 12"), &["sketchpad"], Some("com.pads.sketch"));
        assert_eq!(
            folders(&sketchpad),
            [
                ".config/sketchpad",
                ".sketchpad",
                "Documents/Sketchpad Live",
                "Library/Application Support/Sketchpad",
                "Library/Application Support/Sketchpad Helper",
                "Library/Preferences/com.pads.sketch",
                "Library/Sketchpad",
                "Music/Other",
                "Music/Pads",
            ]
        );
        assert_eq!(folders(&addon(Some("Newcomer"), &[], None)), ["Library/Application Support/Newcomer"]);
        // Every tool has its own in these, and an application that is called so has not.
        assert!(folders(&addon(None, &["local-files", "config-files", "cache"], None)).is_empty());
        // Nobody says how it is called, or it is a way to somewhere else.
        assert!(folders(&addon(None, &["nobody"], None)).is_empty());
        assert!(folders(&addon(Some("../../secrets"), &["../secrets"], None)).is_empty());

        let words = ["/bin/sh", "-e", "--to=@/made/here", "@/Documents/Other", "@/Library/Preferences/sketchpad.plist"];
        let words = words.map(|word| word.replace('@', home.to_str().unwrap()));
        let words = [&words[..], &["/nowhere/x".to_owned(), "./x".to_owned(), "/x/.test(y)".to_owned()]].concat();
        assert_eq!(named_in(&words), [home.join("made/here"), home.join("Documents/Other")]);
        std::fs::remove_dir_all(&base).unwrap();
    }

    /// Ruled 2026-12-28: a name lets one guess, and nobody opens by a guess where keys are kept or from where the system
    /// starts something, whichever way leads there. What else is called so stays.
    #[cfg(unix)]
    #[test]
    fn a_name_is_no_reason_to_open_where_keys_are_kept() {
        let base = std::env::temp_dir().join(format!("cp-addon-keys-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let home = std::fs::canonicalize(&base).unwrap();
        for folder in [
            ".ssh",
            ".gnupg",
            ".aws",
            ".kube",
            ".docker",
            ".config/gcloud",
            "dotfiles/azure",
            "dotfiles/drawings",
            "Library/Keychains",
            "Library/LaunchAgents",
            "Library/Application Support/Docker Desktop",
        ] {
            std::fs::create_dir_all(home.join(folder)).unwrap();
        }
        for (from, to) in [
            (".azure", "dotfiles/azure"),
            ("Library/Application Support/Azure", "dotfiles/azure"),
            ("Library/Application Support/Agent", ".ssh"),
            ("Library/Application Support/Drawings", "dotfiles/drawings"),
        ] {
            std::os::unix::fs::symlink(home.join(to), home.join(from)).unwrap();
        }
        let named = |name: &str| -> Vec<String> {
            let found = folders_of(&addon(Some(name), &[], None), &home).into_iter();
            found.map(|path| path.strip_prefix(&home).unwrap().display().to_string()).collect()
        };
        for name in ["SSH", "GnuPG", "AWS", "Azure", "Kube", "gcloud", "Agent", "Keychains", "LaunchAgents"] {
            assert_eq!(named(name), Vec::<String>::new(), "{name}");
        }
        assert_eq!(named("Docker"), ["Library/Application Support/Docker Desktop"]);
        assert_eq!(named("Drawings"), ["dotfiles/drawings"]);
        std::fs::remove_dir_all(&base).unwrap();
    }
}
