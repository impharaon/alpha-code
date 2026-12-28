//! What a chat is made of as a whole: how full the context of its model is and with what, its figures, and
//! the text of it that a user takes along.

use codepuppy_contracts::primitives::UtcTimestamp;

/// Characters a file name cannot have on one of the systems it may be copied to.
const NOT_IN_A_NAME: [char; 9] = ['\\', '/', ':', '*', '?', '"', '<', '>', '|'];
const LONGEST_NAME: usize = 60;

/// What the engine counts of one kind in the context of a chat.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ContextShare {
    /// The engine's name of the kind.
    pub kind: String,
    pub tokens: u64,
    /// The largest of them, by the name each has.
    pub items: Vec<(String, u64)>,
}

/// What the engine says of the context of a chat.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ContextReading {
    /// What the last answer was given for. The shares are estimates that add up to about that.
    pub measured: u64,
    /// The most the model takes; zero when the engine does not know it.
    pub limit: u64,
    pub shares: Vec<ContextShare>,
    /// The connectors whose tools the model has, by name.
    pub connectors: Vec<String>,
}

/// What the context of a chat is filled with. The four add up to all of it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ContextGroups {
    /// The rules, of the engine, of this application and of the folder, and what is remembered.
    pub rules: u64,
    pub skills: u64,
    pub conversation: u64,
    /// Files and the results of tools.
    pub files: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum SourceKind {
    Rule,
    Skill,
    Connector,
    /// What is remembered between the chats. It has no name.
    Memory,
}

/// Something the chat was given besides what was said in it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContextSource {
    pub kind: SourceKind,
    pub name: String,
    /// `None` when it cannot be told.
    pub tokens: Option<u64>,
}

/// How full the context of a chat is.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ContextUsage {
    pub used: u64,
    /// The most its model takes. `None` when that is not known.
    pub window: Option<u64>,
    pub groups: ContextGroups,
    pub sources: Vec<ContextSource>,
}

/// The kinds of the engine that are rules, by its names.
const RULES: [&str; 4] = ["baseline", "agents_global", "agents_local", "cm_catalog"];
/// Those of them the user knows by a name.
const NAMED_RULES: [&str; 2] = ["agents_global", "agents_local"];
const SKILLS: &str = "skills";
/// What is said, thought and summed up. Everything else is a file or the result of a tool.
const SAID: [&str; 4] = ["chat", "reasoning", "compaction", "notices"];

/// About how many tokens `text` is: one for each wide character and one for every four others.
fn estimated(text: &str) -> u64 {
    let is_wide = |c: &char| matches!(c, '\u{2e80}'..='\u{9fff}' | '\u{ac00}'..='\u{d7af}' | '\u{f900}'..='\u{faff}' | '\u{ff00}'..='\u{ffef}');
    let (all, wide) = (text.chars().count(), text.chars().filter(is_wide).count());
    (wide + (all - wide).div_ceil(4)) as u64
}

impl ContextUsage {
    /// `memory` is what is remembered and goes along with every message, which the engine does not count.
    pub fn of(reading: ContextReading, memory: &str) -> Self {
        let ContextReading { measured, limit, shares, connectors } = reading;
        let sum = |is_in: &dyn Fn(&str) -> bool| -> u64 {
            shares.iter().filter(|share| is_in(&share.kind)).map(|share| share.tokens).sum()
        };
        let remembered = estimated(memory);
        let rules = sum(&|kind| RULES.contains(&kind)) + remembered;
        let skills = sum(&|kind| kind == SKILLS);
        let files = sum(&|kind| !RULES.contains(&kind) && kind != SKILLS && !SAID.contains(&kind));
        // Before the first answer it holds what was brought along already.
        let used = measured.max(rules + skills + files);
        let files = files.min(used - rules - skills);
        let named = |kinds: &'static [&'static str], kind: SourceKind| {
            let shares = shares.iter().filter(|share| kinds.contains(&share.kind.as_str()));
            shares.flat_map(|share| &share.items).map(move |(name, tokens)| ContextSource {
                kind,
                name: name.rsplit(['/', '\\']).next().unwrap_or(name).to_owned(),
                tokens: Some(*tokens),
            })
        };
        let remembers = ContextSource { kind: SourceKind::Memory, name: String::new(), tokens: Some(remembered) };
        let connectors = connectors.into_iter();
        let connectors = connectors.map(|name| ContextSource { kind: SourceKind::Connector, name, tokens: None });
        let sources = named(&NAMED_RULES, SourceKind::Rule).chain((remembered > 0).then_some(remembers));
        let sources = sources.chain(named(&[SKILLS], SourceKind::Skill));
        Self {
            used,
            window: Some(limit).filter(|limit| *limit > 0),
            groups: ContextGroups { rules, skills, conversation: used - rules - skills - files, files },
            sources: sources.chain(connectors).collect(),
        }
    }

    /// How much of the context is taken, in percent. `None` without a window to compare with.
    pub fn percent(&self) -> Option<u64> {
        let window = self.window?;
        Some((self.used * 100 + window / 2) / window)
    }

    /// Whether summing up the chat would make room.
    pub const fn can_be_compacted(&self) -> bool {
        self.groups.conversation + self.groups.files > 0
    }
}

