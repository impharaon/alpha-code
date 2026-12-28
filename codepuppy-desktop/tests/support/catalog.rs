//! A catalog of the test's own, published where the application asks for one: the documents alpha-web writes
//! (`tests/samples/catalog-v2`, `tests/samples/catalog-channels`), signed with a key of this run. So it can take a
//! package back, which the published samples never do and only the owner of their key could.
#![allow(dead_code, clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::Arc;

use codepuppy_contracts::primitives::Sha256Digest;
use codepuppy_desktop::application::extensions_host::CatalogSource;
use codepuppy_extensions::catalog_trust::TrustRoot;
use codepuppy_platform::{CatalogSignatureVerifier, Ed25519Verifier};
use serde_json::{Value, json};

use crate::entrypoints::Platform;
use crate::packages::{bare, file_node, prefixed, reseal};

/// What the addresses of a catalog begin with.
const ORIGIN: &str = "https://codepuppy.cn/catalog/";
/// The day of these tests ([`crate::entrypoints::NOW`]), and one long after it.
const TODAY: &str = "2026-12-22T00:00:00.000Z";
const EXPIRES: &str = "2027-12-22T00:00:00.000Z";

/// Signs the bodies it is given, with a new key when it is given none.
const SIGNS: &str = r#"
    import { createPrivateKey, createPublicKey, generateKeyPairSync, sign } from "node:crypto"
    import { readFileSync } from "node:fs"
    const { key, bodies } = JSON.parse(readFileSync(0, "utf8"))
    const own = key ? createPrivateKey(key) : generateKeyPairSync("ed25519").privateKey
    console.log(JSON.stringify({
      key: own.export({ type: "pkcs8", format: "pem" }),
      public: createPublicKey(own).export({ type: "spki", format: "der" }).toString("base64"),
      signatures: bodies.map((body) => sign(null, Buffer.from(body), own).toString("base64")),
    }))
"#;

fn signs(key: Option<&str>, bodies: &[&String]) -> Value {
    let mut signer = Command::new("bun");
    let mut signer = signer.args(["-e", SIGNS]).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    let asked = json!({ "key": key, "bodies": bodies }).to_string();
    signer.stdin.take().unwrap().write_all(asked.as_bytes()).unwrap();
    let signed = signer.wait_with_output().unwrap();
    assert!(signed.status.success());
    serde_json::from_slice(&signed.stdout).unwrap()
}

fn digest(body: &[u8]) -> String {
    Sha256Digest::hash_bytes(body).to_hex()
}

/// `files` as a ZIP archive that packs nothing.
fn zip(files: &BTreeMap<&str, &str>) -> Vec<u8> {
    let long = |value: usize| u32::try_from(value).unwrap().to_le_bytes();
    let (mut zip, mut listed) = (Vec::new(), Vec::new());
    for (path, content) in files {
        let sizes = [long(content.len()), long(content.len())].concat();
        let named = [&u16::try_from(path.len()).unwrap().to_le_bytes()[..], &[0; 2]].concat();
        let at = long(zip.len());
        let begins = b"PK\x03\x04\x14\0\0\0\0\0";
        zip.extend([begins, &[0; 8][..], &sizes, &named, path.as_bytes(), content.as_bytes()].concat());
        let head = [b"PK\x01\x02\x14\x03\x14\0\0\0\0\0", &[0; 8][..], &sizes, &named, &[0; 6]].concat();
        let mode = (0o100_644_u32 << 16).to_le_bytes();
        listed.extend([&head, &mode[..], &at, path.as_bytes()].concat());
    }
    let count = u16::try_from(files.len()).unwrap().to_le_bytes();
    let end = [b"PK\x05\x06\0\0\0\0", &count[..], &count, &long(listed.len()), &long(zip.len()), &[0; 2]].concat();
    [zip, listed, end].concat()
}

/// A package a catalog offers, with the ZIP of its files.
pub struct Offer {
    definition: Value,
    zip: Vec<u8>,
}

impl Offer {
    /// `package:<name>`, shown as `title`: its `entries`, and the `files` they are in.
    pub fn new(name: &str, title: &str, entries: Value, files: &[(&str, &str)]) -> Self {
        let files: BTreeMap<_, _> = files.iter().copied().collect();
        let mut tree = BTreeMap::new();
        for (path, content) in &files {
            for (at, _) in path.match_indices('/') {
                tree.insert(&path[..at], json!({ "kind": "directory", "path": path[..at], "mode": 0o755 }));
            }
            tree.insert(path, file_node(path, content.as_bytes()));
        }
        let mut definition = bare(name);
        definition["id"] = json!(format!("package:{name}"));
        definition["presentation"] = json!({ "displayName": title, "category": "dev", "license": "MIT" });
        let runs_code = entries.as_array().unwrap().iter().any(|entry| entry["kind"] == "opencode-plugin");
        definition["risk"] = json!({ "hostCode": runs_code });
        definition["entries"] = entries;
        definition["tree"] = tree.into_values().collect();
        reseal(&mut definition);
        Self { definition, zip: zip(&files) }
    }

