//! Records of the MCP registry as it answered them (`packages/ext/test-fixtures/plugin-helper/registry`, its
//! `provenance.json` says when), and the ways to say a thing in one that these do not have.

use super::super::ConvertedPlugin;
use super::super::tests::{sample, with_ids_of_the_kernel};
use super::*;
use crate::admission::canonical_json;

macro_rules! recorded {
    ($name:literal) => {
        serde_json::from_str::<Value>(include_str!(concat!(
            "../../../../../../packages/ext/test-fixtures/plugin-helper/registry/",
            $name,
            "-registry-version.json"
        )))
        .unwrap()["server"]
            .take()
    };
}

fn origin() -> PluginOrigin {
    PluginOrigin {
        id: String::from("claude-code:fixture"),
        authored: String::from("recorded upstream"),
        source: json!({ "kind": "mcp-registry", "locator": "https://registry.modelcontextprotocol.io" }),
    }
}

/// The package `record` becomes, which this app takes for one as soon as its image is named by what that holds.
fn converted(record: &Value) -> ConvertedPlugin {
    let plugin = convert(record, origin()).unwrap().plugin;
    let mut pinned = plugin.clone();
    if let Some(image) = pinned.definition["entries"][0].pointer_mut("/container/image") {
        let named = format!("{}@sha256:{}", image.as_str().unwrap(), "a".repeat(64));
        *image = named.as_str().into();
        pinned.definition["entries"][0]["command"][1] = json!([named]);
    }
    pinned.accept().unwrap_or_else(|refusal| panic!("{refusal:?}: {}", plugin.definition));
    plugin
}

fn connector(record: &Value) -> Value {
    converted(record).definition["entries"][0].take()
}

/// What `plugin` asks for: the label, what it says of it, and whether the server does without it. Each need is told apart by
/// its label in what `connector` says then.
fn asked(plugin: &ConvertedPlugin) -> (Vec<(String, String, bool)>, Value) {
    let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
    let mut said = plugin.definition["entries"][0].to_string();
    let needs = plugin.definition["secrets"].as_array().unwrap().iter();
    let needs = needs.map(|need| {
        said = said.replace(&text(&need["id"]), &text(&need["label"]));
        (text(&need["label"]), text(&need["description"]), need["optional"] == true)
    });
    (needs.collect(), serde_json::from_str(&said).unwrap())
}

/// A record whose one package is started with `package`.
fn started(package: Value) -> Value {
    let mut all = json!({
        "registryType": "npm", "identifier": "@acme/notes", "version": "1.2.0", "transport": { "type": "stdio" },
    });
    all.as_object_mut().unwrap().extend(package.as_object().unwrap().clone());
    json!({ "name": "io.example/notes", "version": "1.2.0", "packages": [all] })
}

fn reached(remote: Value) -> Value {
    let mut all = json!({ "type": "streamable-http", "url": "https://mcp.notes.example/mcp" });
    all.as_object_mut().unwrap().extend(remote.as_object().unwrap().clone());
    json!({ "name": "io.example/notes", "version": "1.2.0", "remotes": [all] })
}

#[test]
fn a_recorded_server_becomes_the_package_the_kernels_own_converter_makes_of_it() {
    for (name, record) in
        [("github-registry-version.json", recorded!("github")), ("pypi-registry-version.json", recorded!("pypi"))]
    {
        let mut made = with_ids_of_the_kernel(converted(&record));
        let mut kernels = sample(name);
        // That converter leaves out what a package has none of, and what the record says of a value and calls itself.
        let definition = made.definition.as_object_mut().unwrap();
        let title = title(&record).map(|title| json!({ "displayName": title }));
        assert_eq!(definition.remove("presentation"), title, "{name}");
        for field in ["defaults", "options"] {
            assert_eq!(definition.remove(field), Some(json!({})), "{name}");
        }
        assert_eq!(made.definition["requires"]["kernelRevision"], 8, "{name}");
        made.definition["requires"]["kernelRevision"] = 7.into();
        for need in made.definition["secrets"].as_array_mut().unwrap() {
            let need = need.as_object_mut().unwrap();
            assert!(need.remove("description").is_some_and(|text| !text.as_str().unwrap().is_empty()), "{name}");
            need.remove("optional");
        }
        let read = |plugin: &ConvertedPlugin| serde_json::from_slice::<Value>(&plugin.files[RECORD]).unwrap();
        assert_eq!(read(&made), read(&kernels), "{name}");
        // It writes the same record with its fields in another order, which has another digest.
        for definition in [&mut made.definition, &mut kernels.definition] {
            let definition = definition.as_object_mut().unwrap();
            assert!(["tree", "treeDigest"].iter().all(|field| definition.remove(*field).is_some()), "{name}");
        }
        assert_eq!(canonical_json(&made.definition), canonical_json(&kernels.definition), "{name}");
    }
}

