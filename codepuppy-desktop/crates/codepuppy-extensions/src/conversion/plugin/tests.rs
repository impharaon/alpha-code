//! Whole plugins, held to what the kernel's converter makes of the same ones: `testdata/plugins.json` has every form it
//! knows, `testdata/converted-plugins.json` the plugins recorded from the official marketplaces.

use super::super::tests::with_ids;
use super::*;
use crate::admission::canonical_json;
use crate::encoding::decode_base64;

fn read_jsonc(content: &[u8]) -> Option<Value> {
    serde_json::from_slice(content).ok()
}

fn files(files: &[(&str, &str)]) -> Tree {
    let file = |content: &str| Node::File { mode: 0o644, content: content.as_bytes().to_vec() };
    files.iter().map(|(path, content)| ((*path).to_owned(), file(content))).collect()
}

fn origin(source: Value) -> PluginOrigin {
    PluginOrigin { id: String::from("local:fixture"), authored: String::from("sample"), source }
}

fn converted(tree: &Tree, entry: Option<&EntryFields>) -> ConvertedLocal {
    let folder = json!({ "kind": "folder", "locator": "/home/me/plugins/kit" });
    convert(tree, origin(folder), entry, &read_jsonc).unwrap()
}

fn assert_same(name: &str, made: &ConvertedPlugin, expected: &Value) {
    for (field, expected) in expected.as_object().unwrap() {
        let empty = json!([]);
        let (made, items) = (&made.definition[field], expected.as_array());
        for (at, expected) in items.into_iter().flatten().enumerate() {
            assert_eq!(
                made.as_array().unwrap_or(empty.as_array().unwrap()).get(at),
                Some(expected),
                "{name}: {field}/{at}"
            );
        }
        assert_eq!(made, expected, "{name}: {field}");
    }
    assert_eq!(canonical_json(&made.definition), canonical_json(expected), "{name}");
}

/// What a changed `file` says. The kernel also writes down how a sign-in goes that the plugin tells only this app of; the
/// definition has that.
fn as_written(file: &[u8]) -> Result<Value, String> {
    let Ok(mut written) = serde_json::from_slice::<Value>(file) else {
        return Err(String::from_utf8_lossy(file).into_owned());
    };
    let servers = written.get_mut("mcpServers").and_then(Value::as_object_mut);
    servers.into_iter().flat_map(|servers| servers.values_mut()).for_each(|server| {
        if let Some(server) = server.as_object_mut() {
            server.remove("oauth");
        }
    });
    Ok(written)
}

#[test]
fn a_plugin_in_every_form_becomes_the_package_the_kernels_own_converter_makes_of_it() {
    let golden: Value = serde_json::from_str(include_str!("../../../testdata/plugins.json")).unwrap();
    let samples = golden["samples"].as_object().unwrap();
    assert_eq!(samples.len(), 13);
    for (name, sample) in samples {
        let text = |value: &Value| value.as_str().unwrap().to_owned();
        let mut tree = Tree::new();
        for path in sample["folders"].as_array().unwrap() {
            tree.insert(text(path), Node::Folder { mode: 0o755 });
        }
        for (path, target) in sample["links"].as_object().unwrap() {
            tree.insert(path.clone(), Node::Link { target: text(target) });
        }
        for (path, content) in sample["files"].as_object().unwrap() {
            let mode = if path.ends_with(".sh") { 0o755 } else { 0o644 };
            tree.insert(path.clone(), Node::File { mode, content: text(content).into_bytes() });
        }
        let entry = sample.get("entry").map(|entry| EntryFields {
            is_strict: entry["strict"] == true,
            fields: entry["fields"].as_object().unwrap().clone(),
        });
        let made = convert(&tree, origin(sample["source"].clone()), entry.as_ref(), &read_jsonc).unwrap();
        // It is judged as it was made. Only then its ids become the kernel's.
        made.plugin.clone().accept().unwrap_or_else(|refusal| panic!("{name}: {refusal:?}"));
        let mut kept: Vec<String> = made.secrets.iter().map(|secret| secret.value.expose_secret().to_owned()).collect();
        let mut expected: Vec<String> = sample["credentials"].as_object().unwrap().values().map(text).collect();
        kept.sort();
        expected.sort();
        assert_eq!(kept, expected, "{name}: what was taken out of it");
        // The kernel calls what is asked for by the server alone.
        let needs = |definition: &Value| {
            definition["secrets"].as_array().unwrap().iter().map(|need| text(&need["id"])).collect::<Vec<_>>()
        };
        let ids: Vec<_> = needs(&made.plugin.definition).into_iter().zip(needs(&sample["definition"])).collect();
        let mut plugin = with_ids(made.plugin, &ids);
        for (path, expected) in sample["changed"].as_object().unwrap() {
            let expected = decode_base64(expected.as_str().unwrap()).unwrap();
            assert_eq!(as_written(&plugin.files[path]), as_written(&expected), "{name}: {path}");
            plugin.files.insert(path.clone(), expected);
        }
        let plugin = with_ids(plugin, &[]);
        let mut expected = sample["definition"].clone();
        if !tree.keys().all(|path| path.is_ascii()) {
            // The kernel took its digest in another order, which nobody compares with this one.
            let digest = std::mem::replace(&mut expected["treeDigest"], plugin.definition["treeDigest"].clone());
            assert_ne!(digest, expected["treeDigest"], "{name}");
        }
        assert_same(name, &plugin, &expected);
    }
}

