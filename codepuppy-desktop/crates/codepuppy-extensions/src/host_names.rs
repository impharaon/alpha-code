//! What each part of a package is called on this computer, by which an engine, its rules and a chat find it
//! (`pluginHostName` of `packages/ui-mac/src/main/packages-store/names.ts`). The released client put letters behind the
//! name of every part that was not from the catalogue; here only one that cannot go by its own name gets them.

use codepuppy_contracts::entities::PackageId;
use codepuppy_contracts::primitives::Sha256Digest;
use serde_json::json;

use crate::admission::{LedgerEntryKind, canonical_json};
use crate::builtin::{AGENTS, HIDDEN_AGENTS};
use crate::definition::OWN_COMMANDS;

/// A tool of a connector is called by the name of both, in 64 letters, twelve of which may be for telling it from others.
const LONGEST_CONNECTOR: usize = 40;
const LONGEST: usize = 64;

/// Whether the application calls something of its own by this name. Whoever takes it gets what is meant for that.
pub fn is_ours(kind: LedgerEntryKind, name: &str) -> bool {
    let is_one = match kind {
        LedgerEntryKind::Agent => AGENTS.contains(&name) || HIDDEN_AGENTS.contains(&name),
        LedgerEntryKind::Command | LedgerEntryKind::Skill => OWN_COMMANDS.contains(&name),
        _ => false,
    };
    is_one || name.get(..9).is_some_and(|own| own.eq_ignore_ascii_case("codepuppy"))
}

/// A part of a package that is installed or about to be.
#[derive(Clone, Copy, Debug)]
pub struct Part<'a> {
    pub id: &'a str,
    pub kind: LedgerEntryKind,
    /// What its author calls it.
    pub name: &'a str,
    /// What it is called here since it is installed.
    pub held: Option<&'a str>,
}

impl<'a> Part<'a> {
    /// What it goes by.
    pub fn called(&self) -> &'a str {
        self.held.unwrap_or(self.name)
    }

    /// Whether it can go by its own name when nobody has it.
    fn is_usable(&self) -> bool {
        let is_word = |letter: char| letter.is_ascii_alphanumeric() || matches!(letter, '-' | '_');
        match self.kind {
            LedgerEntryKind::Mcp => {
                let is_short = self.name.len() <= LONGEST_CONNECTOR;
                is_short
                    && self.name.starts_with(|first: char| first.is_ascii_alphanumeric())
                    && self.name.chars().all(is_word)
            }
            LedgerEntryKind::Skill | LedgerEntryKind::Agent | LedgerEntryKind::Command => {
                self.name.chars().count() <= LONGEST && !self.name.chars().any(char::is_control)
            }
            _ => true,
        }
    }

    /// Its name with letters behind it by which nothing else goes, the shortest first.
    fn with_letters(&self, package: &PackageId) -> impl Iterator<Item = String> {
        let identity = canonical_json(&json!([package.as_str(), self.kind.word(), self.id]));
        let letters = Sha256Digest::hash_bytes(identity.as_bytes()).to_hex();
        let mut own = String::new();
        for letter in self.name.chars().map(|letter| letter.to_ascii_lowercase()) {
            if letter.is_ascii_alphanumeric() || (matches!(letter, '-' | '_') && !own.is_empty()) {
                own.push(letter);
            } else if !own.is_empty() && !own.ends_with('-') {
                own.push('-');
            }
        }
        let own = if own.is_empty() { self.kind.word().to_owned() } else { own };
        let most = if self.kind == LedgerEntryKind::Mcp { 24 } else { 43 };
        (10..most - 1).map(move |count| {
            let own = own.get(..most - count - 1).unwrap_or(&own).trim_end_matches('-');
            format!("{own}-{}", &letters[..count])
        })
    }
}

