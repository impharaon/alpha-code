//! What there is to know about a chat as a whole: its figures and its export at the right end of the title bar,
//! and in the composer how full its context is.

use codepuppy_ui::components::{
    Align, Button, ComposerChip, Divider, Glyph, IconButton, Justify, KeyValueList, Place, Popover, Spacer, Stack,
    StackedMeter, Text, TextSize,
};
use codepuppy_ui::{I18nCatalog, IconName, Message, Node, nodes};

use crate::{
    COMPACT, COMPACT_COMMAND, CONTEXT_AMOUNT, CONTEXT_BUTTON, CONTEXT_COMMAND, CONTEXT_GROUPS, CONTEXT_SOURCES,
    ChatInfoView, ContextDetailView, ContextSourceView, ContextView, EXPORT_JSON, EXPORT_JSON_COMMAND, EXPORT_MARKDOWN,
    EXPORT_MARKDOWN_COMMAND, EXPORTED, INFO_BUTTON, INFO_COMMAND, INFO_FIGURES, ViewProps,
};

/// Whether an export can begin: one at a time.
pub(crate) fn can_export(props: &ViewProps) -> bool {
    props.info.as_ref().is_some_and(|info| !info.exporting)
}

/// The figures of the chat, or why there are none.
fn figures(info: &ChatInfoView) -> Node {
    let quiet = |words: Message| Text::new(format!("{INFO_FIGURES}-note"), words).size(TextSize::Small).muted();
    match &info.figures {
        None => quiet(Message::CommonLoading).into(),
        Some(Err(why)) => quiet(*why).into(),
        Some(Ok(figures)) => {
            let list = KeyValueList::new(INFO_FIGURES);
            figures.iter().fold(list, |list, (name, value)| list.item(name.clone(), value.clone())).into()
        }
    }
}

/// What the title bar has for the chat; `None` without one.
pub fn tools(props: &ViewProps) -> Option<Node> {
    props.session.as_ref()?;
    let button = IconButton::new(INFO_BUTTON, IconName::More, Message::ChatRecord).sm().icon_size(14);
    let popover = Popover::new(button).title(Message::ChatInfo).place(Place::BottomEnd).width(286);
    let popover = popover.open(props.info.is_some(), INFO_COMMAND);
    let Some(info) = &props.info else { return Some(popover.into()) };
    let can_export = can_export(props);
    let markdown = Button::new(EXPORT_MARKDOWN, Message::ChatExportMarkdown).sm().icon(IconName::Download);
    let json = Button::ghost(EXPORT_JSON, Message::ChatExportJson).sm().press(EXPORT_JSON_COMMAND);
    let buttons = nodes![markdown.press(EXPORT_MARKDOWN_COMMAND).enabled(can_export), json.enabled(can_export)];
    let buttons = Stack::row("conversation/export").gap(8).justify(Justify::End).children(buttons);
    let exported = info.exported.as_ref();
    let exported = exported.map(|place| Text::new(EXPORTED, place.clone()).size(TextSize::Caption).secondary().into());
    let children = nodes![figures(info), buttons].into_iter().chain(exported).collect();
    Some(popover.children(nodes![Stack::column("conversation/info-panel").gap(12).children(children)]).into())
}

/// One thing the chat was given: what it is, of which kind, how much it takes.
fn source(index: usize, source: &ContextSourceView) -> Node {
    let key = |part: &str| format!("{CONTEXT_SOURCES}-{index}:{part}");
    let quiet = |part: &str, words: String| Text::new(key(part), words).size(TextSize::Label).muted().one_line();
    let kind = Text::new(key("kind"), source.kind).size(TextSize::Label).muted().one_line();
    let amount = source.amount.clone().map(|amount| quiet("amount", amount).into());
    let row = nodes![
        Glyph::new(key("mark"), source.icon).size(14),
        Text::new(key("name"), source.name.clone()).secondary().one_line(),
        Spacer::new(key("room")),
        kind,
    ];
    let row = row.into_iter().chain(amount).collect();
    Stack::row(format!("{CONTEXT_SOURCES}-{index}")).gap(8).align(Align::Center).one_line().children(row).into()
}

fn filling(context: &ContextView, detail: &ContextDetailView) -> Vec<Node> {
    let key = |part: &str| format!("{CONTEXT_BUTTON}-{part}");
    let percent = context.percent.map(|percent| Text::new(key("percent"), format!("{percent}%")).medium().into());
    let head = nodes![Text::new(key("title"), Message::ContextUsed).medium(), Spacer::new(key("room"))];
    let amount = Text::new(CONTEXT_AMOUNT, context.amount.clone()).size(TextSize::Caption).muted().one_line();
    let head = head.into_iter().chain(percent).chain(nodes![amount]).collect();
    let head = Stack::row(key("head")).gap(8).align(Align::Baseline).one_line().children(head);

    let parts = detail.parts.iter().chain(&detail.left);
    let total = parts.fold(0_u64, |total, part| total.saturating_add(part.tokens));
    let meter = StackedMeter::new(CONTEXT_GROUPS, Message::ContextFilling, total);
    let meter = detail.parts.iter().fold(meter, |meter, part| meter.part(part.name, part.tokens, part.amount.clone()));
    let meter = match &detail.left {
        Some(left) => meter.rest(left.name, left.amount.clone()),
        None => meter,
    };
    let mut nodes = nodes![head, meter];
    if !detail.sources.is_empty() {
        nodes.push(Divider::new(key("line")).into());
        nodes.push(Text::new(key("brought"), Message::ContextBrought).size(TextSize::Caption).muted().into());
        let sources = detail.sources.iter().enumerate().map(|(index, one)| source(index, one)).collect();
        nodes.push(Stack::column(CONTEXT_SOURCES).gap(4).children(sources).into());
    }
    let compact = Button::new(COMPACT, Message::ContextCompact).sm().press(COMPACT_COMMAND);
    let compact = nodes![compact.enabled(detail.can_compact)];
    nodes.push(Stack::row(key("actions")).justify(Justify::End).children(compact).into());
    nodes
}

/// How full the context of the chat is, as a ring that opens to what fills it; `None` while that is not known.
pub(crate) fn context(props: &ViewProps, catalog: &I18nCatalog) -> Option<Node> {
    let context = props.context.as_ref()?;
    let name = match context.percent {
        Some(percent) => catalog.filled(Message::ComposerContextUsage, &percent.to_string()),
        None => format!("{} {}", catalog.text(Message::ContextUsed), context.amount),
    };
    let full = context.percent.map_or(0, |percent| u8::try_from(percent.min(100)).unwrap_or(100));
    let popover = Popover::new(ComposerChip::ring(CONTEXT_BUTTON, full, name)).place(Place::TopEnd).width(320);
    let popover = popover.open(context.detail.is_some(), CONTEXT_COMMAND);
    let Some(detail) = &context.detail else { return Some(popover.into()) };
    let panel = Stack::column(format!("{CONTEXT_BUTTON}-panel")).gap(8).children(filling(context, detail));
    Some(popover.children(nodes![panel]).into())
}