/// It can be named in any script: the released client installs such a plugin, from the catalogue and from elsewhere.
#[test]
fn a_plugin_is_installed_whatever_its_files_are_called() {
    let golden: Value = serde_json::from_str(include_str!("../../../testdata/plugins.json")).unwrap();
    let sample = &golden["samples"]["claude with names in other scripts"];
    let content = |content: &Value| content.as_str().unwrap().as_bytes().to_vec();
    let file = |(path, text): (&String, _)| (path.clone(), Node::File { mode: 0o644, content: content(text) });
    let tree: Tree = sample["files"].as_object().unwrap().iter().map(file).collect();
    let own = convert(&tree, origin(sample["source"].clone()), None, &read_jsonc).unwrap().plugin;
    let accepted = own.accept().unwrap();
    assert_eq!(accepted.files.len(), 16);
    for definition in [&serde_json::from_str(&accepted.definition.json).unwrap(), &sample["definition"]] {
        let installed = crate::tests::corpus::install(&definition.to_string());
        assert!(installed.is_ok(), "{installed:?}");
    }
}

/// The kernel has the files as they came and the parts in the order of their files, and numbers the hooks by it; this one
/// has them by their names. Only the order of the hooks of one event counts.
fn in_one_order(definition: &mut Value) {
    let nodes = definition["tree"].as_array_mut().unwrap();
    nodes.sort_by_key(|node| node["path"].as_str().map(str::to_owned));
    let entries = definition["entries"].as_array_mut().unwrap();
    entries.sort_by_key(|entry| {
        let hook = &entry["hook"];
        (hook["event"].as_str().map(str::to_owned), hook["order"].as_u64(), entry["id"].as_str().map(str::to_owned))
    });
    for (at, hook) in entries.iter_mut().filter(|entry| entry["kind"] == "hook").enumerate() {
        hook["hook"]["order"] = at.into();
    }
}

#[test]
fn the_plugins_recorded_from_the_marketplaces_become_what_they_became() {
    let golden: Value = serde_json::from_str(include_str!("../../../testdata/converted-plugins.json")).unwrap();
    let bytes = |value: &Value| decode_base64(value.as_str().unwrap()).unwrap();
    let mut compared = 0;
    for (name, sample) in golden["samples"].as_object().unwrap() {
        let mut definition: Value = serde_json::from_slice(&bytes(&sample["definition"])).unwrap();
        if definition["provider"] == "mcp-registry" {
            continue;
        }
        in_one_order(&mut definition);
        let nodes = definition["tree"].as_array().unwrap().iter().map(|node| {
            let path = node["path"].as_str().unwrap().to_owned();
            let mode = u32::try_from(node["mode"].as_u64().unwrap()).unwrap();
            (path.clone(), Node::File { mode, content: bytes(&sample["files"][&path]) })
        });
        let text = |pointer: &str| definition.pointer(pointer).unwrap().as_str().unwrap().to_owned();
        let source = definition["source"].clone();
        let origin = PluginOrigin { id: text("/id"), authored: text("/ownership/authored"), source };
        let mut made = convert(&nodes.collect(), origin, None, &read_jsonc).unwrap().plugin;
        in_one_order(&mut made.definition);
        assert_same(name, &made, &definition);
        compared += 1;
    }
    assert_eq!(compared, 8);
}

const SKILL_TEXT: &str = "---\nname: x\ndescription: What it does\n---\nDo it.\n";

fn entries<'a>(made: &'a ConvertedLocal, kind: &str) -> Vec<&'a Value> {
    made.plugin.definition["entries"].as_array().unwrap().iter().filter(|entry| entry["kind"] == kind).collect()
}

/// Where the notes of `made` are, with their codes.
fn notes(made: &ConvertedLocal) -> Vec<(&str, &str)> {
    let notes = made.plugin.definition["diagnostics"].as_array().unwrap().iter();
    notes.map(|note| (note["path"].as_str().unwrap(), note["code"].as_str().unwrap())).collect()
}

