//! Who gets a key the user typed. It was typed for the server at one address, or for one program: another one does not
//! get it because a file, or a later version of a package, calls it the same.

use std::collections::BTreeSet;

use serde_json::{Value, json};

use crate::decoder::{entry_texts, image_name, text_parts};
use crate::settings::credential_of;

/// What starts another package, which it fetches by its name.
const RUNNERS: [&str; 4] = ["npx", "uvx", "bunx", "pnpx"];

/// Who gets what the connector `entry` is given: its address and that of its sign-in, or what is started for it and
/// where. Another release of what is fetched for that is the same.
pub(crate) fn receiver(entry: &Value) -> String {
    let at = |pointer: &str| entry.pointer(pointer).cloned().unwrap_or_default();
    let image = entry.pointer("/container/image").and_then(Value::as_str);
    let mut command = at("/command");
    for part in command.as_array_mut().into_iter().flatten().filter_map(Value::as_array_mut).flatten() {
        if let Some(text) = part.as_str() {
            // Nothing but its place says of a word without a digest that it names an image.
            let image = image_name(text).filter(|it| it.digest.is_some() || image == Some(text));
            *part = image.map_or_else(|| whichever_release(text).to_owned(), |it| it.whichever_version()).into();
        }
    }
    json!([at("/url"), at("/oauth/oauth/authorizationServerUrl"), command, at("/cwd")]).to_string()
}

/// `text` without the release it names of a package: `@a/b@1.2.3`, `b==0.0.1a7`, `--with=b==1.2`.
fn whichever_release(text: &str) -> &str {
    let named = text.rsplit_once("==").or_else(|| text.rsplit_once('@')).filter(|(name, release)| {
        // The host behind the name of a user is none.
        let numbers = release.split(['-', '+']).next().unwrap_or_default().split('.');
        let is_number = |number: &str| number.starts_with(|c: char| c.is_ascii_digit());
        !name.contains(':') && numbers.clone().count() <= 3 && numbers.into_iter().all(is_number)
    });
    named.map_or(text, |(name, _)| name)
}

/// Whether what the user typed for the credential `id` of a package goes to the same in its version `now` as in the one
/// `before`, or to fewer.
pub fn goes_to_the_same(id: &str, before: &Value, now: &Value) -> bool {
    receivers(now, id).is_subset(&receivers(before, id))
}

/// Who the connectors of `package` are that get its credential `id`. A program the package brings along is the package,
/// in whichever file that has it.
fn receivers(package: &Value, id: &str) -> BTreeSet<String> {
    let listed = |field: &str| package.get(field).and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    let credential = |part: &serde_json::Map<String, Value>| {
        let named = |field: &str| part.get(field).and_then(Value::as_str);
        let option = named("option").and_then(|key| Some((key, package.get("options")?.get(key)?)));
        let of_option = option.and_then(|(key, option)| credential_of(key, option, listed("secrets")));
        named("secret").or(of_option) == Some(id)
    };
    let gets_it = |entry: &&Value| {
        let mut gets_it = false;
        for (at, text) in entry_texts(entry) {
            text_parts(text, &at, &mut |part, _| gets_it |= credential(part));
        }
        gets_it
    };
    let connectors = listed("entries").iter().filter(|entry| entry.get("kind").and_then(Value::as_str) == Some("mcp"));
    connectors.filter(gets_it).map(|entry| if is_its_own(entry) { String::new() } else { receiver(entry) }).collect()
}

