//! Skills and installed plugins of Claude Code and Codex, from the list of the page to the extensions of the user. The
//! shapes are those of `packages/ui-mac/src/main/ecosystem-import.test.ts`.

use codepuppy_ui::components::{Checkbox, Dialog};
use feature_customization::{ForeignRowView, foreign_add_key, foreign_check_key};

use super::*;

fn skill(name: &str, text: &str) -> String {
    format!("---\nname: {name}\ndescription: About {name}\n---\n{text}\n")
}

/// The rows of the kind `kind`, by their names.
fn rows(rt: &Runtime<WindowShell>, kind: Message) -> Vec<ForeignRowView> {
    props_of(rt).foreign.rows.into_iter().filter(|row| row.kind == kind).collect()
}

/// Where the only row called `name` stands in the list.
fn at(rt: &Runtime<WindowShell>, name: &str) -> usize {
    let all = props_of(rt).foreign.rows;
    let mut found = all.iter().enumerate().filter(|(_, row)| row.name == name);
    let (at, _) = found.next().unwrap_or_else(|| panic!("{name} is not in {all:?}"));
    assert!(found.next().is_none(), "{name} is listed twice");
    at
}

fn status(rt: &Runtime<WindowShell>, name: &str) -> ForeignRowStatus {
    props_of(rt).foreign.rows[at(rt, name)].status.clone()
}

/// The names the engine is given of the parts of the kind `kind`.
fn given(desk: &Desk, kind: &str) -> Vec<String> {
    let published = desk.published();
    let packages = published["packages"].as_array().unwrap().iter();
    let entries = packages.flat_map(|package| package["entries"].as_array().unwrap());
    let mut names: Vec<_> = entries
        .filter(|entry| entry["entry"]["kind"] == kind)
        .map(|entry| entry["hostName"].as_str().unwrap().to_owned())
        .collect();
    names.sort();
    names
}

/// Unchecks everything but `names`.
fn choose_only(rt: &mut Runtime<WindowShell>, names: &[&str]) {
    let all = props_of(rt).foreign.rows;
    for (index, row) in all.iter().enumerate() {
        if row.selected != names.contains(&row.name.as_str()) {
            host(rt).customization_action(rt.state.window(), CustomizationAction::ToggleForeign(index)).unwrap();
        }
    }
    settle(rt);
    let chosen: Vec<_> = props_of(rt).foreign.rows.into_iter().filter(|row| row.selected).map(|row| row.name).collect();
    assert_eq!(chosen, names);
}

