//! The cases of the published desktop's own test (`packages/ui-mac/src/main/mcp-skill-consent-host.test.ts`)
//! over its skill `skill://docs/review/SKILL.md`. The digests are what `skillConsentDigest` of
//! `packages/util/src/codepuppy-skill-consent.ts` says of the same skill.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::cell::{Cell, RefCell};

use super::*;

const URI: &str = "skill://docs/review/SKILL.md";
const FIRST: &str = "3eba514b35ef22b4ccf25c28b0f00f1a2a4c65752d7d095a5efe6faf06ef2a93";
const SECOND: &str = "018b304c6c3c3c9f0efc3ea8c4632ddf053430c9180f9a991798814fa09a7500";
const DYNAMIC: &str = "1a20ca9a91f94756e2549377227c0dbb6e7aa860aad9adecc9f22240a51689e8";
const ROOT: &[u8] = b"---\nname: review\ndescription: Reviews a change\n---\nbody\r\n";
const ROOT_SHA256: &str = "83cf6b0f089e1169016fef0fe65171d5c012795385f38f3e2f8661933f9e9a1e";

#[derive(Default)]
struct Ledger {
    rows: RefCell<BTreeMap<SkillKey, Sha256Digest>>,
    broken: Cell<bool>,
}

impl Ledger {
    fn works(&self) -> Result<(), &'static str> {
        if self.broken.get() { Err("the ledger is broken") } else { Ok(()) }
    }
}

impl SkillConsentLedger for Ledger {
    type Error = &'static str;

    fn consented(&self, key: &SkillKey) -> Result<Option<Sha256Digest>, Self::Error> {
        self.works()?;
        Ok(self.rows.borrow().get(key).copied())
    }

    fn record(&self, key: &SkillKey, content: &Sha256Digest) -> Result<(), Self::Error> {
        self.works()?;
        self.rows.borrow_mut().insert(key.clone(), *content);
        Ok(())
    }

    fn withdraw(&self, key: &SkillKey) -> Result<(), Self::Error> {
        self.works()?;
        self.rows.borrow_mut().remove(key);
        Ok(())
    }
}

fn key() -> SkillKey {
    let scope = SkillScope::Project(ProjectId::new("/work/app").unwrap());
    SkillKey { scope, server: String::from("server-key-1"), uri: URI.to_owned() }
}

fn seen(content: SkillContent) -> SeenSkill {
    SeenSkill {
        key: key(),
        server_name: String::from("Docs"),
        name: String::from("review"),
        description: String::from("Reviews a change"),
        content,
    }
}

/// The skill with this root file, its files listed in no particular order.
fn listing(root: &str) -> SeenSkill {
    let file = |uri: &str, body: &str| SkillFile {
        uri: uri.to_owned(),
        digest: Sha256Digest::hash_bytes(body.as_bytes()),
        size: body.len() as u64,
    };
    seen(SkillContent::Listed(vec![file("skill://docs/review/notes.md", "notes"), file(URI, root)]))
}

fn hex(digest: &str) -> Sha256Digest {
    Sha256Digest::parse_hex(digest).unwrap()
}

/// The word of the state, the digest it is about and the revision.
fn told(consent: &SkillConsent) -> (String, Option<String>, u64) {
    let json = consent.state.to_json();
    let text = |name: &str| json.get(name).and_then(Value::as_str).map(str::to_owned);
    (text("state").unwrap(), text("contentSha256"), consent.revision)
}

fn says(state: &str, digest: &str, revision: u64) -> (String, Option<String>, u64) {
    (state.to_owned(), Some(digest.to_owned()), revision)
}

#[test]
fn a_skill_waits_until_the_user_allows_exactly_what_they_were_shown() {
    let (ledger, mut skills) = (Ledger::default(), SkillConsents::default());
    let first = skills.observe(listing("root v1"), &ledger).unwrap();
    assert_eq!(told(&first), says("unapproved", FIRST, 1));
    assert_eq!(
        first.state.to_json(),
        json!({ "state": "unapproved", "binding": { "kind": "static" }, "contentSha256": FIRST })
    );
    let asked = skills.asked();
    assert_eq!(asked.len(), 1);
    assert_eq!((asked[0].content, asked[0].changed, asked[0].revision), (Some(hex(FIRST)), false, 1));

    // Neither other content nor an older look at it is what the user was shown.
    assert_eq!(skills.allow(&key(), &hex(SECOND), 1, &ledger), Err(AnswerRefused::Changed));
    assert_eq!(skills.allow(&key(), &hex(FIRST), 0, &ledger), Err(AnswerRefused::Changed));
    assert!(ledger.rows.borrow().is_empty());

    let allowed = skills.allow(&key(), &hex(FIRST), 1, &ledger).unwrap();
    assert_eq!(told(&allowed), says("approved", FIRST, 2));
    assert_eq!(skills.asked(), []);
    assert_eq!(told(&skills.observe(listing("root v1"), &ledger).unwrap()), says("approved", FIRST, 2));
    // The next run of the app has seen nothing yet and finds the consent again.
    let mut next = SkillConsents::default();
    assert_eq!(next.read(&key(), None, &ledger).unwrap(), NOTHING_SEEN);
    assert_eq!(told(&next.observe(listing("root v1"), &ledger).unwrap()), says("approved", FIRST, 1));
}

