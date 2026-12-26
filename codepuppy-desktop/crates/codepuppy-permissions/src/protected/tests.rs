use super::*;
use crate::tests::support::{dir, target};

const DATA: &str = "/Users/a/Library/Application Support/U";
const CREDENTIALS: [&str; 3] = ["credentials", "Crashpad", "Partitions"];

fn listed() -> ProtectedRoots {
    let configuration = ["state/engine/engine-global", "opencode/data/opencode/codepuppy-tool-policy"];
    let stores = ProtectedRoots::new(vec![dir(DATA)]).with_stores(&configuration, &CREDENTIALS);
    stores.with_home(&dir("/Users/a"))
}

#[test]
fn a_path_stands_where_the_nearest_root_around_it_puts_it() {
    let protected = ProtectedRoots::new(vec![dir("/Users/a/data")]);
    let writable = [dir("/Users/a/work"), dir("/Users/a/data/scratch")];
    for (path, standing) in [
        ("/Users/a/work", WriteStanding::Writable),
        ("/Users/a/work/src/new.rs", WriteStanding::Writable),
        ("/Users/a/data/scratch/x", WriteStanding::Writable),
        ("/Users/a/data", WriteStanding::Protected),
        ("/Users/a/data/state/x", WriteStanding::Protected),
        ("/Users/a/work/.git/hooks", WriteStanding::Protected),
        ("/Users/a", WriteStanding::AroundProtected),
        ("/", WriteStanding::AroundProtected),
        ("/Users/a/workshop", WriteStanding::Outside),
        ("/Users/ab", WriteStanding::Outside),
    ] {
        assert_eq!(protected.standing(path, &writable), standing, "{path}");
    }
}

/// The three cases: a protected location is refused, a folder that holds one may be approved, and once
/// it is, everything in it opens but the protected location. A project in the home itself is such a folder too.
#[test]
fn a_folder_around_a_protected_location_opens_without_it() {
    let protected = listed();
    let refused = |path: &str| protected.protects(&target(path, path, 1, 1));
    for own in [
        "/Users/a/.config/opencode",
        "/Users/a/.config/opencode/plugins",
        "/Users/a/.opencode",
        "/Users/a/.zsh_sessions",
        "/Users/a/.zcompdump-mac-5.9",
        DATA,
        "/Users/a/Library/Application Support/U/credentials",
    ] {
        assert!(refused(own), "{own}");
    }
    for around in ["/Users/a", "/Users/a/.config", "/Users/a/Library/Application Support", "/Users"] {
        // The home itself is opened for nobody, whatever it holds (BR-08).
        assert_eq!(refused(around), dir("/Users/a").as_str().starts_with(around), "{around}");
        assert_eq!(protected.standing(around, &[]), WriteStanding::AroundProtected, "{around}");
        assert_eq!(protected.standing(around, &[dir(around)]), WriteStanding::Writable, "{around}");
    }

    let home = [dir("/Users/a")];
    for open in ["/Users/a/notes.md", "/Users/a/.config/git/ignore", "/Users/a/.zsh_history", "/Users/a/.zshrc"] {
        assert_eq!(protected.standing(open, &home), WriteStanding::Writable, "{open}");
    }
    for closed in [
        "/Users/a/.config/opencode/opencode.json",
        "/Users/a/.opencode/agent/x.md",
        "/Users/a/opencode.json",
        "/Users/a/opencode.jsonc",
        "/Users/a/.zsh_sessions/1.session",
        "/Users/a/.zcompdump",
        "/Users/a/.zcompdump-mac-5.9.zwc",
        "/Users/a/Library/Application Support/U/settings.json",
    ] {
        assert_eq!(protected.standing(closed, &home), WriteStanding::Protected, "{closed}");
        // Not even a folder opened in the protected location itself lifts it.
        let inside = [dir(closed)];
        let lifted = protected.standing(closed, &inside) == WriteStanding::Writable;
        assert_eq!(lifted, closed.starts_with(DATA), "{closed}: only the data root has storage of its own");
    }
}