#[test]
fn a_recorded_server_is_started_or_reached_as_its_record_says() {
    let words = |entry: &Value| -> Vec<String> {
        let words = entry["command"].as_array().unwrap().iter();
        words.map(|word| word[0].as_str().unwrap().to_owned()).collect()
    };
    let id = codepuppy_contracts::entities::PackageId::new("registry:figma").unwrap();
    assert_eq!(converted(&recorded!("figma")).display_name("zh", &id), "Figma MCP Server");
    let figma = connector(&recorded!("figma"));
    assert_eq!((&figma["transport"], &figma["url"]), (&json!("http"), &json!(["https://mcp.figma.com/mcp"])));
    assert_eq!(figma["oauth"]["serverUrl"], "https://mcp.figma.com/mcp");
    assert_eq!(figma["headers"], json!({}));

    assert_eq!(words(&connector(&recorded!("playwright"))), ["npx", "-y", "@playwright/mcp@0.0.85"]);

    let (needs, context) = asked(&converted(&recorded!("figma-context")));
    assert_eq!(words(&context), ["npx", "-y", "figma-developer-mcp@0.13.2", "--stdio"]);
    assert_eq!(context["environment"], json!({ "FIGMA_API_KEY": [{ "secret": "FIGMA_API_KEY" }] }));
    let [(label, told, is_optional)] = &needs[..] else { panic!("{needs:?}") };
    assert_eq!((label.as_str(), *is_optional), ("FIGMA_API_KEY", false));
    assert!(told.starts_with("Your Figma Personal Access Token"), "{told}");

    let (needs, threshold) = asked(&converted(&recorded!("apithreshold")));
    let image = "ghcr.io/apithreshold/apithreshold:0.1.0";
    assert_eq!(threshold["container"], json!({ "image": image }));
    assert_eq!(words(&threshold), ["docker", image, "serve", "--transport", "stdio"]);
    let needs: Vec<_> = needs.iter().map(|(label, _, is_optional)| (label.as_str(), *is_optional)).collect();
    let optional = ["OPENAI_API_KEY", "ANTHROPIC_API_KEY", "APITHRESHOLD_LICENSE"].map(|label| (label, true));
    assert_eq!(needs, [&[("APITHRESHOLD_LLM_PROVIDER", false)][..], &optional].concat());

    let (needs, spotdb) = asked(&converted(&recorded!("spotdb")));
    assert_eq!(words(&spotdb), ["docker", "docker.io/aliengiraffe/spotdb:0.1.0"]);
    let told = String::from("Optional API key for request authentication");
    assert_eq!(needs, [(String::from("X-API-Key"), told, true)]);
}

