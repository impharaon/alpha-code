//! What the composer offers while a message is typed: the commands of the folder behind a `/` that begins it,
//! and behind an `@` what else a message can name. One decision each: what the end of the text asks for, what
//! is listed for it and in which order, what a pick makes of the text, and what of the picks is still in the
//! message that is sent.
//!
//! Typing goes on at the end of the text, so what is asked for is always the last word of it.

use std::collections::{BTreeMap, BTreeSet};

use codepuppy_contracts::entities::MessageId;
pub use codepuppy_contracts::session::CallKind;
use codepuppy_contracts::session::PromptPartSnapshotV1;
use serde::{Deserialize, Serialize};

/// Files listed for one search.
pub const FILES_LISTED: usize = 20;
/// Changed files listed before anything is searched for.
pub const CHANGED_FILES_LISTED: usize = 10;
/// Resources of the connectors listed at once.
pub const RESOURCES_LISTED: usize = 20;

/// The agent the engine works as by itself, inside the sandbox and without a tier of its own.
pub const ENGINE_AGENT: &str = "build";
/// The commands every engine has. A command of the folder under one of their names takes its place.
const ENGINE_COMMANDS: [&str; 2] = ["init", "review"];
/// The agents an engine always has: it works as the first, and plans as the second.
const ENGINE_AGENTS: [&str; 2] = [ENGINE_AGENT, PLAN_AGENT];
/// The agent that makes a plan before anything is changed.
pub const PLAN_AGENT: &str = "plan";
/// The command that leads to the agents instead of being sent, unless the folder has one of its own.
pub const AGENTS_COMMAND: &str = "agents";

/// What the end of a text asks the composer for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Asked<'a> {
    /// The text is one word that begins with `/`.
    Command { query: &'a str },
    /// The last word begins with `@`, at the byte `start` of the text.
    Mention { query: &'a str, start: usize },
}

impl<'a> Asked<'a> {
    pub fn of(text: &'a str) -> Option<Self> {
        let is_word = |word: &str| !word.contains(char::is_whitespace);
        if let Some(query) = text.strip_prefix('/').filter(|query| is_word(query)) {
            return Some(Self::Command { query });
        }
        let start =
            text.rfind(char::is_whitespace).map_or(0, |at| at + text[at..].chars().next().map_or(1, char::len_utf8));
        text[start..].strip_prefix('@').map(|query| Self::Mention { query, start })
    }

    /// What was typed after the sign.
    pub const fn query(&self) -> &'a str {
        match self {
            Self::Command { query } | Self::Mention { query, .. } => query,
        }
    }
}

/// Where a command is from, which is the part of the list it stands in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum CommandOrigin {
    /// The engine's own, or this application's.
    Builtin,
    Skill,
    /// Of the folder or the user's configuration.
    Project,
    /// A prompt of a connector.
    Connector,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FolderCommand {
    pub name: String,
    pub description: Option<String>,
    pub origin: CommandOrigin,
}

/// An agent of the folder, as the engine lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FolderAgent {
    pub name: String,
    pub description: Option<String>,
    pub role: AgentRole,
    pub is_builtin: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgentRole {
    /// It works for another agent, which a message can ask for.
    Subagent,
    /// A chat works as it.
    Primary,
    Both,
}

/// Something a connector lets a model read. The address of a template has gaps to fill in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FolderResource {
    pub server: String,
    pub name: String,
    pub uri: String,
}

/// What the engine has in a folder for a message to name.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FolderOffers {
    pub commands: Vec<FolderCommand>,
    pub agents: Vec<FolderAgent>,
    pub resources: Vec<FolderResource>,
    /// The files with changes that were not committed, by their paths in the folder.
    pub changed_files: Vec<String>,
}

impl FolderOffers {
    /// The commands of a folder with `skills`, of which `connectors` are signed in and running. A connector's
    /// prompt is called `<connector>:<prompt>`, with an underscore for what a name may not have.
    pub fn commands_of(
        commands: impl IntoIterator<Item = (String, Option<String>)>,
        skills: impl IntoIterator<Item = (String, Option<String>)>,
        connectors: &[String],
    ) -> Vec<FolderCommand> {
        let origin = |name: &str| match name {
            _ if ENGINE_COMMANDS.contains(&name) => CommandOrigin::Builtin,
            _ if is_prompt_of(name, connectors) => CommandOrigin::Connector,
            _ => CommandOrigin::Project,
        };
        let commands = commands.into_iter().map(|(name, description)| {
            let origin = origin(&name);
            FolderCommand { name, description, origin }
        });
        let skills = skills.into_iter();
        let skills =
            skills.map(|(name, description)| FolderCommand { name, description, origin: CommandOrigin::Skill });
        commands.chain(skills).collect()
    }
}

