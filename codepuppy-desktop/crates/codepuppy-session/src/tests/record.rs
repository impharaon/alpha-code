//! How full a chat is, its figures and its text.

use codepuppy_contracts::primitives::UtcTimestamp;

use crate::record::*;

fn share(kind: &str, tokens: u64, items: &[(&str, u64)]) -> ContextShare {
    let items = items.iter().map(|(name, tokens)| ((*name).to_owned(), *tokens)).collect();
    ContextShare { kind: kind.to_owned(), tokens, items }
}

#[test]
fn the_four_groups_add_up_to_what_is_used() {
    let shares = [
        share("baseline", 1_000, &[("Base harness prompt", 1_000)]),
        share("agents_local", 500, &[("/work/repo/AGENTS.md", 500)]),
        share("skills", 300, &[("pdf", 300)]),
        share("files", 2_000, &[("a.rs", 2_000)]),
        share("shell", 200, &[]),
        share("chat", 700, &[]),
        share("something new", 100, &[]),
    ];
    let reading = |measured, limit, connectors| ContextReading { measured, limit, shares: shares.to_vec(), connectors };
    let usage = ContextUsage::of(reading(10_000, 200_000, vec![String::from("docs")]), "");
    let groups = ContextGroups { rules: 1_500, skills: 300, conversation: 5_900, files: 2_300 };
    assert_eq!((usage.used, usage.window, usage.groups), (10_000, Some(200_000), groups));
    assert_eq!((usage.percent(), usage.can_be_compacted()), (Some(5), true));
    let named: Vec<_> = usage.sources.iter().map(|of| (of.kind, of.name.as_str(), of.tokens)).collect();
    let expected = [
        (SourceKind::Rule, "AGENTS.md", Some(500)),
        (SourceKind::Skill, "pdf", Some(300)),
        (SourceKind::Connector, "docs", None),
    ];
    assert_eq!(named, expected, "the engine's own prompt has no name for the user");

    // The estimates may come to more than was measured, and before an answer nothing was.
    let usage = ContextUsage::of(reading(3_000, 0, Vec::new()), "");
    let groups = ContextGroups { rules: 1_500, skills: 300, conversation: 0, files: 2_300 };
    assert_eq!((usage.used, usage.groups, usage.percent()), (4_100, groups, None));
    let baseline = vec![share("baseline", 10, &[])];
    let begun = ContextReading { limit: 1_000, shares: baseline, ..ContextReading::default() };
    let empty = ContextUsage::of(begun.clone(), "");
    assert_eq!((empty.percent(), empty.can_be_compacted()), (Some(1), false));

    // What is remembered counts as rules; the engine says nothing of it.
    let remembers = ContextUsage::of(begun, "- 用中文回答\n");
    let memory = ContextSource { kind: SourceKind::Memory, name: String::new(), tokens: Some(6) };
    assert_eq!((remembers.groups.rules, remembers.sources), (16, vec![memory]));
}

fn record(title: &str) -> ChatRecord {
    let answer = |parts, input, output| RecordEntry::Answer { parts, input, output };
    let text = |text: &str| RecordPart::Text(text.to_owned());
    ChatRecord {
        title: title.to_owned(),
        started_at: UtcTimestamp::from_epoch_millis(1_000),
        updated_at: UtcTimestamp::from_epoch_millis(9_000),
        entries: vec![
            RecordEntry::User(String::from("读一下")),
            answer(vec![RecordPart::Tool(String::from("read")), text("读完了")], 100, 20),
            answer(Vec::new(), 7, 0),
            RecordEntry::User(String::from("谢谢")),
            answer(vec![text("不客气")], 130, 5),
        ],
    }
}

#[test]
fn the_figures_and_the_text_of_a_chat() {
    let chat = record("本周 / 计划: 草稿");
    let figures = chat.figures();
    assert_eq!((figures.messages, figures.questions, figures.tool_calls), (5, 2, 1));
    assert_eq!((figures.input, figures.output), (237, 25));
    assert_eq!(
        chat.markdown(),
        "# 本周 / 计划: 草稿\n\n## 用户\n\n读一下\n\n## 助手\n\n> 工具 `read`\n读完了\n\n## 用户\n\n谢谢\n\n## 助手\n\n不客气\n"
    );
}

#[test]
fn a_file_of_a_chat_has_a_name_every_system_takes() {
    let name = |title: &str, format| record(title).file_name(format);
    assert_eq!(name("计划", RecordFormat::Markdown), "计划.md");
    assert_eq!(name("a/b: \"c\"\n", RecordFormat::Json), "a b   c.json");
    assert_eq!(name("??", RecordFormat::Markdown), "session.md");
    assert_eq!(name(&"长".repeat(80), RecordFormat::Json), format!("{}.json", "长".repeat(60)));
}
