//! What the page of a package says of a tool of one of its connectors: what it is called, what it is for and what a
//! call of it can do (`connectorToolPresentation` of `packages/ui-mac/src/main/hub-view.ts`).
//!
//! The package may say so before its connector ran for the first time, and the connector says it once it runs. All of
//! that is said by whoever made them: a page shows it, and nothing is allowed by it.

use std::collections::BTreeMap;

use codepuppy_contracts::entities::{RiskClassification, ToolAuthority};
use serde_json::Value;

/// What is said that calls of a tool do.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ToolHints {
    pub is_read_only: Option<bool>,
    pub is_destructive: Option<bool>,
}

/// What a package says of a tool its connector has.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DeclaredTool {
    pub name: String,
    pub title: Option<String>,
    pub description: Option<String>,
    pub hints: ToolHints,
}

/// What a connector that runs says of a tool.
#[derive(Clone, Copy, Debug)]
pub struct OfferedTool<'a> {
    pub name: &'a str,
    pub title: Option<&'a str>,
    pub hints: ToolHints,
    /// Who answers for the connector.
    pub authority: &'a ToolAuthority,
}

/// A tool as a page tells of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolPresentation {
    pub title: String,
    /// What it is for; empty where nobody said it.
    pub description: String,
    /// What a call can do: it reads (low), changes something (mid), or something is lost by it (high).
    pub risk: RiskClassification,
}

/// What the publisher of a package tells of the tools in every language, by the name of the tool.
pub(crate) type ToolTexts = BTreeMap<String, BTreeMap<String, String>>;