/// One thing in an answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RecordPart {
    Text(String),
    /// A tool was called, by its name.
    Tool(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RecordEntry {
    User(String),
    Answer { parts: Vec<RecordPart>, input: u64, output: u64 },
}

/// A whole chat as the engine keeps it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChatRecord {
    /// Its title, or its id when it has none.
    pub title: String,
    pub started_at: UtcTimestamp,
    pub updated_at: UtcTimestamp,
    pub entries: Vec<RecordEntry>,
}

/// The figures of a chat.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChatFigures {
    pub messages: usize,
    pub questions: usize,
    pub tool_calls: usize,
    pub input: u64,
    pub output: u64,
    pub started_at: UtcTimestamp,
    pub updated_at: UtcTimestamp,
}

/// How a chat is written into a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecordFormat {
    /// What was said, to read.
    Markdown,
    /// All of it, as the engine keeps it.
    Json,
}

impl ChatRecord {
    pub fn figures(&self) -> ChatFigures {
        let mut figures = ChatFigures {
            messages: self.entries.len(),
            questions: 0,
            tool_calls: 0,
            input: 0,
            output: 0,
            started_at: self.started_at,
            updated_at: self.updated_at,
        };
        for entry in &self.entries {
            match entry {
                RecordEntry::User(_) => figures.questions += 1,
                RecordEntry::Answer { parts, input, output } => {
                    figures.tool_calls += parts.iter().filter(|part| matches!(part, RecordPart::Tool(_))).count();
                    figures.input += input;
                    figures.output += output;
                }
            }
        }
        figures
    }

    /// What was said, in order, with the tools by their names: neither what was thought nor what a tool said.
    pub fn markdown(&self) -> String {
        let mut lines = vec![format!("# {}", self.title), String::new()];
        let mut say = |who: &str, said: Vec<String>| {
            lines.extend([format!("## {who}"), String::new()]);
            lines.extend(said);
            lines.push(String::new());
        };
        for entry in &self.entries {
            match entry {
                RecordEntry::User(text) => say("用户", vec![text.clone()]),
                RecordEntry::Answer { parts, .. } if parts.is_empty() => {}
                RecordEntry::Answer { parts, .. } => {
                    let part = |part: &RecordPart| match part {
                        RecordPart::Text(text) => text.clone(),
                        RecordPart::Tool(name) => format!("> 工具 `{name}`"),
                    };
                    say("助手", parts.iter().map(part).collect());
                }
            }
        }
        lines.join("\n")
    }

    /// The name offered for a file of it.
    pub fn file_name(&self, format: RecordFormat) -> String {
        let is_left_out = |c: char| NOT_IN_A_NAME.contains(&c) || matches!(c, '\r' | '\n');
        let words = self.title.split(is_left_out).filter(|part| !part.is_empty());
        let name: String = words.collect::<Vec<_>>().join(" ").trim().chars().take(LONGEST_NAME).collect();
        let name = if name.is_empty() { "session" } else { name.as_str() };
        match format {
            RecordFormat::Markdown => format!("{name}.md"),
            RecordFormat::Json => format!("{name}.json"),
        }
    }
}