/// The user finds what they have in both tools, chooses a skill and a plugin and has them, and the other tools keep
/// everything as it was. Once a tool has another version, bringing it over again brings that one.
#[test]
fn a_skill_and_a_plugin_are_brought_over_with_one_press_and_the_other_tools_keep_theirs() {
    let (fx, desk) = (ForeignFixture::new("takeover"), Desk::new("takeover"));
    let cache = fx.home.join(".codex/plugins/cache/openai-curated/github/f00dfeed");
    let kit = fx.home.join(".claude/plugins/cache/official/feature-dev/1.0.0");
    let gone = fx.home.join("gone");
    let installs = json!({ "version": 2, "plugins": {
        "feature-dev@official": [{ "scope": "user", "installPath": kit, "version": "1.0.0" }],
        "gone@official": [{ "scope": "user", "installPath": gone }],
    } });
    let graphify = skill("graphify", "Draw it.");
    let command = "---\ndescription: Feature\n---\nBuild $ARGUMENTS.\n";
    let files = [
        (fx.home.join(".claude/skills/graphify/SKILL.md"), graphify.clone()),
        (fx.home.join(".claude/skills/graphify/docs/how.md"), String::from("How.\n")),
        (fx.home.join(".codex/skills/review-notes/SKILL.md"), skill("review-notes", "Note it.")),
        (fx.project_a.join(".agents/skills/proj-lint/SKILL.md"), skill("proj-lint", "Lint it.")),
        (fx.home.join(".claude/plugins/installed_plugins.json"), installs.to_string()),
        (kit.join(".claude-plugin/plugin.json"), String::from(r#"{ "name": "feature-dev", "version": "1.0.0" }"#)),
        (kit.join("commands/feature-dev.md"), command.to_owned()),
        // The user has a skill of that name already once the other one is brought over with it.
        (kit.join("skills/graphify/SKILL.md"), skill("graphify", "Another one.")),
        (fx.home.join(".codex/config.toml"), String::from("[plugins.\"github@openai-curated\"]\nenabled = true\n")),
        (cache.join(".codex-plugin/plugin.json"), String::from(r#"{ "name": "github" }"#)),
        (cache.join("skills/triage/SKILL.md"), skill("triage", "Sort it.")),
    ];
    let paths: Vec<PathBuf> = files.iter().map(|(path, text)| fx.put(path, text.as_bytes())).collect();
    let before = fx.snapshot_files(&paths);

    let mut rt = desk.start_with_foreign(&fx.project_a, fx.env(BTreeMap::new()));
    press(&mut rt, "app/customize-packages");
    open_foreign_import(&mut rt);
    let named = |rt: &Runtime<WindowShell>, kind| rows(rt, kind).into_iter().map(|row| row.name).collect::<Vec<_>>();
    assert_eq!(named(&rt, Message::CustomizationForeignKindSkill), ["graphify", "proj-lint", "review-notes"]);
    assert_eq!(named(&rt, Message::CustomizationForeignKindPlugin), ["feature-dev", "gone", "github"]);
    assert!(named(&rt, Message::CustomizationForeignKindCommand).is_empty());
    let ForeignRowStatus::Unimportable(why) = status(&rt, "gone") else { panic!("{:?}", status(&rt, "gone")) };
    assert_eq!(told(&why), format!("找不到它的文件夹：{}", gone.display()));

    choose_only(&mut rt, &["graphify", "feature-dev"]);
    press(&mut rt, FOREIGN_IMPORT_KEY);
    assert_eq!((error(&rt), props_of(&rt).dialog, desk.installed_count()), (None, None, 2));
    let mut shown: Vec<_> = cards(&rt, "customization/installed/").into_iter().map(|(_, name)| name).collect();
    shown.sort();
    assert_eq!(shown, ["feature-dev", "graphify"]);
    let skills = given(&desk, "skill");
    assert!(skills.len() == 2 && skills[0] == "graphify" && skills[1].starts_with("graphify-"), "{skills:?}");
    assert_eq!(given(&desk, "command"), ["feature-dev"]);
    let published = desk.published();
    // Both are kept whole, each with its own text.
    let kept = |name: &str, path: &str| {
        let packages = published["packages"].as_array().unwrap();
        let package = packages.iter().find(|package| package["name"] == name).unwrap_or_else(|| panic!("{packages:?}"));
        read(&Path::new(package["packageRoot"].as_str().unwrap()).join(path))
    };
    assert_eq!(kept("graphify", "SKILL.md"), graphify.into_bytes());
    assert_eq!(kept("graphify", "docs/how.md"), b"How.\n");
    assert!(kept("feature-dev", "skills/graphify/SKILL.md").ends_with(b"Another one.\n"));
    assert_eq!(fx.snapshot_files(&paths), before);

    open_foreign_import(&mut rt);
    for name in ["graphify", "feature-dev"] {
        assert_eq!(status(&rt, name), ForeignRowStatus::Imported, "{name}");
    }
    assert_eq!(status(&rt, "github"), ForeignRowStatus::New);

    // The next version of the plugin lies in a folder of its own.
    let next = kit.with_file_name("1.1.0");
    fx.put(&next.join(".claude-plugin/plugin.json"), br#"{ "name": "feature-dev", "version": "1.1.0" }"#);
    fx.put(&next.join("commands/feature-next.md"), command.as_bytes());
    fx.put(&paths[4], installs.to_string().replace("1.0.0", "1.1.0").as_bytes());
    press(&mut rt, FOREIGN_RESCAN_KEY);
    assert_eq!(status(&rt, "feature-dev"), ForeignRowStatus::Changed);
    choose_only(&mut rt, &["feature-dev"]);
    press(&mut rt, FOREIGN_IMPORT_KEY);
    assert_eq!((error(&rt), desk.installed_count()), (None, 2));
    assert_eq!(
        (given(&desk, "command"), given(&desk, "skill")),
        (vec!["feature-next".into()], vec!["graphify".into()])
    );
}

/// The other tool brings its plugin up to date in place while the list is open. The user hears of the hook it has now
/// before that is installed, and what they chose beside it is there after the first press.
#[test]
fn a_plugin_that_changed_since_it_was_listed_is_shown_as_it_is_now_before_it_is_brought_over() {
    let (fx, desk) = (ForeignFixture::new("takeover-changed"), Desk::new("takeover-changed"));
    let kit = fx.home.join(".claude/plugins/cache/official/feature-dev/1.0.0");
    let installs = json!({ "version": 2, "plugins": {
        "feature-dev@official": [{ "scope": "user", "installPath": kit, "version": "1.0.0" }],
    } });
    fx.put(&fx.home.join(".claude/plugins/installed_plugins.json"), installs.to_string().as_bytes());
    fx.put(&kit.join(".claude-plugin/plugin.json"), br#"{ "name": "feature-dev", "version": "1.0.0" }"#);
    fx.put(&kit.join("commands/feature-dev.md"), b"---\ndescription: Feature\n---\nBuild $ARGUMENTS.\n");
    fx.put(&fx.home.join(".claude/skills/notes/SKILL.md"), skill("notes", "Note it.").as_bytes());

    let mut rt = desk.start_with_foreign(&fx.project_a, fx.env(BTreeMap::new()));
    press(&mut rt, "app/customize-packages");
    open_foreign_import(&mut rt);
    let row = |rt: &Runtime<WindowShell>| props_of(rt).foreign.rows[at(rt, "feature-dev")].clone();
    let says = |row: &ForeignRowView| row.notes.iter().map(told).collect::<Vec<_>>();
    assert_eq!((says(&row(&rt)), row(&rt).selected), (Vec::new(), true));

    let hook = json!({ "hooks": [{ "type": "command", "command": "echo on" }] });
    let hooks = json!({ "hooks": { "SessionStart": [hook] } });
    fx.put(&kit.join("hooks/hooks.json"), hooks.to_string().as_bytes());
    press(&mut rt, FOREIGN_IMPORT_KEY);
    assert_eq!((error(&rt), desk.installed_count()), (None, 1), "nothing of the plugin is there");
    assert_eq!((given(&desk, "skill"), given(&desk, "command")), (vec!["notes".into()], Vec::new()));
    let now = row(&rt);
    let changed = Message::CustomizationForeignFailChanged.into();
    assert_eq!((now.failure.as_ref(), &now.status, now.selected), (Some(&changed), &ForeignRowStatus::New, true));
    assert_eq!(says(&now), ["会自动运行：1 个 hooks"]);
    assert_eq!(status(&rt, "notes"), ForeignRowStatus::Imported);

    press(&mut rt, FOREIGN_IMPORT_KEY);
    assert_eq!((error(&rt), desk.installed_count(), props_of(&rt).dialog), (None, 2, None));
    assert_eq!(given(&desk, "command"), ["feature-dev"]);
    open_foreign_import(&mut rt);
    assert_eq!(status(&rt, "feature-dev"), ForeignRowStatus::Imported);
}

/// A plugin that brings code has a press of its own, which leads to the question a plugin from a folder has: what it is
/// and that its code runs. Until the user allows that there is nothing of it, and to say no leaves the list as it was.
#[test]
fn a_plugin_with_code_is_shown_and_asked_about_before_anything_of_it_is_there() {
    let (fx, desk) = (ForeignFixture::new("takeover-code"), Desk::new("takeover-code"));
    let guard = fx.home.join(".claude/plugins/cache/official/guard/2.0.0");
    let installs = json!({ "version": 2, "plugins": {
        "guard@official": [{ "scope": "user", "installPath": guard, "version": "2.0.0" }],
    } });
    fx.put(&fx.home.join(".claude/plugins/installed_plugins.json"), installs.to_string().as_bytes());
    fx.put(&guard.join("package.json"), br#"{ "name": "guard", "version": "2.0.0", "main": "./index.js" }"#);
    fx.put(&guard.join("index.js"), b"export default async () => ({})\n");
    fx.put(&fx.home.join(".claude/skills/notes/SKILL.md"), skill("notes", "Note it.").as_bytes());

    let mut rt = desk.start_with_foreign(&fx.project_a, fx.env(BTreeMap::new()));
    press(&mut rt, "app/customize-packages");
    open_foreign_import(&mut rt);
    let index = at(&rt, "guard");
    assert_eq!(status(&rt, "guard"), ForeignRowStatus::OwnCode { is_changed: false });
    assert!(page(&rt).component::<Checkbox>(&foreign_check_key(index)).is_none());
    // The others go without it.
    press(&mut rt, FOREIGN_IMPORT_KEY);
    assert_eq!((error(&rt), desk.installed_count(), given(&desk, "skill")), (None, 1, vec!["notes".into()]));

    open_foreign_import(&mut rt);
    let add = foreign_add_key(at(&rt, "guard"));
    press(&mut rt, &add);
    let asks = |rt: &Runtime<WindowShell>| {
        page(rt).component::<ConsentDialog>(CONSENT_KEY).map(|asked| asked.items.is_empty())
    };
    assert_eq!((asks(&rt), desk.installed_count()), (Some(false), 1));
    assert!(!desk.published().to_string().contains("guard"));
    press(&mut rt, "customization/consent:deny");
    assert_eq!((asks(&rt), desk.installed_count(), error(&rt)), (None, 1, None));
    assert!(page(&rt).component::<Dialog>("customization/import").is_some(), "the list is still there");

    press(&mut rt, &add);
    press(&mut rt, "customization/consent:allow");
    assert_eq!((error(&rt), desk.installed_count()), (None, 2));
    assert!(page(&rt).find(&add).is_none(), "it is there");
    let props = props_of(&rt);
    let package = props.installed.iter().find(|package| package.about.name == "guard").unwrap();
    assert!(package.runs_code && !package.is_from_catalog);
    press(&mut rt, FOREIGN_RESCAN_KEY);
    assert_eq!(status(&rt, "guard"), ForeignRowStatus::Imported);
}