#[test]
fn of_a_folder_of_jobs_only_those_of_the_application_are_protected() {
    let own = [String::from("Library/LaunchAgents/com.tide.codepuppy.wake.")];
    for there in [true, false] {
        let protected = ProtectedRoots::default().with_own_files(&dir("/Users/a"), &own, |folder| {
            assert_eq!(folder, "/Users/a/Library/LaunchAgents");
            there
        });
        let folder = "/Users/a/Library/LaunchAgents";
        let standing = |name: &str| protected.standing(&format!("{folder}/{name}"), &[dir(folder)]);
        assert_eq!(standing("com.tide.codepuppy.wake.automations.plist") == WriteStanding::Protected, there);
        for another in ["com.example.sync.plist", "com.tide.codepuppy.plist", "com.tide.codepuppy.wakeful.plist"] {
            assert_eq!(standing(another), WriteStanding::Writable, "{another}");
        }
        assert!(protected.may_open(folder), "the folder itself is granted like any other");
    }
}

#[test]
fn the_command_of_the_application_is_protected_and_what_is_installed_beside_it_is_not() {
    let protected = ProtectedRoots::default().with_home(&dir("/Users/a"));
    let standing =
        |name: &str| protected.standing(&format!("/Users/a/{COMMAND_FOLDER_IN_HOME}/{name}"), &[dir("/Users/a")]);
    assert_eq!(standing("codepuppy"), WriteStanding::Protected);
    assert_eq!(standing("uv"), WriteStanding::Writable);
}

/// BR-08: the home stays closed whatever the user answers, and what is new right in it is opened as itself.
#[test]
fn of_the_home_an_approval_opens_what_is_new_in_it_and_nothing_else() {
    let protected = ProtectedRoots::default().with_home(&dir("/Users/a"));
    let folders = ["/Users/a", "/Users", "/Users/a/work", "/Users/ab", "/Users/a/.opencode"];
    assert_eq!(folders.map(|folder| protected.may_open(folder)), [false, false, true, true, false]);
    let alone = |path: &str| protected.opens_alone(path, false);
    let paths = ["/Users/a/note.txt", "/Users/a/work/note.txt", "/Users/a", "/Users/note.txt"];
    assert_eq!(paths.map(alone), [true, false, false, false]);
    assert!(!protected.opens_alone("/Users/a/note.txt", true), "what is there already stays as it is");
    assert!(!ProtectedRoots::default().opens_alone("/Users/a/note.txt", false));
}

/// The engine's storage lies in the data root and is open; the tool policy lies in that storage.
#[test]
fn the_storage_of_the_engine_is_open_but_not_what_it_is_governed_by() {
    let protected = listed();
    let storage = [dir("/Users/a/Library/Application Support/U/opencode/data")];
    let below = |name: &str| format!("{DATA}/{name}");
    let standing = |name: &str| protected.standing(&below(name), &storage);
    assert_eq!(standing("opencode/data/opencode/opencode.db"), WriteStanding::Writable);
    assert_eq!(standing("opencode/data/opencode/codepuppy-tool-policy/x.json"), WriteStanding::Protected);
    assert_eq!(standing("state/engine/engine-global/config.json"), WriteStanding::Protected);
    for store in CREDENTIALS {
        assert!(protected.credentials().contains(&ProtectedLocation::Subtree(below(store))), "{store}");
    }
    let elsewhere = ProtectedRoots::default().with_engine_data(&dir("/xdg/opencode"));
    let policy = "/xdg/opencode/codepuppy-tool-policy/x.json";
    assert_eq!(elsewhere.standing(policy, &[dir("/xdg")]), WriteStanding::Protected);
}

/// The system keeps what the pages of the wallet store in the user's home.
#[test]
fn credentials_outside_of_the_data_root_stay_closed_in_a_home_that_was_opened() {
    let storage = "/Users/a/Library/WebKit/app";
    let protected = listed().with_credentials(&dir(storage));
    assert!(protected.credentials().contains(&ProtectedLocation::Subtree(storage.to_owned())));
    assert!(!protected.configuration().contains(&ProtectedLocation::Subtree(storage.to_owned())));
    let home = [dir("/Users/a")];
    let standing = |path: &str| protected.standing(path, &home);
    assert_eq!(standing("/Users/a/Library/WebKit/app/WebsiteDataStore/1/Cookies"), WriteStanding::Protected);
    assert_eq!(standing("/Users/a/Library/WebKit/another/x"), WriteStanding::Writable);
}

