//! Brings a document the user typed together with what was stored since they read it. A place is a member
//! of the document or of an object in it, at any depth. Whatever one of the two changed is kept; a place
//! both changed, each in its own way, is for the user to look at.
//!
//! The order of permission rules is part of what they say, so such a section is one place.

use crate::jsonc::{EditError, JsoncError, comments, members, says_the_same, write_at};

/// A place of the document that was changed in two ways.
#[derive(Clone, PartialEq, Eq)]
pub struct ClashingPlace {
    /// The names of the members down to it, with a dot between them; empty for the document itself, of
    /// which something stands in no member.
    pub name: String,
    /// What is stored there, as it is written; `None` when it was taken out.
    pub stored: Option<String>,
    /// What was typed there.
    pub typed: Option<String>,
}

impl std::fmt::Debug for ClashingPlace {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // A server entry may hold a credential the user typed: only the place is shown.
        f.debug_struct("ClashingPlace").field("name", &self.name).finish_non_exhaustive()
    }
}

/// The two documents as one.
pub(super) struct Merged {
    /// In the clashing places it says what was typed.
    pub text: String,
    pub places: Vec<ClashingPlace>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ChangedBy {
    Typed,
    Stored,
    Both,
}

struct Change<'a> {
    path: Vec<String>,
    typed: Option<&'a str>,
    stored: Option<&'a str>,
    by: ChangedBy,
}

/// `typed` and `stored`, both edits of `base`, as one document. One that cannot be taken apart clashes as a
/// whole.
pub(super) fn merged(base: &str, typed: &str, stored: &str) -> Merged {
    place_by_place(base, typed, stored).unwrap_or_else(|_| {
        let place = ClashingPlace { name: String::new(), stored: Some(stored.to_owned()), typed: None };
        Merged { text: typed.to_owned(), places: vec![place] }
    })
}

fn place_by_place(base: &str, typed: &str, stored: &str) -> Result<Merged, EditError> {
    let mut changes = Vec::new();
    let [in_base, in_typed, in_stored] = [members(base)?, members(typed)?, members(stored)?];
    compare_members([&in_base, &in_typed, &in_stored], &mut Vec::new(), &mut changes)?;

    // What stands in no member stays where it is written: the comments of the text that is edited here.
    let edits_typed = comments(typed) != comments(base);
    let mut text = if edits_typed { typed } else { stored }.to_owned();
    for change in &changes {
        match change.by {
            ChangedBy::Stored if edits_typed => text = write_at(&text, &change.path, change.stored)?,
            ChangedBy::Typed | ChangedBy::Both if !edits_typed => text = write_at(&text, &change.path, change.typed)?,
            _ => {}
        }
    }

    let clashes = changes.iter().filter(|change| change.by == ChangedBy::Both);
    let owned = |value: Option<&str>| value.map(str::to_owned);
    let clashes = clashes.map(|change| ClashingPlace {
        name: change.path.join("."),
        stored: owned(change.stored),
        typed: owned(change.typed),
    });
    let lost = comments_not_in(&text, base, stored);
    let lost = lost.map(|lost| ClashingPlace { name: String::new(), stored: Some(lost), typed: None });
    let places = clashes.chain(lost).collect();
    Ok(Merged { text, places })
}