/// Whether the command `name` is a prompt of one of `connectors`.
pub fn is_prompt_of(name: &str, connectors: &[String]) -> bool {
    let plain = |c: char| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' };
    let Some((server, prompt)) = name.split_once(':') else { return false };
    !prompt.is_empty()
        && !prompt.contains(':')
        && connectors.iter().any(|known| known.chars().map(plain).eq(server.chars()))
}

/// One line of the open list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Offer {
    /// Puts `/name ` into the composer, for what it is to do.
    Command(FolderCommand),
    /// Leads to where the agents are managed.
    ManageAgents,
    Attach,
    OpenTerminal,
    /// Whether the chat plans before it changes anything. It cannot be chosen while the tier has an agent of
    /// its own.
    Plan {
        on: bool,
        enabled: bool,
    },
    /// The chat works as this agent of the user's.
    Agent {
        name: String,
        on: bool,
    },
    /// The message asks this subagent.
    Subagent {
        name: String,
        description: Option<String>,
    },
    File {
        path: String,
    },
    Resource(FolderResource),
    Extensions,
}

impl Offer {
    /// Whether a press on it does something.
    pub const fn is_enabled(&self) -> bool {
        !matches!(self, Self::Plan { enabled: false, .. })
    }
}

/// The part of the list a group of offers stands under.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OfferSection {
    BuiltinCommands,
    Skills,
    ProjectCommands,
    ConnectorCommands,
    Add,
    Subagents,
    Files,
    Resources,
    Extensions,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OfferGroup {
    /// `None` for what a search found, in the order of how well it fits.
    pub section: Option<OfferSection>,
    pub offers: Vec<Offer>,
}

/// How well a command fits `query`: its name begins with it, has it, or its description has it.
fn fit(name: &str, description: &str, query: &str) -> Option<u8> {
    let (name, description) = (name.to_lowercase(), description.to_lowercase());
    if name.starts_with(query) {
        Some(0)
    } else if name.contains(query) {
        Some(1)
    } else {
        description.contains(query).then_some(2)
    }
}

/// The commands for `query`: all of them by where they are from and then by name, or what fits, the best
/// first. `says` is what the page shows as the description of a command, in which is searched too.
pub fn commands_for(offers: &FolderOffers, query: &str, says: impl Fn(&FolderCommand) -> String) -> Vec<OfferGroup> {
    let query = query.to_lowercase();
    let manages =
        FolderCommand { name: String::from(AGENTS_COMMAND), description: None, origin: CommandOrigin::Builtin };
    let has_own = offers.commands.iter().any(|command| command.name == AGENTS_COMMAND);
    let own = (!has_own).then(|| (manages.clone(), Offer::ManageAgents));
    let folder = offers.commands.iter().map(|command| (command.clone(), Offer::Command(command.clone())));
    let mut listed: Vec<(FolderCommand, Offer)> = folder.chain(own).collect();
    if query.is_empty() {
        listed.sort_by(|(a, _), (b, _)| (a.origin, &a.name).cmp(&(b.origin, &b.name)));
        let sections = [
            (CommandOrigin::Builtin, OfferSection::BuiltinCommands),
            (CommandOrigin::Skill, OfferSection::Skills),
            (CommandOrigin::Project, OfferSection::ProjectCommands),
            (CommandOrigin::Connector, OfferSection::ConnectorCommands),
        ];
        let groups = sections.into_iter().map(|(origin, section)| OfferGroup {
            section: Some(section),
            offers: listed
                .iter()
                .filter(|(command, _)| command.origin == origin)
                .map(|(_, offer)| offer.clone())
                .collect(),
        });
        return groups.filter(|group| !group.offers.is_empty()).collect();
    }
    let mut fitting: Vec<(u8, String, Offer)> = listed
        .into_iter()
        .filter_map(|(command, offer)| {
            let description = format!("{} {}", command.description.as_deref().unwrap_or_default(), says(&command));
            Some((fit(&command.name, &description, &query)?, command.name, offer))
        })
        .collect();
    fitting.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
    let offers: Vec<Offer> = fitting.into_iter().map(|(_, _, offer)| offer).collect();
    if offers.is_empty() { Vec::new() } else { vec![OfferGroup { section: None, offers }] }
}

