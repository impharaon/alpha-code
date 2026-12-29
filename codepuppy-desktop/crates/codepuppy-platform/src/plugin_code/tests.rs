//! What the npm and the Node of the application are started with, by a program in their place that writes that down.

use std::os::unix::fs::PermissionsExt;

use codepuppy_contracts::primitives::Sha256Digest;

use super::*;

/// Writes down where it runs, with what and in which environment, beside itself, and does what npm would: it leaves a
/// package there with a link to its program. What `fails` says is what it ends with.
fn node(folder: &Path, fails: bool) -> PathBuf {
    let own = folder.join("node");
    let work = if fails { "echo 'npm error ENOTFOUND' >&2; exit 1" } else { "echo ' index.ts'" };
    let script = format!(
        "#!/bin/sh\nown=$(dirname \"$0\")\npwd > \"$own/place\"\nprintf '%s\\n' \"$@\" > \"$own/arguments\"\n\
         env > \"$own/variables\"\nmkdir -p node_modules/.bin node_modules/pad\necho 1 > node_modules/pad/index.js\n\
         ln -s ../pad/index.js node_modules/.bin/pad\n{work}\n"
    );
    fs::write(&own, script).unwrap();
    fs::set_permissions(&own, fs::Permissions::from_mode(0o755)).unwrap();
    own
}

fn tools(folder: &Path, fails: bool) -> Arc<SystemCodeTools> {
    let runners = AddonRunners {
        uvx: folder.join("uvx"),
        node: node(folder, fails),
        npx_cli: folder.join("npm/bin/npx-cli.js"),
        python: None,
        own: folder.join("kept"),
    };
    SystemCodeTools::new(move || Some(runners.clone()), |content| serde_json::from_slice(content).ok())
}

fn tree() -> Tree {
    let file = |content: &[u8]| Node::File { mode: 0o444, content: content.to_vec() };
    [("package.json", file(b"{}")), ("src/index.ts", file(b"1"))].map(|(path, node)| (path.to_owned(), node)).into()
}

/// The npm of the application in a folder of its own, which is gone afterwards: no script of a package runs, not even
/// one of a package that lies in a repository, and it hears of this computer what it needs and nothing else.
#[test]
fn npm_and_node_run_in_a_folder_of_their_own_and_hear_nothing_of_the_user() {
    let bench = OwnFolder::create().unwrap();
    let folder = fs::canonicalize(&bench.0).unwrap();
    let tools = tools(&folder, false);
    let heard = |name: &str| fs::read_to_string(folder.join(name)).unwrap();

    let place = tools.unpack(&tree(), None).unwrap();
    place.npm(&["install", "--ignore-scripts", "pad@1.0.0"]).unwrap();
    let there = heard("place");
    let there = Path::new(there.trim());
    let kept = folder.join("kept/npm");
    let arguments = heard("arguments");
    let arguments: Vec<_> = arguments.lines().collect();
    let npm = folder.join("npm/bin/npm-cli.js");
    assert_eq!(arguments[..4], [npm.to_str().unwrap(), "install", "--ignore-scripts", "pad@1.0.0"]);
    assert!(arguments.contains(&format!("--prefix={}", there.display()).as_str()), "{arguments:?}");
    assert!(arguments.contains(&"--node-options="), "{arguments:?}");
    let variables = heard("variables");
    let names: Vec<_> = variables.lines().filter_map(|line| Some(line.split_once('=')?.0)).collect();
    assert!(variables.contains("npm_config_ignore_scripts=true\n"), "{names:?}");
    assert!(variables.contains(&format!("npm_config_cache={}\n", kept.display())), "{names:?}");
    let known = ["HTTPS_PROXY", "HTTP_PROXY", "NO_PROXY", "TMPDIR", "PWD", "SHLVL", "_", "__CF_USER_TEXT_ENCODING"];
    let is_known = |name: &&str| TOLD.contains(name) || known.contains(name) || name.starts_with("npm_config_");
    assert!(names.iter().all(is_known), "{names:?}");

    // What it left there comes back, links and all, beside what was there before.
    let left = place.tree().unwrap();
    assert_eq!(left["node_modules/.bin/pad"], Node::Link { target: String::from("../pad/index.js") });
    assert!(["package.json", "src/index.ts", "node_modules/pad/index.js"].iter().all(|path| left.contains_key(*path)));

    // Node is asked with a module of this application, and what it is about stands behind that.
    assert_eq!(place.node("1", &["src/index.ts"]).unwrap(), " index.ts\n");
    assert_eq!(heard("arguments"), "--input-type=module\n--no-warnings\n--eval\n1\n--\nsrc/index.ts\n");
    assert!(!heard("variables").contains("HOME="), "it has nothing to look up");
    let there = there.to_path_buf();
    drop(place);
    assert!(!there.exists());
}

/// As the connectors do: from the mirror where the user says nothing else.
#[test]
fn npm_downloads_from_the_mirror_unless_the_user_names_a_registry() {
    let bench = OwnFolder::create().unwrap();
    let told = |npmrc: &'static str| {
        let file = |path: &Path| path.ends_with(".npmrc").then(|| npmrc.to_owned());
        let user = OwnSettings { folder: &bench.0, variable: &|_| None, file: &file };
        let mirrors = DownloadMirrors::of("zh").unwrap().left_open_by(&user);
        let mut told = BTreeMap::new();
        mirrors.tell(&mut told);
        told.remove("npm_config_registry")
    };
    assert!(told("").is_some_and(|address| address.starts_with("https://")));
    assert_eq!(told("registry=https://registry.example.com/\n"), None);
}

#[test]
fn what_npm_complains_of_is_told_and_nothing_is_unpacked_outside() {
    let bench = OwnFolder::create().unwrap();
    let tools = tools(&bench.0, true);
    let place = tools.unpack(&tree(), None).unwrap();
    assert!(place.npm(&["install"]).unwrap_err().contains("ENOTFOUND"));
    let named = format!("cp-{}", Sha256Digest::hash_bytes(bench.0.as_os_str().as_encoded_bytes()).to_hex());
    for path in [format!("../{named}"), format!("/tmp/{named}"), format!("a/../../{named}")] {
        let node = Node::File { mode: 0o444, content: b"1".to_vec() };
        assert!(tools.unpack(&[(path.clone(), node)].into(), None).is_err(), "{path}");
        assert!(!Path::new("/tmp").join(&named).exists());
    }
    let link = Node::Link { target: String::from("/etc") };
    assert!(tools.unpack(&[(String::from("a"), link)].into(), None).is_err());
    let none = SystemCodeTools::new(|| None, |_| None);
    assert!(none.unpack(&tree(), None).is_err(), "an installation without npm");
}