/// Notes under `path` where `typed` and `stored` differ, and which of the two changed `base` there.
fn compare_members<'a>(
    [base, typed, stored]: [&[(String, &'a str)]; 3],
    path: &mut Vec<String>,
    changes: &mut Vec<Change<'a>>,
) -> Result<(), EditError> {
    let value = |members: &[(String, &'a str)], key: &str| {
        members.iter().find(|(name, _)| name == key).map(|(_, value)| *value)
    };
    let only_stored = stored.iter().filter(|(key, _)| value(typed, key).is_none());
    for (key, _) in typed.iter().chain(only_stored) {
        path.push(key.clone());
        compare([value(base, key), value(typed, key), value(stored, key)], path, changes)?;
        path.pop();
    }
    Ok(())
}

fn compare<'a>(
    [base, typed, stored]: [Option<&'a str>; 3],
    path: &mut Vec<String>,
    changes: &mut Vec<Change<'a>>,
) -> Result<(), EditError> {
    if is_same(typed, stored)? {
        return Ok(());
    }
    let is_ordered = path.last().is_some_and(|key| matches!(key.as_str(), "permission" | "tools"));
    if !is_ordered && let (Some(typed), Some(stored)) = (object(typed)?, object(stored)?) {
        return compare_members([&object(base)?.unwrap_or_default(), &typed, &stored], path, changes);
    }
    let by = if is_same(typed, base)? {
        ChangedBy::Stored
    } else if is_same(stored, base)? {
        ChangedBy::Typed
    } else {
        ChangedBy::Both
    };
    changes.push(Change { path: path.clone(), typed, stored, by });
    Ok(())
}

fn is_same(one: Option<&str>, other: Option<&str>) -> Result<bool, JsoncError> {
    match (one, other) {
        (Some(one), Some(other)) => says_the_same(one, other),
        (one, other) => Ok(one.is_none() && other.is_none()),
    }
}

/// Its members; `None` when it is no object.
fn object(value: Option<&str>) -> Result<Option<Vec<(String, &str)>>, EditError> {
    match value.map(members) {
        None | Some(Err(EditError::Document(JsoncError::NotAnObject))) => Ok(None),
        Some(members) => members.map(Some),
    }
}

/// The comments `stored` got since `base` that are not in `text`, one below the other.
fn comments_not_in(text: &str, base: &str, stored: &str) -> Option<String> {
    let mut known = [comments(base), comments(text)];
    // Each stands for one of its kind.
    let mut is_known = |comment: &str| {
        known.iter_mut().any(|known| {
            let at = known.iter().position(|known| *known == comment);
            at.map(|at| known.swap_remove(at)).is_some()
        })
    };
    let mut lost = comments(stored);
    lost.retain(|comment| !is_known(comment));
    (!lost.is_empty()).then(|| lost.join("\n"))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    const BASE: &str = r#"{
  // mine
  "model": "a/one",
  "mcp": {
    "servers": {
      "docs": { "type": "remote", "url": "https://a" }
    }
  }
}
"#;

    /// The places as they are shown: name, what is stored, what was typed.
    fn places(merged: &Merged) -> Vec<(&str, Option<&str>, Option<&str>)> {
        let places = merged.places.iter();
        places.map(|place| (place.name.as_str(), place.stored.as_deref(), place.typed.as_deref())).collect()
    }

    /// `BASE` with `new` for `old`.
    fn with(old: &str, new: &str) -> String {
        assert!(BASE.contains(old), "{old}");
        BASE.replace(old, new)
    }

    #[test]
    fn changes_in_different_places_are_both_kept_whichever_text_came_first() {
        let model = with("a/one", "b/two");
        let address = with("https://a", "https://b");
        let connector = with("\"https://a\" }", "\"https://a\" },\n      \"search\": { \"type\": \"local\" } // new");
        let other = with("\"https://a\" }", "\"https://a\" },\n      \"mail\": { /* later */ \"type\": \"remote\" }");
        let without = with("  \"model\": \"a/one\",\n", "");
        for (one, two, both) in [
            (&model, &address, model.replace("https://a", "https://b")),
            (&model, &connector, connector.replace("a/one", "b/two")),
            (&without, &connector, connector.replace("  \"model\": \"a/one\",\n", "")),
            (&connector, &connector, connector.clone()),
        ] {
            for (typed, stored) in [(one, two), (two, one)] {
                let merged = merged(BASE, typed, stored);
                assert_eq!((merged.text.as_str(), places(&merged)), (both.as_str(), Vec::new()), "{typed}{stored}");
            }
        }
        // Two connectors of two windows, each with its own remark.
        for (typed, stored) in [(&connector, &other), (&other, &connector)] {
            let merged = merged(BASE, typed, stored);
            for part in ["\"docs\"", "\"search\": { \"type\": \"local\" }", "\"mail\": { /* later */", "// mine"] {
                assert!(merged.text.contains(part), "{part}: {}", merged.text);
            }
            let mcp = members(&merged.text).unwrap()[1].1;
            assert_eq!(members(members(mcp).unwrap()[0].1).unwrap().len(), 3, "{}", merged.text);
            // Of a remark that stands in no value the user is told, or it is there.
            let is_told = places(&merged) == [("", Some("// new"), None)];
            assert!(merged.text.contains("// new") != is_told, "{}", merged.text);
        }
    }

    #[test]
    fn the_first_of_a_section_is_kept_with_the_first_of_another_window() {
        let server = |name| format!("{{ \"mcp\": {{ \"servers\": {{ \"{name}\": {{}} }} }} }}");
        let merged = merged("{}\n", &server("a"), &server("b"));
        assert_eq!(merged.text, r#"{ "mcp": { "servers": { "b": {}, "a": {} } } }"#);
        assert!(merged.places.is_empty());
    }

    #[test]
    fn a_place_changed_in_two_ways_is_named_and_says_what_was_typed_in_the_merged_text() {
        let typed = with("https://a", "https://typed").replace("a/one", "b/two");
        let stored = with("https://a", "https://stored").replace("// mine", "// ours");
        let clash = merged(BASE, &typed, &stored);
        let address = ("mcp.servers.docs.url", Some("\"https://stored\""), Some("\"https://typed\""));
        assert_eq!(places(&clash), [address]);
        assert_eq!(clash.text, typed.replace("// mine", "// ours"));
        assert!(!format!("{:?}", clash.places).contains("https"), "a printed place shows none of its text");
        // Typed over what is stored now, it is an answer.
        assert!(merged(&stored, &clash.text, &stored).places.is_empty());

        // Taken out by one and changed by the other.
        let without = with("\n      \"docs\": { \"type\": \"remote\", \"url\": \"https://a\" }\n    ", "");
        let docs = "{ \"type\": \"remote\", \"url\": \"https://stored\" }";
        assert_eq!(places(&merged(BASE, &without, &stored)), [("mcp.servers.docs", Some(docs), None)]);
        assert_eq!(places(&merged(BASE, &stored, &without)), [("mcp.servers.docs", None, Some(docs))]);
    }

    #[test]
    fn rules_whose_order_counts_are_one_place() {
        let rules = |rules: &str| format!("{{ \"permission\": {{ {rules} }}, \"share\": \"manual\" }}");
        let base = rules(r#""*": "ask", "read": "allow""#);
        let turned = rules(r#""read": "allow", "*": "ask""#);
        let more = rules(r#""*": "ask", "read": "allow", "edit": "deny""#);
        // Only the order changed, and it is kept.
        assert_eq!(merged(&base, &turned, &base.replace("manual", "auto")).text, turned.replace("manual", "auto"));
        let clash = merged(&base, &more, &turned);
        assert_eq!(places(&clash).iter().map(|(name, ..)| *name).collect::<Vec<_>>(), ["permission"]);
        assert_eq!(clash.text, more);
    }

    #[test]
    fn a_remark_that_would_be_lost_is_shown() {
        let (typed, stored) = (with("// mine", "// typed"), with("// mine", "// stored"));
        let clash = merged(BASE, &typed, &stored);
        assert_eq!((clash.text.as_str(), places(&clash)), (typed.as_str(), vec![("", Some("// stored"), None)]));
    }

    #[test]
    fn a_text_that_cannot_be_taken_apart_clashes_as_a_whole() {
        let twice = r#"{ "model": "a", "model": "b" }"#;
        for (base, stored) in [(BASE, "{ broken"), ("{ broken", BASE), (BASE, "[]"), (BASE, twice)] {
            let clash = merged(base, "{}", stored);
            assert_eq!((clash.text.as_str(), places(&clash)), ("{}", vec![("", Some(stored), None)]));
        }
    }
}