/// What an `@` can change of a chat.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MentioningChat<'a> {
    /// The agent the next message goes to.
    pub agent: &'a str,
    /// Whether its tier has that agent for it, so that no other can be picked.
    pub is_of_tier: bool,
    /// Whether anything was sent in it, so that it has a terminal of its own.
    pub is_begun: bool,
    /// Whether user-defined custom agents are offered in the list.
    pub show_custom_agents: bool,
}

/// What a message can name for `query`, by its kind. `found` are the files the engine found for it, and `says`
/// is what the page shows of an offer, in which is searched.
pub fn mentions_for(
    offers: &FolderOffers,
    chat: MentioningChat<'_>,
    query: &str,
    found: &[String],
    says: impl Fn(&Offer) -> String,
) -> Vec<OfferGroup> {
    let query = query.to_lowercase();
    let fits = |text: &str| text.to_lowercase().contains(&query);
    let is_own = |agent: &&FolderAgent| {
        let of_a_tier = codepuppy_contracts::permissions::PermissionTier::ALL;
        !of_a_tier.into_iter().any(|tier| tier.agent_name() == Some(agent.name.as_str()))
    };
    let is_visible = |agent: &&FolderAgent| chat.show_custom_agents || agent.is_builtin || chat.agent == agent.name;
    let agents = || offers.agents.iter().filter(is_own).filter(is_visible);

    let mut add = vec![Offer::Attach];
    add.extend(chat.is_begun.then_some(Offer::OpenTerminal));
    add.push(Offer::Plan { on: chat.agent == PLAN_AGENT, enabled: !chat.is_of_tier });
    add.extend(
        agents()
            .filter(|agent| agent.role == AgentRole::Primary && !ENGINE_AGENTS.contains(&&*agent.name))
            .map(|agent| Offer::Agent { name: agent.name.clone(), on: chat.agent == agent.name }),
    );
    add.retain(|offer| fits(&says(offer)));
    let subagents = agents()
        .filter(|agent| agent.role != AgentRole::Primary)
        .map(|agent| Offer::Subagent { name: agent.name.clone(), description: agent.description.clone() });
    let subagents = subagents.filter(|offer| fits(&says(offer))).collect();
    let files: Vec<&String> = if query.is_empty() {
        offers.changed_files.iter().take(CHANGED_FILES_LISTED).collect()
    } else {
        found.iter().filter(|path| fits(path)).take(FILES_LISTED).collect()
    };
    let files = files.into_iter().map(|path| Offer::File { path: path.clone() }).collect();
    let resources =
        offers.resources.iter().filter(|known| [&known.name, &known.uri, &known.server].iter().any(|t| fits(t)));
    let resources = resources.take(RESOURCES_LISTED).cloned().map(Offer::Resource).collect();
    let extensions = Some(Offer::Extensions).filter(|offer| fits(&says(offer))).into_iter().collect();

    let groups = [
        (OfferSection::Add, add),
        (OfferSection::Subagents, subagents),
        (OfferSection::Files, files),
        (OfferSection::Resources, resources),
        (OfferSection::Extensions, extensions),
    ];
    let groups = groups.into_iter().map(|(section, offers)| OfferGroup { section: Some(section), offers });
    // Before anything is searched for, the files say how to find one.
    groups
        .filter(|group| !group.offers.is_empty() || (query.is_empty() && group.section == Some(OfferSection::Files)))
        .collect()
}

/// Something the user picked from the list for a message, which its text shows as `written`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mention {
    pub written: String,
    pub of: Mentioned,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Mentioned {
    Subagent {
        name: String,
    },
    /// By its address.
    File {
        url: String,
        name: String,
    },
    /// What the text calls, which may not be the only one of its name.
    Called {
        kind: CallKind,
    },
    /// Nothing that was picked: the user pressed that the last turn is to go on, and this is all the text says.
    GoesOn,
}

