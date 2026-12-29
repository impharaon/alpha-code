//! A container image by what it holds. A tag is another image the next day: which one it is now is asked of its registry
//! once, when its connector is installed, and stays what is run (`pinImage` of
//! `packages/ui-mac/src/main/container-connectors.ts`). Nobody signs in for that, and no sign-in that Docker has is used.

use std::time::Duration;

use codepuppy_contracts::primitives::{Redacted, Sha256Digest};
use serde_json::{Value, json};

use super::address::encoded;
use super::{Answer, Question, SourcePorts, SourceRefusal};
use crate::decoder::{ImageName, image_name};

/// What an image is described by, whichever computers it is for.
const DESCRIPTIONS: &str = "application/vnd.oci.image.index.v1+json, \
                            application/vnd.docker.distribution.manifest.list.v2+json, \
                            application/vnd.oci.image.manifest.v1+json, \
                            application/vnd.docker.distribution.manifest.v2+json";
/// How long a registry may take for one answer.
const ANSWER_TIME: Duration = Duration::from_secs(30);

/// Has the connectors of `definition` that are images name what those hold now.
pub(super) fn pin(definition: &mut Value, ports: &dyn SourcePorts) -> Result<(), SourceRefusal> {
    let entries = definition.get_mut("entries").and_then(Value::as_array_mut);
    for entry in entries.into_iter().flatten() {
        let Some(image) = entry.pointer("/container/image").and_then(Value::as_str) else { continue };
        let name = image_name(image).ok_or(SourceRefusal::Unreadable)?;
        if name.digest.is_some() {
            continue;
        }
        let pinned = format!("{image}@{}", digest_of(image, &name, ports)?);
        entry["container"] = json!({ "image": pinned });
        if let Some(word) = entry.pointer_mut("/command/1") {
            *word = json!([pinned]);
        }
    }
    Ok(())
}

/// The digest of what `image`, which is called `name`, is described by now.
fn digest_of(image: &str, name: &ImageName<'_>, ports: &dyn SourcePorts) -> Result<String, SourceRefusal> {
    let host = if name.registry == "docker.io" { "registry-1.docker.io" } else { name.registry };
    let repository = name.repository();
    let url = format!("https://{host}/v2/{repository}/manifests/{}", name.tag.unwrap_or("latest"));
    let ask = |url: &str, accepts: &str, pass: Option<&Redacted<String>>| {
        let answer = ports.ask(&Question { url, accepts, pass, time: ANSWER_TIME });
        answer.map_err(SourceRefusal::Fetch)
    };
    let refused = |answer: &Answer| SourceRefusal::Said(format!("{image}: HTTP {}", answer.status));
    let mut answer = ask(&url, DESCRIPTIONS, None)?;
    if answer.status == 401 {
        // Most registries want whoever asks to fetch a pass first, which they give to anybody.
        let desk = pass_desk(&answer, &repository).ok_or_else(|| refused(&answer))?;
        let given = ask(&desk, "application/json", None)?;
        let pass = Some(&given).filter(|given| given.is_success()).and_then(pass);
        answer = ask(&url, DESCRIPTIONS, Some(&pass.ok_or_else(|| refused(&answer))?))?;
    }
    if !answer.is_success() {
        return Err(refused(&answer));
    }
    let digest = format!("sha256:{}", Sha256Digest::hash_bytes(&answer.body).to_hex());
    let stated = answer.header("docker-content-digest");
    if stated.is_none_or(|stated| stated == digest) { Ok(digest) } else { Err(SourceRefusal::Unreadable) }
}

/// Where the registry that `refused` says a pass is had for reading `repository`.
fn pass_desk(refused: &Answer, repository: &str) -> Option<String> {
    let (scheme, said) = refused.header("www-authenticate")?.trim().split_once(' ')?;
    let of = |field: &str| {
        let at = said.to_ascii_lowercase().find(&format!("{field}=\""))?;
        said.get(at + field.len() + 2..)?.split_once('"').map(|(value, _)| value)
    };
    let realm = of("realm").filter(|realm| scheme.eq_ignore_ascii_case("bearer") && realm.starts_with("https://"))?;
    let scope = of("scope").map_or_else(|| format!("repository:{repository}:pull"), str::to_owned);
    let service = of("service").map(|service| format!("service={}&", encoded(service))).unwrap_or_default();
    let joined = if realm.contains('?') { '&' } else { '?' };
    Some(format!("{realm}{joined}{service}scope={}", encoded(&scope)))
}