#[test]
fn changed_content_ends_the_consent_and_the_old_content_does_not_bring_it_back() {
    let (ledger, mut skills) = (Ledger::default(), SkillConsents::default());
    skills.observe(listing("root v1"), &ledger).unwrap();
    skills.allow(&key(), &hex(FIRST), 1, &ledger).unwrap();
    assert_eq!(told(&skills.observe(listing("root v2"), &ledger).unwrap()), says("changed", SECOND, 3));
    assert!(ledger.rows.borrow().is_empty());
    assert!(skills.asked()[0].changed);
    assert_eq!(told(&skills.read(&key(), None, &ledger).unwrap()), says("changed", SECOND, 3));
    assert_eq!(told(&skills.observe(listing("root v1"), &ledger).unwrap()), says("changed", FIRST, 4));
    assert_eq!(told(&skills.allow(&key(), &hex(FIRST), 4, &ledger).unwrap()), says("approved", FIRST, 5));
}

#[test]
fn a_skill_that_lists_no_files_is_bound_to_the_root_file_that_was_read() {
    let (ledger, mut skills) = (Ledger::default(), SkillConsents::default());
    let listed = skills.read(&key(), Some(seen(SkillContent::Dynamic(None))), &ledger).unwrap();
    assert_eq!((listed.state.to_json(), listed.revision), (json!({ "state": "unapproved" }), 0));
    let asked = skills.asked();
    assert_eq!((asked[0].content, asked[0].name.as_str()), (None, "review"));

    let read = skills.observe(seen(SkillContent::Dynamic(Some(ROOT.to_vec()))), &ledger).unwrap();
    assert_eq!(told(&read), says("unapproved", DYNAMIC, 1));
    let binding = json!({ "kind": "dynamic", "skillMdSha256": ROOT_SHA256, "skillMdByteLength": ROOT.len() });
    assert_eq!(read.state.to_json()["binding"], binding);
    skills.allow(&key(), &hex(DYNAMIC), 1, &ledger).unwrap();
    // Listing it again says nothing new of what it consists of.
    let again = skills.read(&key(), Some(seen(SkillContent::Dynamic(None))), &ledger).unwrap();
    assert_eq!(told(&again), says("approved", DYNAMIC, 2));
}

#[test]
fn a_consent_to_listed_files_ends_when_the_skill_stops_listing_them() {
    let (ledger, mut skills) = (Ledger::default(), SkillConsents::default());
    skills.observe(listing("root v1"), &ledger).unwrap();
    skills.allow(&key(), &hex(FIRST), 1, &ledger).unwrap();
    let now = skills.read(&key(), Some(seen(SkillContent::Dynamic(None))), &ledger).unwrap();
    assert_eq!((now.state, now.revision), (ConsentState::Unbound, 3));
    assert!(ledger.rows.borrow().is_empty());
}

#[test]
fn a_contradiction_ends_the_consent_and_putting_it_off_lasts_until_something_changes() {
    let (ledger, mut skills) = (Ledger::default(), SkillConsents::default());
    assert_eq!(skills.invalidate(&key(), &ledger).unwrap(), NOTHING_SEEN);
    skills.observe(listing("root v1"), &ledger).unwrap();
    skills.put_off(&key(), 1);
    assert_eq!(skills.asked(), []);
    assert!(ledger.rows.borrow().is_empty(), "putting it off decides nothing");
    assert_eq!(told(&skills.invalidate(&key(), &ledger).unwrap()), says("changed", FIRST, 2));
    assert_eq!(skills.asked().len(), 1);

    skills.allow(&key(), &hex(FIRST), 2, &ledger).unwrap();
    assert_eq!(skills.asked(), []);
    assert_eq!(told(&skills.invalidate(&key(), &ledger).unwrap()), says("changed", FIRST, 4));
    assert_eq!((skills.asked().len(), ledger.rows.borrow().len()), (1, 0));
}

#[test]
fn a_ledger_that_does_not_answer_allows_nothing_and_changes_nothing() {
    let (ledger, mut skills) = (Ledger::default(), SkillConsents::default());
    skills.observe(listing("root v1"), &ledger).unwrap();
    ledger.broken.set(true);
    assert!(skills.observe(listing("root v2"), &ledger).is_err());
    assert_eq!(skills.allow(&key(), &hex(FIRST), 1, &ledger), Err(AnswerRefused::Ledger("the ledger is broken")));
    let asked = |skills: &SkillConsents| Vec::from_iter(skills.asked().into_iter().map(|asked| asked.content));
    assert_eq!(asked(&skills), [Some(hex(FIRST))], "they did not decide");
    ledger.broken.set(false);
    assert_eq!(told(&skills.read(&key(), None, &ledger).unwrap()), says("unapproved", FIRST, 1));

    // Nor is anybody asked again about what they agreed to, while the engine is told of no consent.
    skills.allow(&key(), &hex(FIRST), 1, &ledger).unwrap();
    ledger.broken.set(true);
    assert_eq!((skills.read(&key(), None, &ledger), asked(&skills)), (Err("the ledger is broken"), Vec::new()));
    // What the ledger says counts as soon as it can be read, whoever changed it.
    ledger.broken.set(false);
    ledger.rows.borrow_mut().clear();
    assert_eq!(told(&skills.read(&key(), None, &ledger).unwrap()), says("unapproved", FIRST, 2));
    assert_eq!(asked(&skills), [Some(hex(FIRST))]);
}
