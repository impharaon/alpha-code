//! A plugin whose code needs packages of npm, by the presses of the page. What stands in for the npm and the Node of the
//! application has a registry of the test: nothing is fetched, and no program runs.

use codepuppy_extensions::conversion::plugin::{Node as Kept, Tree};
use codepuppy_extensions::host_code::{CodeTools, HostCodeRefusal, Workplace};
use codepuppy_extensions::mirrors::DownloadMirrors;

use super::search::asked_about_code_of_npm;
use super::sources::{answer, recorded};
use super::*;

/// npm, while its registry `is_there`: it lays out whatever it is asked for.
#[derive(Default)]
pub(super) struct Npm {
    is_there: AtomicBool,
    /// What it was called with, one after another.
    asked: Mutex<Vec<Vec<String>>>,
}

impl Npm {
    pub(super) fn times(&self) -> usize {
        self.asked.lock().unwrap().len()
    }
}

struct Place<'a>(&'a Npm, Mutex<Tree>);

impl CodeTools for Npm {
    fn unpack(&self, tree: &Tree, _: Option<&DownloadMirrors>) -> Result<Box<dyn Workplace + '_>, String> {
        Ok(Box::new(Place(self, Mutex::new(tree.clone()))))
    }

    fn read_jsonc(&self, content: &[u8]) -> Option<Value> {
        serde_json::from_slice(content).ok()
    }
}

impl Workplace for Place<'_> {
    fn npm(&self, arguments: &[&str]) -> Result<(), String> {
        let arguments: Vec<String> = arguments.iter().map(|argument| (*argument).to_owned()).collect();
        self.0.asked.lock().unwrap().push(arguments.clone());
        if !self.0.is_there.load(Ordering::SeqCst) {
            return Err(String::from("npm error ENOTFOUND"));
        }
        let mut tree = self.1.lock().unwrap();
        let Kept::File { content, .. } = &tree["package.json"] else { panic!("npm finds no package.json") };
        let manifest: Value = serde_json::from_slice(content).unwrap();
        let hub: Value = serde_json::from_slice(&recorded("opencode/npm/metadata.json")).unwrap();
        let named = manifest["dependencies"].as_object().into_iter().flatten().map(|(name, _)| name.clone());
        let added = arguments.iter().filter_map(|argument| Some(argument.rsplit_once('@')?.0.to_owned()));
        let mut packages = serde_json::Map::new();
        for name in named.chain(added) {
            let folder = format!("node_modules/{name}");
            let file = |content: &str| Kept::File { mode: 0o644, content: content.as_bytes().to_vec() };
            tree.insert(format!("{folder}/dist/index.js"), file("export default 1"));
            let locked = json!({ "version": hub["version"], "integrity": hub["dist"]["integrity"] });
            packages.insert(folder, locked);
        }
        let content = json!({ "packages": packages }).to_string().into_bytes();
        tree.insert(String::from("package-lock.json"), Kept::File { mode: 0o644, content });
        Ok(())
    }

    /// Of a package the module that is its entry; of files the first that has an enum.
    fn node(&self, _: &str, arguments: &[&str]) -> Result<String, String> {
        let tree = self.1.lock().unwrap();
        let has_enum =
            |path: &&&str| matches!(tree.get(**path), Some(Kept::File { content, .. }) if content.starts_with(b"enum"));
        let unfit = arguments.iter().find(has_enum).map(|path| (*path).to_owned());
        let entry = format!("node_modules/{}/dist/index.js", arguments[0]);
        Ok(unfit.or_else(|| tree.contains_key(&entry).then_some(entry)).unwrap_or_default())
    }

    fn tree(&self) -> Result<Tree, HostCodeRefusal> {
        Ok(self.1.lock().unwrap().clone())
    }
}

fn is_asked(rt: &Runtime<WindowShell>) -> bool {
    page(rt).component::<ConsentDialog>(CONSENT_KEY).is_some()
}

/// The entries of all packages as the engines read them.
fn entries(desk: &Desk) -> Vec<Value> {
    let published = desk.published();
    let packages = published["packages"].as_array().unwrap().iter();
    packages.flat_map(|package| package["entries"].as_array().unwrap().clone()).collect()
}

fn kinds(desk: &Desk) -> Vec<String> {
    let mut kinds: Vec<_> =
        entries(desk).iter().map(|entry| entry["entry"]["kind"].as_str().unwrap().to_owned()).collect();
    kinds.sort();
    kinds
}