/// Which of `mentions` the reader of `text` sees in it, each with where. A name counts where it stands whole:
/// `@notes.md.txt` is no mention of `notes.md`. Of several things of one name as many count as the text has places
/// for, those that were picked last. What it [calls](slash_call) has one place.
pub fn mentioned_in<'a>(text: &str, mentions: &'a [Mention]) -> Vec<(usize, &'a Mention)> {
    let name = slash_call(text).map(|(name, _)| name);
    let is_called = |mention: &&Mention| {
        matches!(mention.of, Mentioned::Called { .. }) && name.is_some() && mention.written.strip_prefix('/') == name
    };
    let called = mentions.iter().rfind(is_called).map(|mention| (text.len() - text.trim_start().len(), mention));
    let goes_on = mentions.iter().find(|mention| mention.of == Mentioned::GoesOn && mention.written == text);
    let called = called.or(goes_on.map(|mention| (0, mention)));
    let mut places: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    let mut from = 0;
    while let Some(at) = text[from..].find('@').map(|at| from + at) {
        let is_here = |mention: &&Mention| text[at..].strip_prefix(&*mention.written).is_some_and(is_end_of_name);
        let here = mentions.iter().filter(is_here).map(|mention| &*mention.written).max_by_key(|name| name.len());
        if let Some(name) = here {
            places.entry(name).or_default().push(at);
        }
        from = at + here.map_or(1, |name| name.len().max(1));
    }
    let of_name = |mentions: &[Mention], name: &str| mentions.iter().filter(|mention| mention.written == name).count();
    let place = |(index, mention): (usize, &'a Mention)| {
        let places = places.get(&*mention.written)?;
        let later = of_name(&mentions[index + 1..], &mention.written);
        let shown = places.len().min(of_name(mentions, &mention.written));
        Some((*places.get(shown.checked_sub(later + 1)?)?, mention))
    };
    called.into_iter().chain(mentions.iter().enumerate().filter_map(place)).collect()
}

/// Whether a name that `rest` comes after is over there. A stop or a comma behind it is not of the name.
fn is_end_of_name(rest: &str) -> bool {
    let mut rest = rest.chars();
    let next = match rest.next() {
        Some('.' | '-' | '/') => rest.next(),
        next => next,
    };
    !next.is_some_and(|letter| letter.is_ascii_alphanumeric() || letter == '_')
}

/// The parts `mentions` add to a prompt that says `text`. What was taken out of the text again is not sent.
pub fn mention_parts(text: &str, mentions: &[Mention]) -> Vec<PromptPartSnapshotV1> {
    let part = |(at, mention): (usize, &Mention)| {
        // The engine counts as JavaScript does.
        let start = text[..at].encode_utf16().count();
        match &mention.of {
            Mentioned::Subagent { name } => PromptPartSnapshotV1::Agent {
                name: name.clone(),
                start,
                end: start + mention.written.encode_utf16().count(),
                text: mention.written.clone(),
            },
            Mentioned::File { url, name } => PromptPartSnapshotV1::File {
                mime: String::from("text/plain"),
                url: url.clone(),
                filename: Some(name.clone()),
            },
            Mentioned::Called { kind } => PromptPartSnapshotV1::Call { kind: *kind },
            Mentioned::GoesOn => PromptPartSnapshotV1::GoesOn,
        }
    };
    mentioned_in(text, mentions).into_iter().map(part).collect()
}

/// Which of the `files` of a message, each with its address and its name, its `text` mentions, as [`pick`] had them
/// written. `address` is the address of a file by its path in the folder.
pub fn files_named_in<'a>(
    text: &str,
    files: impl IntoIterator<Item = (&'a str, &'a str)>,
    address: impl Fn(&str) -> String,
) -> Vec<Mention> {
    let ends_in = |name: &str| text.match_indices(name).map(|(at, _)| at + name.len()).collect::<Vec<_>>();
    let mention = |(url, name): (&str, &str)| {
        // The name of a folder has a line behind it.
        let ends = ends_in(name).into_iter().chain(ends_in(&format!("{name}/"))).collect::<Vec<_>>();
        let starts = text.match_indices('@').map(|(at, _)| at);
        let places = starts.flat_map(|at| ends.iter().filter(move |end| at < **end).map(move |end| &text[at..*end]));
        let written = places.into_iter().find(|written| address(&written[1..]) == url)?.to_owned();
        Some(Mention { written, of: Mentioned::File { url: url.to_owned(), name: name.to_owned() } })
    };
    files.into_iter().filter_map(mention).collect()
}