#[test]
fn a_location_behind_a_link_is_protected_where_it_really_is_too() {
    let protected = listed().followed(|path| {
        let led = path.strip_prefix("/Users/a/.config/").into_iter();
        led.flat_map(|name| ["active", "v1"].map(|at| format!("/Users/a/dotfiles/{at}/{name}"))).collect()
    });
    let home = [dir("/Users/a")];
    for closed in
        ["/Users/a/.config/opencode/x", "/Users/a/dotfiles/active/opencode", "/Users/a/dotfiles/v1/opencode/x"]
    {
        assert_eq!(protected.standing(closed, &home), WriteStanding::Protected, "{closed}");
    }
    assert_eq!(protected.standing("/Users/a/dotfiles/zshrc", &home), WriteStanding::Writable);
}

#[test]
fn the_folder_for_settings_the_user_names_holds_protected_ones_too() {
    let protected = listed().with_config(&dir("/Users/a/settings"));
    let standing = |path: &str| protected.standing(path, &[dir("/Users/a/settings")]);
    assert_eq!(standing("/Users/a/settings/opencode/plugins/x.js"), WriteStanding::Protected);
    assert_eq!(standing("/Users/a/settings/git/config"), WriteStanding::Writable);
}

#[test]
fn the_file_system_itself_is_no_folder_to_grant() {
    for root in ["/", "C:\\", "C:/", "C:"] {
        assert!(is_file_system(root), "{root}");
    }
    assert!(!is_file_system("/Users") && !is_file_system("C:/work"));
    assert!(ProtectedRoots::default().protects(&target("/", "/", 1, 1)));
}

/// A free place can be a link of the user's, and what it leads to is what would be open.
#[test]
fn a_place_that_leads_to_the_home_or_to_something_protected_is_not_free() {
    let protected = listed();
    let folder = |path: &str| OpenPlace::Folder(path.to_owned());
    for (place, free) in [
        (folder("/Users/a/.bun/bin"), true),
        (folder("/Users/a/tools"), true),
        (folder("/Users/a"), false),
        (folder("/Users"), false),
        (folder("/"), false),
        (folder(DATA), false),
        (folder("/Users/a/Library/Application Support"), false),
        (folder(&format!("{DATA}/state")), false),
        (OpenPlace::File("/Users/a/.config/opencode/x".to_owned()), false),
        // It holds a protected folder, which stays closed in it.
        (folder("/Users/a/.config"), true),
    ] {
        assert_eq!(protected.may_be_free(&place, "/Users/a"), free, "{place:?}");
    }
}

/// Limits of `child-process-write-fence`: the home and the data of Code Puppy are no projects as a whole.
#[test]
fn a_folder_of_the_user_is_a_project_and_their_home_or_the_data_root_is_none() {
    let protected = listed();
    for (folder, project) in [
        ("/Users/a/work/shop", true),
        ("/Volumes/disk", true),
        ("/Users/a", false),
        ("/Users", false),
        ("/", false),
        (DATA, false),
        ("/Users/a/Library", false),
        ("/Users/a/.config/opencode/plugins", false),
    ] {
        assert_eq!(protected.may_be_project(folder, "/Users/a"), project, "{folder}");
    }
}

#[test]
fn of_a_homebrew_that_is_there_its_command_and_what_it_installed_are_protected() {
    let brew = |is_there: fn(&str) -> bool| {
        let protected = ProtectedRoots::default().with_homebrew("/usr/local", "/usr/local/Homebrew/bin/brew", is_there);
        move |path: &str| protected.standing(path, &[dir("/usr/local")]) == WriteStanding::Protected
    };
    let closed = brew(|path| path != "/usr/local/opt");
    for path in ["bin/brew", "Homebrew/Library/Homebrew/brew.sh", "Cellar/node/24/bin/node"] {
        assert!(closed(&format!("/usr/local/{path}")), "{path}");
    }
    assert!(!closed("/usr/local/bin/tsc") && !closed("/usr/local/opt/x") && !closed("/usr/local/lib/node_modules/x"));
    let nobody = brew(|_| false);
    assert!(!nobody("/usr/local/bin/brew") && !nobody("/usr/local/Cellar/x"));
}