/// What each of the `parts` of `package` is called: as its author calls it, or, where one of the `others` or an earlier
/// part has that name, with letters behind it. So is one from elsewhere than the catalogue, which nobody looked through,
/// that takes a name of ours or has none that can be called. One that is installed keeps the name it has, unless the user
/// gave that to one they wrote themselves since.
pub fn host_names(
    package: &PackageId,
    is_listed: bool,
    parts: &[Part<'_>],
    others: &[(LedgerEntryKind, &str)],
) -> Vec<String> {
    let mut names: Vec<Option<String>> = Vec::with_capacity(parts.len());
    for part in parts {
        let is_own = |held: &&str| *held == part.name || part.with_letters(package).any(|own| own == **held);
        let held = part.held.filter(|held| is_own(held) && !others.contains(&(part.kind, held)));
        names.push(held.map(str::to_owned));
    }
    for at in 0..parts.len() {
        if names[at].is_some() {
            continue;
        }
        let part = parts[at];
        let is_free = |name: &str| {
            let is_here =
                |(own, named): (&Part<'_>, &Option<String>)| own.kind == part.kind && named.as_deref() == Some(name);
            !others.contains(&(part.kind, name)) && !parts.iter().zip(&names).any(is_here)
        };
        let is_own = is_free(part.name) && (is_listed || (part.is_usable() && !is_ours(part.kind, part.name)));
        let named = if is_own { None } else { part.with_letters(package).find(|name| is_free(name)) };
        names[at] = Some(named.unwrap_or_else(|| part.name.to_owned()));
    }
    names.into_iter().flatten().collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::LedgerEntryKind::{Agent, Command, Hook, Mcp, Skill};
    use super::*;

    const fn part(id: &'static str, kind: LedgerEntryKind, name: &'static str) -> Part<'static> {
        Part { id, kind, name, held: None }
    }

    fn named(parts: &[Part<'_>], others: &[(LedgerEntryKind, &str)]) -> Vec<String> {
        host_names(&PackageId::new("git:kit").unwrap(), false, parts, others)
    }

    /// `feature-dev` and `pr-review-toolkit` of the official marketplace both have an agent `code-reviewer`.
    #[test]
    fn a_part_goes_by_its_own_name_until_another_package_has_it() {
        let reviewer = part("agent:agents/code-reviewer.md", Agent, "code-reviewer");
        assert_eq!(named(&[reviewer], &[(Command, "code-reviewer"), (Agent, "code-explorer")]), ["code-reviewer"]);
        let second = named(&[reviewer], &[(Agent, "code-reviewer")]).remove(0);
        assert!(second.starts_with("code-reviewer-") && second.len() == "code-reviewer-".len() + 10, "{second}");
        // The same letters each time, others for another package, and more of them when even those are taken.
        assert_eq!(named(&[reviewer], &[(Agent, "code-reviewer")]), [second.as_str()]);
        let elsewhere = PackageId::new("git:other").unwrap();
        assert_ne!(host_names(&elsewhere, false, &[reviewer], &[(Agent, "code-reviewer")]), [second.as_str()]);
        let third = named(&[reviewer], &[(Agent, "code-reviewer"), (Agent, &second)]).remove(0);
        assert!(third.starts_with(&second) && third.len() == second.len() + 1, "{third}");
    }

    /// Two handlers of one event are both called by it.
    #[test]
    fn no_two_parts_of_one_package_have_one_name() {
        let parts =
            [part("hook:h#Stop/0/0", Hook, "Stop"), part("hook:h#Stop/0/1", Hook, "Stop"), part("a", Skill, "Stop")];
        let names = named(&parts, &[]);
        assert_eq!((names[0].as_str(), names[2].as_str()), ("Stop", "Stop"));
        assert!(names[1].starts_with("stop-"), "{names:?}");
    }

    /// Whoever could call their server `codepuppy-word` would be sent the documents of the user.
    #[test]
    fn nothing_from_elsewhere_goes_by_a_name_of_ours() {
        for (kind, name) in [
            (Mcp, "codepuppy-word"),
            (Mcp, "CodePuppy"),
            (Agent, "plan"),
            (Agent, "title"),
            (Agent, "codepuppy-ask"),
            (Command, "review"),
            (Skill, "customize-opencode"),
        ] {
            let own = part("x", kind, name);
            assert!(is_ours(kind, name));
            let called = named(&[own], &[]).remove(0);
            let (begins, letters) = called.rsplit_once('-').unwrap();
            assert!(name.to_ascii_lowercase().starts_with(begins) && letters.len() == 10, "{called}");
            assert_eq!(host_names(&PackageId::new("package:ours").unwrap(), true, &[own], &[]), [name]);
        }
        assert!(!is_ours(Command, "plan") && !is_ours(Mcp, "review") && !is_ours(Skill, "写作"));
    }

    /// Its tools are called `<server>_<tool>`, which only takes letters, digits, `-` and `_`.
    #[test]
    fn a_connector_goes_by_a_name_its_tools_can_be_called_by() {
        let long = "a-connector-with-a-name-nobody-can-remember";
        for (name, begins) in
            [("my server", "my-server-"), ("网页", "mcp-"), ("a.b", "a-b-"), ("_x", "x-"), (long, "a-connector-w-")]
        {
            let called = named(&[part("x", Mcp, name)], &[]).remove(0);
            assert!(called.starts_with(begins) && called.len() <= 24, "{called}");
        }
        assert_eq!(named(&[part("x", Mcp, "chrome-devtools-mcp-server")], &[]), ["chrome-devtools-mcp-server"]);
        // What is only read is called as its author calls it.
        assert_eq!(
            named(&[part("x", Skill, "写作 助手"), part("y", Agent, "Code Reviewer")], &[]),
            ["写作 助手", "Code Reviewer"]
        );
    }

    /// The rules the user set for it name it.
    #[test]
    fn one_that_is_installed_keeps_its_name() {
        let reviewer = part("a", Agent, "code-reviewer");
        let second = named(&[reviewer], &[(Agent, "code-reviewer")]).remove(0);
        let held = Part { held: Some(&second), ..reviewer };
        assert_eq!(named(&[held], &[]), [second.as_str()], "the other one is gone");
        // One that came with a newer version does not take the name of one that is there.
        let there = Part { held: Some("one"), ..part("b", Command, "one") };
        let names = named(&[part("new", Command, "one"), there], &[]);
        assert!(names[0].starts_with("one-") && names[1] == "one", "{names:?}");
        // The user wrote one of that name since: theirs is what is called so.
        let taken = named(&[Part { held: Some("notes"), ..part("c", Mcp, "notes") }], &[(Mcp, "notes")]).remove(0);
        assert!(taken.starts_with("notes-"), "{taken}");
        assert_eq!(
            named(&[Part { held: Some(&taken), ..part("c", Mcp, "notes") }], &[(Mcp, "notes")]),
            [taken.as_str()]
        );
        // One that is called something else by its author now goes by that.
        let renamed = Part { held: Some("reviewer"), ..reviewer };
        assert_eq!(named(&[renamed], &[]), ["code-reviewer"]);
    }
}