/// npm is asked once the user agreed to the code, for the very version that was shown, and what it laid out is what an
/// engine is told to load. It goes with the package.
#[test]
fn a_plugin_of_npm_runs_what_npm_laid_out_once_the_user_agreed_to_its_code() {
    let (desk, mut rt) = asked_about_code_of_npm("code-npm");
    desk.npm.is_there.store(true, Ordering::SeqCst);
    assert_eq!(desk.npm.times(), 0, "nobody agreed to it yet");
    press(&mut rt, "customization/consent:allow");
    assert_eq!((error(&rt), desk.installed_count(), kinds(&desk)), (None, 1, vec![String::from("opencode-plugin")]));
    assert!(notice(&rt).unwrap().starts_with("已添加『"), "{:?}", notice(&rt));
    let asked = desk.npm.asked.lock().unwrap().clone();
    let [asked] = &asked[..] else { panic!("{asked:?}") };
    assert!(asked.iter().any(|argument| argument == "--ignore-scripts"), "{asked:?}");
    assert_eq!(asked.last().unwrap(), "opencode-skills-hub@0.0.5");

    let code = entries(&desk).remove(0)["hostCode"].take();
    let folder = |name: &str| PathBuf::from(code[name].as_str().unwrap());
    let shim = String::from_utf8(read(&folder("loadTarget").join("server.mjs"))).unwrap();
    assert!(shim.contains("node_modules/opencode-skills-hub/dist/index.js"), "{shim}");
    let module = folder("runtimeRoot").join("node_modules/opencode-skills-hub/dist/index.js");
    assert_eq!(read(&module), b"export default 1");

    open_installed(&mut rt);
    choose(&mut rt, Message::CustomizationRemove);
    assert_eq!((error(&rt), desk.installed_count(), module.exists()), (None, 0, false));
}

fn write(desk: &Desk, path: &str, content: &str) {
    let path = desk.root.join("other-tool/kit").join(path);
    write_durable(&path, content.as_bytes(), Confidentiality::Ordinary, &PlatformWriteHardening).unwrap();
}

/// A plugin of a folder, with a skill and with the code of `files`.
fn chosen(desk: &Desk, rt: &mut Runtime<WindowShell>, files: &[(&str, &str)]) {
    let folder = desk.root.join("other-tool/kit");
    let skill = ("skills/notes/SKILL.md", "---\nname: notes\ndescription: one\n---\nDo it.\n");
    for (path, content) in files.iter().chain(&[skill]) {
        write(desk, path, content);
    }
    press(rt, "app/customize-packages");
    choose_in(rt, ADD_KEY, Message::CustomizationAddFolder);
    answer(rt, Some(&folder));
    assert!(is_asked(rt), "it runs code of its own: {:?}", error(rt));
}

const ASKS_NPM: [(&str, &str); 2] = [
    (".opencode/plugins/kit.js", "import 'left-pad'"),
    ("package.json", r#"{ "name": "kit", "dependencies": { "left-pad": "1.3.0" } }"#),
];

/// Without a way to the registry nothing of the plugin is installed and one sentence says why; the same press brings all
/// of it once the registry answers. What is there already stays as it was when a newer one of it does not come.
#[test]
fn a_plugin_whose_packages_do_not_come_is_not_installed_and_the_same_press_tries_again() {
    let desk = Desk::new("code-later");
    let mut rt = desk.start();
    let unready = Some(Message::CustomizationCodeUnready.key());
    chosen(&desk, &mut rt, &ASKS_NPM);
    assert_eq!(desk.npm.times(), 0, "nobody agreed to it yet");
    press(&mut rt, "customization/consent:allow");
    assert_eq!((failure(&rt), desk.installed_count(), desk.npm.times()), (unready, 0, 1));

    desk.npm.is_there.store(true, Ordering::SeqCst);
    chosen(&desk, &mut rt, &ASKS_NPM);
    press(&mut rt, "customization/consent:allow");
    assert_eq!((failure(&rt), desk.installed_count(), desk.npm.times()), (None, 1, 2));
    assert_eq!(kinds(&desk), ["opencode-plugin", "skill"]);
    let there = entries(&desk);
    let code = there.iter().find(|entry| entry["entry"]["kind"] == "opencode-plugin").unwrap();
    let root = PathBuf::from(code["hostCode"]["runtimeRoot"].as_str().unwrap());
    assert_eq!(read(&root.join("node_modules/left-pad/dist/index.js")), b"export default 1");

    desk.npm.is_there.store(false, Ordering::SeqCst);
    chosen(&desk, &mut rt, &[(ASKS_NPM[0].0, "import 'left-pad' // of today"), ASKS_NPM[1]]);
    press(&mut rt, "customization/consent:allow");
    assert_eq!((failure(&rt), desk.npm.times(), entries(&desk)), (unready, 3, there));
    assert_eq!(read(&root.join(ASKS_NPM[0].0)), ASKS_NPM[0].1.as_bytes());
}

/// What cannot run here is not installed at all, and one sentence says why.
#[test]
fn a_plugin_whose_code_can_never_run_here_is_refused_with_its_reason() {
    let outside = r#"{ "name": "kit", "dependencies": { "pad": "file:../pad" } }"#;
    let (js, ts) = ((".opencode/plugins/kit.js", "1"), (".opencode/plugins/kit.ts", "enum A {}"));
    for (at, files, why) in [
        (0, [js, ("package.json", outside)], Message::CustomizationCodeLeadsOut),
        (1, [ts, ("package.json", r#"{ "name": "kit" }"#)], Message::CustomizationCodeUnsupported),
    ] {
        let desk = Desk::new(&format!("code-refused-{at}"));
        desk.npm.is_there.store(true, Ordering::SeqCst);
        let mut rt = desk.start();
        chosen(&desk, &mut rt, &files);
        press(&mut rt, "customization/consent:allow");
        assert_eq!((failure(&rt), desk.installed_count()), (Some(why.key()), 0));
    }
}