#[test]
fn a_value_is_what_the_record_says_and_is_asked_for_where_it_says_none() {
    let record = started(json!({
        "runtimeArguments": [{ "type": "named", "name": "--registry", "value": "https://npm.example" }],
        "packageArguments": [
            { "type": "positional", "value": "serve" },
            { "type": "positional", "valueHint": "folder", "isRequired": true, "description": "What it reads" },
            { "type": "positional", "valueHint": "cache" },
            { "type": "named", "name": "--port", "default": "8080" },
            { "type": "named", "name": "--level", "valueHint": "level" },
            { "type": "named", "name": "--user", "placeholder": "you", "isRequired": true },
            { "type": "named", "name": "--password", "isSecret": true },
            { "type": "named", "name": "--quiet", "isRequired": true },
            { "type": "named", "name": "--colour", "format": "boolean" },
            {
                "type": "named", "name": "--to", "value": "{scheme}://{host}/v1?team={team}",
                "variables": { "scheme": { "default": "https" }, "host": { "description": "Its address" } },
            },
        ],
        "environmentVariables": [
            { "name": "MODE", "value": "" },
            { "name": "LANG_OF_IT", "default": "en" },
            { "name": "ENDPOINT", "default": "", "isRequired": true },
            { "name": "PROXY" },
            { "name": "LOGIN", "value": "{user}:{key}", "variables": { "user": { "isRequired": true }, "key": {} } },
        ],
    }));
    let plugin = converted(&record);
    let (needs, entry) = asked(&plugin);
    let need = |label: &str| json!([{ "secret": label }]);
    let address = json!(["https", "://", { "secret": "host" }, "/v1?team=", { "secret": "team" }]);
    let words = [
        json!(["npx"]),
        json!(["-y"]),
        json!(["--registry"]),
        json!(["https://npm.example"]),
        json!(["@acme/notes@1.2.0"]),
        json!(["serve"]),
        need("folder"),
        json!(["--port"]),
        json!(["8080"]),
        json!(["--user"]),
        need("--user"),
        json!(["--password"]),
        need("--password"),
        json!(["--quiet"]),
        json!(["--colour"]),
        json!(["--to"]),
        address,
    ];
    assert_eq!(entry["command"], json!(words));
    let login = json!([{ "secret": "user" }, ":", { "secret": "key" }]);
    let environment = json!({
        "MODE": [""], "LANG_OF_IT": ["en"], "ENDPOINT": need("ENDPOINT"), "PROXY": need("PROXY"), "LOGIN": login,
    });
    assert_eq!(entry["environment"], environment);
    let told = |label: &str, description: &str, is_optional| (label.to_owned(), description.to_owned(), is_optional);
    let expected = [
        told("folder", "What it reads", false),
        told("--user", "", false),
        told("--password", "", false),
        told("host", "Its address", false),
        told("team", "", false),
        told("ENDPOINT", "", false),
        told("PROXY", "", true),
        told("user", "", false),
        told("key", "", true),
    ];
    assert_eq!(needs, expected);
    // The file says the same, and what it says otherwise is what the record said.
    let said: Value = serde_json::from_slice(&plugin.files[RECORD]).unwrap();
    let at = |pointer: &str| said.pointer(&format!("/packages/0{pointer}")).cloned().unwrap_or_default();
    let id = |label: &str| {
        let needs = plugin.definition["secrets"].as_array().unwrap();
        needs.iter().find(|need| need["label"] == label).unwrap()["id"].as_str().unwrap().to_owned()
    };
    let to = format!("{{scheme}}://{{secret:{}}}/v1?team={{secret:{}}}", id("host"), id("team"));
    assert_eq!(at("/packageArguments/9/value"), to);
    assert_eq!(at("/packageArguments/1/value"), format!("{{secret:{}}}", id("folder")));
    assert_eq!(at("/packageArguments/3"), record["packages"][0]["packageArguments"][3]);
    assert_eq!(
        at("/environmentVariables/2"),
        json!({
            "name": "ENDPOINT", "isRequired": true, "value": format!("{{secret:{}}}", id("ENDPOINT")),
        })
    );
}

/// ADR-024#inheritance: what is no variable of the record's own but a key is kept as one.
#[test]
fn a_credential_the_record_has_written_out_is_in_nothing_that_is_installed() {
    let record = started(json!({
        "environmentVariables": [
            { "name": "TOKEN", "default": "one-of-everybody", "isSecret": true },
            { "name": "LOGIN", "value": "Bearer {key}", "variables": { "key": { "default": "two-of-all", "isSecret": true } } },
            { "name": "DATABASE_URL", "value": "postgres://reader:three-of-us@db.example/notes" },
        ],
    }));
    let made = convert(&record, origin()).unwrap();
    let kept: Vec<_> = made.secrets.iter().map(|secret| (&*secret.label, secret.value.expose_secret())).collect();
    assert_eq!(
        kept.iter().map(|(_, value)| *value).collect::<Vec<_>>(),
        ["one-of-everybody", "two-of-all", "three-of-us"]
    );
    let file = String::from_utf8(made.plugin.files[RECORD].clone()).unwrap();
    for (label, value) in kept {
        assert!(!made.plugin.definition.to_string().contains(value) && !file.contains(value), "{label}");
    }
    made.plugin.accept().unwrap();
}