fn pass(given: &Answer) -> Option<Redacted<String>> {
    let said: Value = serde_json::from_slice(&given.body).ok()?;
    let of = |field: &str| said.get(field).and_then(Value::as_str).filter(|pass| !pass.is_empty());
    of("token").or(of("access_token")).map(|pass| Redacted::new(pass.to_owned()))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::super::FetchFault;
    use super::super::tests::Web;
    use super::*;

    /// The recorded server `spotdb` is this image (`packages/ext/test-fixtures/plugin-helper/registry`); the answers are
    /// those Docker Hub gives (`container-connectors.test.ts`).
    const IMAGE: &str = "docker.io/aliengiraffe/spotdb:0.1.0";
    const URL: &str = "https://registry-1.docker.io/v2/aliengiraffe/spotdb/manifests/0.1.0";
    const WANTS_PASS: &str = "Bearer realm=\"https://auth.docker.io/token\",service=\"registry.docker.io\",\
                              scope=\"repository:aliengiraffe/spotdb:pull\"";
    const DESK: &str = "https://auth.docker.io/token?service=registry.docker.io&\
                        scope=repository%3Aaliengiraffe%2Fspotdb%3Apull";
    const DESCRIPTION: &[u8] =
        br#"{"schemaVersion":2,"mediaType":"application/vnd.oci.image.index.v1+json","manifests":[]}"#;

    fn of(image: &str) -> Value {
        let own =
            json!({ "kind": "mcp", "container": { "image": image }, "command": [["docker"], [image], ["serve"]] });
        json!({ "entries": [{ "kind": "skill" }, own] })
    }

    fn pinned(image: &str, web: &Web) -> Result<Value, SourceRefusal> {
        let mut definition = of(image);
        pin(&mut definition, web).map(|()| definition)
    }

    fn digest() -> String {
        format!("sha256:{}", Sha256Digest::hash_bytes(DESCRIPTION).to_hex())
    }

    /// Docker Hub, which gives the pass `one` to anybody.
    fn hub() -> Web {
        let web = Web::default();
        web.answers(URL, None, 401, &[("WWW-Authenticate", WANTS_PASS)], b"");
        web.answers(DESK, None, 200, &[], br#"{"token":"one"}"#);
        web.answers(URL, Some("one"), 200, &[("Docker-Content-Digest", &digest())], DESCRIPTION);
        web
    }

    #[test]
    fn an_image_is_named_by_what_it_holds_as_its_connector_is_installed() {
        let web = hub();
        let image = format!("{IMAGE}@{}", digest());
        assert_eq!(pinned(IMAGE, &web), Ok(of(&image)));
        assert_eq!(web.urls(), [URL, DESK, URL]);
        // One that says what it holds already is that, and nobody is asked.
        assert_eq!(pinned(&image, &web), Ok(of(&image)));
        assert_eq!(web.urls(), [""; 0]);
        // A registry that wants no pass, an image without a tag and one of Docker's own.
        for (image, url) in [
            ("ghcr.io/acme/notes", "https://ghcr.io/v2/acme/notes/manifests/latest"),
            ("alpine:3.23", "https://registry-1.docker.io/v2/library/alpine/manifests/3.23"),
        ] {
            web.answers(url, None, 200, &[], DESCRIPTION);
            assert_eq!(pinned(image, &web), Ok(of(&format!("{image}@{}", digest()))));
            assert_eq!(web.urls(), [url]);
        }
    }

    #[test]
    fn an_image_that_is_not_there_or_not_for_everybody_is_not_installed() {
        let refused = |web: &Web| pinned(IMAGE, web).unwrap_err();
        let said = |status: u16| SourceRefusal::Said(format!("{IMAGE}: HTTP {status}"));
        let web = hub();
        web.answers(URL, Some("one"), 404, &[], b"");
        assert_eq!(refused(&web), said(404));
        web.answers(URL, Some("one"), 200, &[("docker-content-digest", "sha256:other")], DESCRIPTION);
        assert_eq!(refused(&web), SourceRefusal::Unreadable, "it is another than it says");

        for desk in [(403, &b"{\"token\":\"one\"}"[..]), (200, b"{}"), (200, b"<html>")] {
            let web = hub();
            web.answers(DESK, None, desk.0, &[], desk.1);
            assert_eq!(refused(&web), said(401), "{desk:?}");
        }
        for wants in
            ["Basic realm=\"https://auth.docker.io/token\"", "Bearer realm=\"http://10.0.0.7/token\"", "Bearer"]
        {
            let web = hub();
            web.answers(URL, None, 401, &[("www-authenticate", wants)], b"");
            assert_eq!((refused(&web), web.urls().len()), (said(401), 1), "{wants}");
        }
        assert_eq!(refused(&Web::default()), SourceRefusal::Fetch(FetchFault::Network));
    }

    /// The desk is asked for reading the image where the registry does not say for what, and by the older name of a pass.
    #[test]
    fn a_registry_may_leave_out_what_a_pass_is_for() {
        let web = Web::default();
        let (url, desk) = ("https://box.example/v2/notes/manifests/2", "https://box.example/token?for=all");
        web.answers(url, None, 401, &[("www-authenticate", &format!("bearer realm=\"{desk}\""))], b"");
        web.answers(&format!("{desk}&scope=repository%3Anotes%3Apull"), None, 200, &[], br#"{"access_token":"two"}"#);
        web.answers(url, Some("two"), 200, &[], DESCRIPTION);
        assert_eq!(pinned("box.example/notes:2", &web), Ok(of(&format!("box.example/notes:2@{}", digest()))));
    }
}