/// What a pick makes of the text, and what it does besides.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Picked {
    pub text: String,
    pub mention: Option<Mention>,
    pub then: Then,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Then {
    /// The user goes on typing.
    Type,
    /// The next messages of the chat go to this agent.
    WorkAs(String),
    Attach,
    OpenTerminal,
    ManageAgents,
    ManageExtensions,
}

/// The user picks `offer` for `text`. `address` is the address of a file by its path in the folder. `None` for
/// an offer that cannot be picked.
pub fn pick(text: &str, offer: &Offer, address: impl Fn(&str) -> String) -> Option<Picked> {
    let does = |then| Picked { text: without_question(text), mention: None, then };
    let says = |written: String, of: Option<Mentioned>| Picked {
        text: with_mention(text, &written),
        mention: of.map(|of| Mention { written, of }),
        then: Then::Type,
    };
    let turned = |name: &str, on: bool| Then::WorkAs(String::from(if on { ENGINE_AGENT } else { name }));
    Some(match offer {
        Offer::Command(command) => {
            let kind = match command.origin {
                CommandOrigin::Skill => CallKind::Skill,
                CommandOrigin::Builtin | CommandOrigin::Project | CommandOrigin::Connector => CallKind::Command,
            };
            let written = format!("/{}", command.name);
            let text = format!("{written} ");
            Picked { text, mention: Some(Mention { written, of: Mentioned::Called { kind } }), then: Then::Type }
        }
        Offer::ManageAgents => does(Then::ManageAgents),
        Offer::Attach => does(Then::Attach),
        Offer::OpenTerminal => does(Then::OpenTerminal),
        Offer::Plan { enabled: false, .. } => return None,
        Offer::Plan { on, .. } => does(turned(PLAN_AGENT, *on)),
        Offer::Agent { name, on } => does(turned(name, *on)),
        Offer::Subagent { name, .. } => says(format!("@{name}"), Some(Mentioned::Subagent { name: name.clone() })),
        Offer::File { path } => {
            let name = path.trim_end_matches('/').rsplit('/').next().unwrap_or(path).to_owned();
            says(format!("@{path}"), Some(Mentioned::File { url: address(path), name }))
        }
        // The model reads it by its connector and its address, which is all the message says.
        Offer::Resource(resource) => says(format!("@{}:{}", resource.server, resource.uri), None),
        Offer::Extensions => does(Then::ManageExtensions),
    })
}

/// `text` with `written` and a space in the place of the word that asked for it.
fn with_mention(text: &str, written: &str) -> String {
    match Asked::of(text) {
        Some(Asked::Mention { start, .. }) => format!("{}{written} ", &text[..start]),
        Some(Asked::Command { .. }) | None => format!("{text}{written} "),
    }
}

/// `text` without the word that asked for the list.
fn without_question(text: &str) -> String {
    match Asked::of(text) {
        Some(Asked::Mention { start, .. }) => text[..start].to_owned(),
        Some(Asked::Command { .. }) => String::new(),
        None => text.to_owned(),
    }
}

/// A message that calls something instead of being sent as it was written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SlashCall<'a> {
    pub kind: CallKind,
    pub name: &'a str,
    pub said: &'a str,
}

/// What a command makes in its chat, besides the subagents that it has work for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MadeKind {
    /// A message of the user.
    Said,
    /// A notice, which names it.
    Notice,
}

/// What came to a chat since a command, of one kind.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CameSince<'a> {
    /// The ids, the newest first, each with whether it is there because of that command and of no other one.
    pub ids: Vec<(&'a str, bool)>,
    /// Whether nothing is missing. The chat may not have any more what it had last before the command, as after a revert.
    /// More can have gone with that, so nobody can say then what did not come.
    pub is_all: bool,
}

/// A command that goes to its chat. The engine takes no id for one and says nothing of the message it makes, so
/// what one did is seen by what its chat has now and did not have before it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SentCommand {
    pub name: String,
    /// The messages its chat had, by their ids: the last few of each kind and all that waited.
    pub messages: BTreeSet<String>,
    /// Where its chat stood: the last message of each kind there. It had none of a kind that is missing.
    pub last: BTreeMap<MadeKind, String>,
    /// The chats that worked for its chat, by theirs.
    pub helpers: BTreeSet<String>,
    /// The commands that went to its chat while nobody knew what became of this one, by their messages here, each with
    /// what the chat had more by then: what came after that can be theirs.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub others: BTreeMap<MessageId, SentCommand>,
    /// Whether it is a prompt of a connector.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub by_connector: bool,
}