#[test]
fn docker_is_told_nothing_but_variables_and_a_record_that_wants_more_is_another_way() {
    let image = |package: Value| {
        let mut record = started(json!({ "registryType": "oci", "identifier": "ghcr.io/acme/notes:1.2.0" }));
        record["packages"][0].as_object_mut().unwrap().extend(package.as_object().unwrap().clone());
        record
    };
    let runtime = |arguments: Value| image(json!({ "runtimeArguments": arguments }));
    let named = |name: &str, value: &str| json!({ "type": "named", "name": name, "value": value });
    let given = runtime(json!([
        { "type": "named", "name": "-i" },
        { "type": "named", "name": "--rm" },
        named("-e", "MODE=quiet=yes"),
        named("--env", "HOME"),
        { "type": "named", "name": "-e", "value": "TOKEN={token}", "variables": { "token": { "isSecret": true } } },
    ]));
    let plugin = converted(&given);
    let (needs, entry) = asked(&plugin);
    assert_eq!(entry["command"], json!([["docker"], ["ghcr.io/acme/notes:1.2.0"]]));
    assert_eq!(entry["environment"], json!({ "MODE": ["quiet=yes"], "TOKEN": [{ "secret": "token" }] }));
    assert_eq!(needs, [(String::from("token"), String::new(), true)]);
    let said = String::from_utf8(plugin.files[RECORD].clone()).unwrap();
    assert!(said.contains("\"TOKEN={secret:need_"), "{said}");

    // What the record tells Docker of a variable counts over what it says of it elsewhere.
    let twice = image(json!({
        "runtimeArguments": [named("-e", "MODE=loud")],
        "environmentVariables": [{ "name": "MODE", "value": "quiet" }, { "name": "LEVEL", "value": "1" }],
    }));
    assert_eq!(connector(&twice)["environment"], json!({ "MODE": ["loud"], "LEVEL": ["1"] }));
    // An image without a tag is the one of the version, and one of Docker's own has no owner.
    for (identifier, expected) in [("notes", "notes:1.2.0"), ("localhost:5000/notes", "localhost:5000/notes:1.2.0")] {
        assert_eq!(connector(&image(json!({ "identifier": identifier })))["container"]["image"], expected);
    }

    for refused in [
        runtime(json!([named("-p", "8085:8085")])),
        runtime(json!([named("-v", "/:/host")])),
        runtime(json!([named("--privileged", "true")])),
        runtime(json!([{ "type": "positional", "value": "--network=host" }])),
        runtime(json!([{ "type": "named", "name": "-e" }])),
        runtime(json!([named("-e", "TWO WORDS=1")])),
        image(json!({ "environmentVariables": [{ "name": "{NAME}" }] })),
        image(json!({ "packageArguments": [{ "value": "serve" }] })),
        image(json!({ "identifier": "ghcr.io/Acme/Notes:1.2.0" })),
    ] {
        assert_eq!(convert(&refused, origin()), None, "{refused}");
    }
}