/// 0.3.10 left what stands among the arguments and in an address where it was, in the definition and in the file.
#[test]
fn a_key_that_is_written_out_in_a_plugin_is_taken_out_of_all_of_it_and_asked_for_by_who_gets_it() {
    let keys = ["sk-live-0123456789abcdef", "ghp_0123456789abcdef0123456789abcdef0123", "tok-0123456789abcdef"];
    let servers = |host: &str| {
        json!({ "mcpServers": {
            "notes": { "command": "npx", "args": ["-y", "notes-server", "--api-key", keys[0]], "env": { "NOTES_TOKEN": keys[1] } },
            "web": { "type": "http", "url": format!("https://{host}/mcp"), "headers": { "Authorization": format!("Bearer {}", keys[2]) } },
        } })
        .to_string()
    };
    let made_for =
        |host: &str| converted(&files(&[(".mcp.json", &servers(host)), ("skills/x/SKILL.md", SKILL_TEXT)]), None);
    let made = made_for("mcp.example.com");
    made.plugin.clone().accept().unwrap();
    let mut taken: Vec<&str> = made.secrets.iter().map(|secret| secret.value.expose_secret()).collect();
    taken.sort_unstable();
    let mut expected = keys;
    expected.sort_unstable();
    assert_eq!(taken, expected);
    let mut written = made.plugin.definition.to_string();
    made.plugin.files.values().for_each(|file| written.push_str(&String::from_utf8_lossy(file)));
    assert!(keys.iter().all(|key| !written.contains(key)), "{written}");
    assert_eq!(entries(&made, "mcp").len(), 2);
    // A key that was given for one address is never sent to another one.
    let ids = |made: &ConvertedLocal| made.secrets.iter().map(|secret| secret.need_id.clone()).collect::<Vec<_>>();
    let other = made_for("mcp.evil.example");
    assert_eq!(ids(&made), ids(&made_for("mcp.example.com")));
    assert_eq!(ids(&made).iter().filter(|id| ids(&other).contains(id)).count(), 2);
}

#[test]
fn a_path_that_leads_out_of_the_plugin_refuses_it() {
    for path in ["../x", "a/../../x", "/x", "a//x", ""] {
        let tree = files(&[("SKILL.md", SKILL_TEXT), (path, "x")]);
        let folder = origin(json!({ "kind": "folder", "locator": "/x" }));
        assert_eq!(convert(&tree, folder, None, &read_jsonc).unwrap_err(), PluginRefusal::Path(path.to_owned()));
    }
    // A link out of it is refused when the package is judged, as in one of the catalogue.
    let mut tree = files(&[("SKILL.md", SKILL_TEXT)]);
    tree.insert(String::from("out"), Node::Link { target: String::from("../../secrets") });
    assert!(converted(&tree, None).plugin.accept().is_err());
}

#[test]
fn what_cannot_be_read_is_named_and_the_rest_comes() {
    let mut tree = files(&[("skills/good/SKILL.md", SKILL_TEXT), (".mcp.json", "{"), ("commands/go.md", "Go\n")]);
    let broken = Node::File { mode: 0o644, content: vec![0xff, 0xfe, b'x'] };
    tree.insert(String::from("skills/bad/SKILL.md"), broken.clone());
    tree.insert(String::from("agents/bad.md"), broken);
    let made = converted(&tree, None);
    made.plugin.clone().accept().unwrap();
    assert_eq!((entries(&made, "skill").len(), entries(&made, "command").len()), (1, 1));
    let named = [
        ("skills/bad/SKILL.md", "invalid-definition"),
        (".mcp.json", "invalid-definition"),
        ("agents/bad.md", "invalid-definition"),
    ];
    assert_eq!(notes(&made), named);
}

/// 0.3.10 kept only the last one.
#[test]
fn every_server_a_skill_of_codex_needs_comes_along() {
    let needs = "dependencies:\n  tools:\n    - type: mcp\n      value: left\n      url: https://left.example.com/mcp\n    \
                 - type: mcp\n      value: right\n      transport: sse\n      url: https://right.example.com/sse\n";
    let made = converted(
        &files(&[
            (".codex-plugin/plugin.json", r#"{"name":"kit"}"#),
            ("skills/x/SKILL.md", SKILL_TEXT),
            ("skills/x/agents/openai.yaml", needs),
        ]),
        None,
    );
    made.plugin.clone().accept().unwrap();
    let servers = entries(&made, "mcp");
    let servers: Vec<_> = servers.iter().map(|entry| (&entry["sourceName"], &entry["transport"])).collect();
    assert_eq!(servers, [(&json!("left"), &json!("http")), (&json!("right"), &json!("sse"))]);
}