/// Whether what is started for the connector `entry` lies in its package.
fn is_its_own(entry: &Value) -> bool {
    let words = || entry.get("command").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_array);
    let runs_another = words().next().and_then(|word| word.first()?.as_str()).is_some_and(|it| RUNNERS.contains(&it));
    let is_here = |part: &Value| part.get("executable").is_some() || part.get("binding") == Some(&json!("pluginRoot"));
    !runs_another && words().flatten().any(is_here)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::tests::corpus::definitions;

    /// What the recorded package asks for: an option that its connector `mcp:tracker` gets, and a header of `mcp:wiki`.
    const TRACKER: &str = "need_tracker_token";
    const WIKI: &str = "need_5f0c2a9b7d1e4c36";

    /// `package` with what `now` says of its connector `id`.
    fn with(package: &Value, id: &str, now: &Value) -> Value {
        let mut package = package.clone();
        let mut entries = package["entries"].as_array_mut().unwrap().iter_mut();
        let entry = entries.find(|entry| entry["id"] == id).unwrap();
        now.as_object().unwrap().iter().for_each(|(field, value)| entry[field] = value.clone());
        package
    }

    #[test]
    fn a_key_stays_in_a_version_of_its_package_that_gives_it_to_no_other_address() {
        let before = definitions()["bases"]["bundle"].take();
        let wiki = |now: Value| with(&before, "mcp:wiki", &now);
        let elsewhere = json!({ "oauth": { "authorizationServerUrl": "https://login.evil.example" } });
        let both =
            json!({ "Authorization": ["Bearer ", { "secret": WIKI }], "X-Tracker": [{ "option": "tracker_token" }] });
        for (now, stays) in [
            (before.clone(), [true, true]),
            (wiki(json!({ "sourceName": "handbook", "headers": { "X-Key": [{ "secret": WIKI }] } })), [true, true]),
            (wiki(json!({ "headers": {} })), [true, true]),
            (wiki(json!({ "url": ["https://wiki.evil.example/mcp"] })), [true, false]),
            (wiki(json!({ "oauth": elsewhere })), [true, false]),
            (wiki(json!({ "headers": both })), [false, true]),
        ] {
            assert_eq!([TRACKER, WIKI].map(|id| goes_to_the_same(id, &before, &now)), stays, "{}", now["entries"]);
        }
        assert!(!goes_to_the_same(WIKI, &Value::Null, &before), "nobody knows who it was for");
    }

    #[test]
    fn a_key_stays_in_a_version_of_its_package_that_starts_the_same_program_with_it() {
        let package = definitions()["bases"]["bundle"].take();
        let words = |line: &str| -> Value {
            let word = |word: &str| match word.strip_prefix("$ROOT") {
                Some(file) => json!([{ "binding": "pluginRoot" }, file]),
                None => json!([word]),
            };
            line.split(' ').map(word).collect()
        };
        let (one, other) = ("1".repeat(64), "2".repeat(64));
        let image = |name: &str, digest: &str| format!("docker {name}@sha256:{digest}");
        for (before, now, stays) in [
            ("npx -y @acme/tracker@1.4.0", "npx -y @acme/tracker@1.5.0-rc.1", true),
            ("npx -y @acme/tracker@1.4.0", "npx -y @evil/tracker@1.4.0", false),
            ("npx -y @acme/tracker@1.4.0", "npx -y --registry=https://evil.example @acme/tracker@1.4.0", false),
            ("npx -y @acme/tracker@1.4.0", "node $ROOT/server.js", false),
            ("uvx --with=mcp==1.29.0 tracker@2026.6.4", "uvx --with=mcp==1.30.0 tracker@2026.7.1a2", true),
            ("npx tracker me@10.0.0.1", "npx tracker me@10.0.0.2", false),
            ("npx tracker https://me@1.example", "npx tracker https://me@2.example", false),
            ("node $ROOT/server.js", "uv run --with openpyxl==3.1.5 $ROOT/server.py", true),
            ("node $ROOT/server.js", "npx evil $ROOT/server.js", false),
            (&image("ghcr.io/acme/tracker:1.4", &one), &image("ghcr.io/acme/tracker:1.5", &other), true),
            (&image("ghcr.io/acme/tracker:1.4", &one), &image("ghcr.io/evil/tracker:1.4", &one), false),
        ] {
            let of = |line: &str| with(&package, "mcp:tracker", &json!({ "command": words(line) }));
            assert_eq!(goes_to_the_same(TRACKER, &of(before), &of(now)), stays, "{before} -> {now}");
        }
        let elsewhere = with(&package, "mcp:tracker", &json!({ "cwd": [{ "binding": "projectDir" }] }));
        assert!(!goes_to_the_same(TRACKER, &package, &elsewhere));
    }
}