fn text(value: &Value, field: &str) -> Option<String> {
    let text = value.get(field)?.as_str()?.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

impl DeclaredTool {
    /// Those of the connector `entry`.
    pub(crate) fn all(entry: &Value) -> Vec<Self> {
        let tools = entry.get("declaredTools").and_then(Value::as_array).into_iter().flatten();
        let hint = |tool: &Value, field: &str| tool.get(field).and_then(Value::as_bool);
        let tools = tools.filter_map(|tool| {
            let hints =
                ToolHints { is_read_only: hint(tool, "readOnlyHint"), is_destructive: hint(tool, "destructiveHint") };
            let (title, description) = (text(tool, "title"), text(tool, "description"));
            Some(Self { name: text(tool, "name")?, title, description, hints })
        });
        tools.collect()
    }
}

/// The texts of the definition `value`.
pub(crate) fn texts(value: &Value) -> ToolTexts {
    let locales = value.pointer("/presentation/locales").and_then(Value::as_object);
    let of = |copy: &Value| {
        let tools = copy.get("toolDescriptions").and_then(Value::as_object);
        let texts =
            tools.into_iter().flatten().filter_map(|(tool, text)| Some((tool.clone(), text.as_str()?.to_owned())));
        texts.collect()
    };
    locales.into_iter().flatten().map(|(language, copy)| (language.clone(), of(copy))).collect()
}

impl OfferedTool<'_> {
    /// How a page in a language says it, where the package `declared` it and has the text `localized` for it. What the
    /// connector says itself counts before what the package says of it. That something can be lost counts whoever says
    /// it, and that nothing is changed only of a connector the application knows the maker of.
    pub(crate) fn presented(&self, declared: Option<&DeclaredTool>, localized: Option<&String>) -> ToolPresentation {
        let own = self.title.map(str::trim).filter(|title| !title.is_empty()).map(str::to_owned);
        let declared_title = || declared.and_then(|tool| tool.title.clone());
        let said = declared.map(|tool| tool.hints).unwrap_or_default();
        let is_destructive = self.hints.is_destructive == Some(true) || said.is_destructive == Some(true);
        let is_read_only = self.hints.is_read_only.or(said.is_read_only) == Some(true);
        let risk = if is_destructive {
            RiskClassification::High
        } else if is_read_only && *self.authority != ToolAuthority::NotAsserted {
            RiskClassification::Low
        } else {
            RiskClassification::Mid
        };
        let description = localized.cloned().or_else(|| declared?.description.clone()).unwrap_or_default();
        ToolPresentation {
            title: own.or_else(declared_title).unwrap_or_else(|| self.name.to_owned()),
            description,
            risk,
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::facts::PackageFacts;

    const fn hints(is_read_only: Option<bool>, is_destructive: Option<bool>) -> ToolHints {
        ToolHints { is_read_only, is_destructive }
    }

    /// Somebody the application knows answers for the connector.
    fn known() -> ToolAuthority {
        serde_json::from_value(json!({
            "kind": "codepuppy-bundled", "bindingId": "mcp:notes", "evidenceDigest": format!("sha256:{}", "ab".repeat(32)),
        }))
        .unwrap()
    }

    /// The definition of a package whose publisher tells of its tools. The catalog has none yet; the shape is that of
    /// `DeclaredToolV2` and `locales` in `packages/codepuppy-kernel/src/plugin-package.ts`.
    fn package() -> PackageFacts {
        PackageFacts::of(&json!({
            "presentation": { "locales": {
                "zh": { "toolDescriptions": { "write": "写下一条笔记" } },
                "en": { "displayName": "Notes" },
            } },
            "entries": [
                { "kind": "mcp", "id": "mcp:notes", "sourceName": "notes", "transport": "stdio", "declaredTools": [
                    { "name": "write", "title": "Write a note", "description": "Writes a note.", "readOnlyHint": false },
                    { "name": "read", "description": "  ", "readOnlyHint": true },
                    { "name": "drop", "title": "Drop", "destructiveHint": true },
                ] },
                { "kind": "mcp", "id": "mcp:other", "sourceName": "other", "transport": "stdio" },
            ],
        }))
    }

    /// What the page in `language` says of the tool `name` of `part`, which says `title` and `hints` itself.
    fn told(part: &str, language: &str, name: &str, title: Option<&str>, hints: ToolHints) -> ToolPresentation {
        package().tool(part, &OfferedTool { name, title, hints, authority: &known() }, language)
    }

    #[test]
    fn a_tool_is_told_in_the_words_of_its_connector_and_then_of_its_package() {
        let words = |part, language, name, title| {
            let ToolPresentation { title, description, .. } = told(part, language, name, title, ToolHints::default());
            (title, description)
        };
        let says = |title: &str, description: &str| (title.to_owned(), description.to_owned());
        let zh = |name, title| words("mcp:notes", "zh", name, title);
        assert_eq!(zh("write", None), says("Write a note", "写下一条笔记"));
        assert_eq!(zh("write", Some("Jot")), says("Jot", "写下一条笔记"), "the connector says what it is called now");
        assert_eq!(zh("write", Some(" ")), says("Write a note", "写下一条笔记"), "which nothing is not");
        assert_eq!(words("mcp:notes", "en", "write", None), says("Write a note", "Writes a note."));
        assert_eq!(zh("read", None), says("read", ""), "nobody said more");
        assert_eq!(zh("new", Some("New")), says("New", ""), "one the package does not know");
        assert_eq!(words("mcp:other", "en", "write", None), says("write", ""), "what is said of another connector");
        assert_eq!(words("mcp:gone", "zh", "read", None), says("read", ""));
    }

    #[test]
    fn what_a_call_can_do_is_what_anybody_warns_of_and_harmless_only_what_somebody_known_says() {
        use RiskClassification::{High, Low, Mid};

        let nobody = ToolAuthority::NotAsserted;
        let (silent, reads, writes) = (hints(None, None), hints(Some(true), None), hints(Some(false), None));
        let (destroys, spares) = (hints(None, Some(true)), hints(Some(true), Some(false)));
        // What the package says, what the connector says, and what that comes to for one somebody answers for, or nobody.
        for (declared, own, of_known, of_unknown) in [
            (silent, silent, Mid, Mid),
            (silent, reads, Low, Mid),
            (reads, silent, Low, Mid),
            (reads, writes, Mid, Mid),
            (writes, reads, Low, Mid),
            (silent, destroys, High, High),
            (destroys, silent, High, High),
            (destroys, spares, High, High),
            (reads, destroys, High, High),
            (silent, spares, Low, Mid),
        ] {
            let tool = DeclaredTool { hints: declared, ..DeclaredTool::default() };
            let risk = |authority: &ToolAuthority| {
                let offered = OfferedTool { name: "write", title: None, hints: own, authority };
                offered.presented(Some(&tool), None).risk
            };
            assert_eq!([risk(&known()), risk(&nobody)], [of_known, of_unknown], "{declared:?}, {own:?}");
        }
        let undeclared = OfferedTool { name: "write", title: None, hints: destroys, authority: &nobody };
        assert_eq!(undeclared.presented(None, None).risk, High);
        // The hints of the definition are read as they stand there.
        assert_eq!(told("mcp:notes", "en", "drop", None, silent).risk, High);
        assert_eq!(told("mcp:notes", "en", "read", None, silent).risk, Low);
        assert_eq!(told("mcp:notes", "en", "write", None, silent).risk, Mid);
    }
}