impl SentCommand {
    /// Whether its chat had `id`, of a message or of a chat that works for it, before this command.
    pub fn had(&self, id: &str) -> bool {
        self.messages.contains(id) || self.helpers.contains(id)
    }

    /// Whether `id`, which its chat did not have before, is there because of this command and of no other one: it was
    /// there before every other one went to the chat, or it `names` this one and that one is called something else.
    pub fn has_made(&self, id: &str, names: bool) -> bool {
        self.others.values().all(|other| other.had(id) || names && other.name != self.name)
    }

    /// What came since this command of `chat`, the ids of the messages of `kind` that its chat has, the newest first.
    /// Those before the `last` one of them that it had are not looked at.
    pub fn came_since<'a>(&self, kind: MadeKind, chat: impl Iterator<Item = &'a str> + Clone) -> CameSince<'a> {
        let (ids, is_all) = self.since(kind, chat.clone());
        let others: Vec<_> = self.others.values().map(|other| (other, other.since(kind, chat.clone()))).collect();
        let can_be_of = |(other, (since, is_all)): &(&Self, (Vec<&str>, bool)), id: &str| {
            let has_come = !other.had(id) && (since.contains(&id) || !is_all);
            has_come && (kind == MadeKind::Said || other.name == self.name)
        };
        let is_its = |id| !others.iter().any(|other| can_be_of(other, id));
        let ids = ids.into_iter().filter(|id| !self.had(id)).map(|id| (id, is_its(id))).collect();
        CameSince { ids, is_all }
    }

    /// The same with those that waited before it, and whatever another command made. One that is newer than any that is
    /// known of before came since, for those are the last few it had.
    fn since<'a>(&self, kind: MadeKind, chat: impl Iterator<Item = &'a str>) -> (Vec<&'a str>, bool) {
        let last = self.last.get(&kind).map(String::as_str);
        let (mut ids, mut known) = (Vec::new(), 0);
        for id in chat {
            if last == Some(id) {
                return (ids, true);
            }
            ids.push(id);
            if self.messages.contains(id) {
                known = ids.len();
            }
        }
        if last.is_some() {
            ids.truncate(known);
        }
        (ids, last.is_none())
    }

    /// The same command, as if none of those `alike` had gone to its chat.
    pub(crate) fn but_for(&self, alike: &BTreeSet<MessageId>) -> Self {
        let mut sent = self.clone();
        sent.others.retain(|other, _| !alike.contains(other));
        sent
    }

    /// Whether its chat has by now what it had before this command.
    pub(crate) fn has_seen_all(&self, now: &Self) -> bool {
        (&self.name, &self.messages, &self.helpers) == (&now.name, &now.messages, &now.helpers)
    }

    /// The same command, with nothing its chat had before it: all that comes can be of it.
    pub(crate) fn as_named(&self) -> Self {
        Self { name: self.name.clone(), ..Self::default() }
    }

    /// `other` goes to its chat as `message`.
    pub(crate) fn is_followed_by(&mut self, message: &MessageId, other: &Self) {
        let since = |had: &BTreeSet<String>, before: &BTreeSet<String>| had.difference(before).cloned().collect();
        let (messages, helpers) = (since(&other.messages, &self.messages), since(&other.helpers, &self.helpers));
        let (name, last) = (other.name.clone(), other.last.clone());
        let other = Self { name, messages, last, helpers, ..Self::default() };
        self.others.insert(message.clone(), other);
    }
}

/// What is known of the command a message goes out as, before it does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Looked<'a> {
    /// Its chat was looked at and that is written down. It did not go out.
    Kept(&'a SentCommand),
    /// It went out, and nobody knows what became of it.
    WentOut(&'a SentCommand),
}

/// What `text` would call and what it says to it, when its folder has something of that name.
pub fn slash_call(text: &str) -> Option<(&str, &str)> {
    let text = text.trim().strip_prefix('/')?;
    let (name, said) = text.split_once(' ').unwrap_or((text, ""));
    (!name.is_empty()).then_some((name, said))
}