    /// Where its files are, below [`ORIGIN`].
    fn path(&self) -> String {
        format!("v2/packages/{}/{}.zip", self.definition["name"].as_str().unwrap(), digest(&self.zip))
    }

    fn listed(&self) -> Value {
        json!({
            "id": self.definition["id"],
            "minKernelRevision": self.definition["requires"]["kernelRevision"],
            "manifest": self.definition,
            "payloadUrl": format!("{ORIGIN}{}", self.path()),
            "payloadSha256": prefixed(&Sha256Digest::hash_bytes(&self.zip)),
            "payloadBytes": self.zip.len(),
        })
    }
}

/// Who publishes the catalog, and what they said of packages so far: nothing of that may ever be missing again.
pub struct Publisher {
    key: String,
    public: String,
    published: Cell<u64>,
    said: RefCell<Vec<Value>>,
}

impl Publisher {
    pub fn new() -> Self {
        let made = signs(None, &[]);
        let text = |field: &str| made[field].as_str().unwrap().to_owned();
        Self { key: text("key"), public: text("public"), published: Cell::new(0), said: RefCell::default() }
    }

    fn root(&self) -> TrustRoot {
        TrustRoot::from_spki_base64(&self.public).unwrap()
    }

    /// This catalog, for a computer that takes the word of nobody else for one.
    pub fn catalog(&self) -> CatalogSource {
        let verifier = Arc::new(CatalogSignatureVerifier::new(Arc::new(Ed25519Verifier)));
        CatalogSource::new(&format!("{ORIGIN}v2"), vec![self.root()], verifier).unwrap()
    }

    /// Takes the package `name` back, with what is published next.
    pub fn takes_back(&self, name: &str) {
        let mut said = self.said.borrow_mut();
        let record = json!({
            "advisoryId": format!("adv-{}", said.len()),
            "catalogId": format!("package:{name}"),
            "reason": "it does what it does not say",
            "publishedAt": TODAY,
            "status": "active",
        });
        said.push(record);
    }

    /// Says that the package `name` was taken back by mistake, with what is published next.
    pub fn was_wrong_about(&self, name: &str) {
        for record in
            self.said.borrow_mut().iter_mut().filter(|record| record["catalogId"] == format!("package:{name}"))
        {
            record["status"] = json!("withdrawn");
            record["withdrawnAt"] = json!(TODAY);
        }
    }

    /// Publishes the next catalog on `platform`. It offers `offers`.
    pub fn publishes(&self, platform: &Platform, offers: &[&Offer]) {
        let sequence = self.published.get() + 1;
        self.published.set(sequence);
        let id = self.root().key_id;
        let document = |schema: &str, own: Value| {
            let mut document = json!({
                "schema": format!("codepuppy.catalog.{schema}.v1"),
                "sequence": sequence,
                "publishedAt": TODAY,
                "expires": EXPIRES,
                "keyId": id.as_str(),
            });
            document.as_object_mut().unwrap().extend(own.as_object().unwrap().clone());
            document.to_string()
        };
        let key = json!({ "keyId": id.as_str(), "publicKey": self.public, "status": "active", "notBefore": TODAY });
        let trust = document("trust", json!({ "keys": [key], "revokedTargets": [] }));
        let advisories = document("advisories", json!({ "records": *self.said.borrow() }));
        let version = format!("2026-12-22.{sequence}");
        let payload = json!({
            "schema": "codepuppy.plugin-catalog.v2",
            "version": version,
            "generatedAt": TODAY,
            "kernelRevision": 9,
            "packages": offers.iter().map(|offer| offer.listed()).collect::<Vec<_>>(),
        });
        let (payload, at) = (payload.to_string(), format!("v2/releases/{version}/catalog.json"));
        let target = json!({
            "catalogVersion": version,
            "sha256": digest(payload.as_bytes()),
            "bytes": payload.len(),
            "url": format!("{ORIGIN}{at}"),
            "sigUrl": format!("{ORIGIN}{at}.sig"),
        });
        let stable = document("channel-metadata", json!({ "channel": "stable", "target": target }));
        let pin = |body: &str| json!({ "sequence": sequence, "sha256": digest(body.as_bytes()) });
        let entries = json!({ "trust": pin(&trust), "advisories": pin(&advisories), "stable": pin(&stable) });
        let snapshot = document("snapshot", json!({ "entries": entries }));
        let channel = |name: &str| format!("v2/channels/{name}.json");
        let documents = [
            (channel("trust"), trust),
            (channel("advisories"), advisories),
            (channel("stable"), stable),
            (channel("snapshot"), snapshot),
            (at, payload),
        ];
        let signed = signs(Some(&self.key), &documents.each_ref().map(|(_, body)| body));
        let mut state = platform.state();
        for ((path, body), signature) in documents.into_iter().zip(signed["signatures"].as_array().unwrap()) {
            state.catalog.insert(format!("{path}.sig"), signature.as_str().unwrap().into());
            state.catalog.insert(path, body.into_bytes());
        }
        state.catalog.extend(offers.iter().map(|offer| (offer.path(), offer.zip.clone())));
    }
}