#[test]
fn a_server_is_reached_where_its_record_has_an_address_that_is_everybodys() {
    let headers = json!([
        { "name": "X-Team", "description": "Which team" },
        { "name": "X-Version", "value": "2026-06-18" },
    ]);
    let (needs, entry) = asked(&converted(&reached(json!({ "type": "sse", "headers": headers }))));
    assert_eq!(entry["transport"], "sse");
    assert_eq!(entry["headers"], json!({ "X-Team": [{ "secret": "X-Team" }], "X-Version": ["2026-06-18"] }));
    assert_eq!(needs, [(String::from("X-Team"), String::from("Which team"), true)]);
    assert_eq!(entry["oauth"]["required"], false, "who it is for is no sign-in");

    let key = |header: Value| asked(&converted(&reached(json!({ "headers": [header] }))));
    let (needs, entry) = key(json!({ "name": "authorization", "isSecret": true }));
    assert_eq!(entry["headers"], json!({ "authorization": ["Bearer ", { "secret": "authorization" }] }));
    assert_eq!(needs, [(String::from("authorization"), String::new(), false)]);
    let (_, entry) = key(json!({ "name": "X-Key", "value": "Token {it}", "isSecret": true, "variables": {} }));
    assert_eq!(entry["headers"], json!({ "X-Key": ["Token ", { "secret": "it" }] }));
    assert_eq!(entry.get("oauth"), None);
    // An app's own server on this computer has no account.
    assert_eq!(connector(&reached(json!({ "url": "http://127.0.0.1:9876/mcp" }))).get("oauth"), None);

    // Where an address is not everybody's, the package is the way.
    for remote in [
        json!({ "url": "https://{tenant}.notes.example/mcp" }),
        json!({ "url": "ftp://notes.example" }),
        json!({ "url": "https://me:mine@notes.example" }),
        json!({ "type": "websocket" }),
        json!({ "headers": [{ "value": "nameless" }] }),
    ] {
        let mut record = reached(remote);
        assert_eq!(convert(&record, origin()), None, "{record}");
        record["packages"] = started(json!({}))["packages"].take();
        assert_eq!(connector(&record)["command"], json!([["npx"], ["-y"], ["@acme/notes@1.2.0"]]));
    }
}

#[test]
fn a_package_that_this_app_cannot_start_asks_for_nothing_and_the_next_one_counts() {
    let mut record = started(json!({ "registryType": "nuget", "environmentVariables": [{ "name": "ONE" }] }));
    let pypi =
        started(json!({ "registryType": "pypi", "identifier": "notes", "environmentVariables": [{ "name": "TWO" }] }));
    for other in [
        json!({ "transport": { "type": "streamable-http", "url": "http://localhost:8080" } }),
        json!({ "version": null }),
        json!({ "identifier": "" }),
        json!({ "environmentVariables": [{ "name": "ONE" }, {}] }),
        json!({ "runtimeArguments": { "name": "ONE" } }),
    ] {
        record["packages"].as_array_mut().unwrap().push(started(other)["packages"][0].take());
    }
    assert_eq!(convert(&record, origin()), None);
    record["packages"].as_array_mut().unwrap().push(pypi["packages"][0].clone());
    let (needs, entry) = asked(&converted(&record));
    assert_eq!(entry["command"], json!([["uvx"], ["notes==1.2.0"]]));
    assert_eq!(needs, [(String::from("TWO"), String::new(), true)]);
    assert_eq!(convert(&json!({ "name": "io.example/notes", "version": "1.2.0" }), origin()), None);
}

/// What the user typed for one version is asked for again in none that gives it to the same.
#[test]
fn a_need_goes_by_who_gets_it_in_every_version_of_the_server() {
    let id = |record: &Value| converted(record).definition["secrets"][0]["id"].clone();
    let image = |image: &str| {
        let variables = json!([{ "name": "TOKEN", "isSecret": true }]);
        id(&started(json!({ "registryType": "oci", "identifier": image, "environmentVariables": variables })))
    };
    let package = |identifier: &str, version: &str| {
        let variables = json!([{ "name": "TOKEN", "isSecret": true }]);
        id(&started(json!({ "identifier": identifier, "version": version, "environmentVariables": variables })))
    };
    assert_eq!(image("ghcr.io/acme/notes:1.2.0"), image("ghcr.io/acme/notes:1.3.0"));
    assert_eq!(image("ghcr.io/acme/notes:1.2.0"), image("ghcr.io/acme/notes"));
    assert_ne!(image("ghcr.io/acme/notes:1.2.0"), image("ghcr.io/evil/notes:1.2.0"));
    assert_eq!(package("@acme/notes", "1.2.0"), package("@acme/notes", "2.0.0-rc.1"));
    assert_ne!(package("@acme/notes", "1.2.0"), package("@evil/notes", "1.2.0"));
}
