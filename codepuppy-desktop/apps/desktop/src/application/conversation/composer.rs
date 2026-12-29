//! The list a composer opens for a `/` or an `@`: what the folder of the chat has is asked for as it opens,
//! and the files again for every search. What is listed, and what a pick does, `codepuppy_session::composer`
//! decides.

use codepuppy_session::composer::{Asked, FolderOffers, MentioningChat, Offer, OfferGroup, Then};
use codepuppy_session::composer::{ENGINE_AGENT, PLAN_AGENT};
use codepuppy_session::composer::{commands_for, mentions_for, pick};
use codepuppy_ui::I18nCatalog;

use super::*;

/// What one window keeps of the list.
#[derive(Default)]
pub(super) struct ComposerList {
    /// The text the user closed it at. Typing opens it again.
    closed_at: Option<String>,
    /// The line the keys are on.
    marked: usize,
    /// The folder that was asked what it has since the list opened.
    asked_in: Option<CanonicalDirectory>,
    files: FileSearch,
}

impl ComposerList {
    /// Where the keys were and at which text it was closed in `left`, unless it was closed at one since.
    pub(super) fn take_back(&mut self, left: Self) {
        if self.closed_at.is_none() {
            (self.closed_at, self.marked) = (left.closed_at, left.marked);
        }
    }
}

#[derive(Default)]
struct FileSearch {
    /// What `found` was found for, and where.
    of: Option<(CanonicalDirectory, String)>,
    found: Vec<String>,
    /// The engine still looks. What was typed meanwhile is looked for once it answered.
    is_running: bool,
}

/// The open list of a window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::application) struct OpenOffers {
    pub(in crate::application) groups: Vec<OfferGroup>,
    pub(in crate::application) marked: usize,
}

impl OpenOffers {
    /// The lines of all the groups.
    pub(in crate::application) fn lines(&self) -> Vec<Offer> {
        self.groups.iter().flat_map(|group| group.offers.iter().cloned()).collect()
    }

    fn len(&self) -> usize {
        self.groups.iter().map(|group| group.offers.len()).sum()
    }
}

impl Own<'_, ConversationScope> {
    /// Has the chat of `window` plan first, or work again. A permission level with an agent of its own keeps it.
    pub(in crate::application) fn turn_plan(&mut self, window: WindowId) -> Result<(), HostError> {
        let key = self.draft_key(window).ok_or(HostError::NoWorkspace)?;
        let tier = self.snapshot().tier(&key).unwrap_or_default();
        if tier.agent_name().is_none() {
            let plans = self.session.works_as(&key) == PLAN_AGENT;
            let agent = if plans { ENGINE_AGENT } else { PLAN_AGENT };
            let agent = Some(agent.to_owned());
            self.session.apply(codepuppy_session::Command::SetDraftAgent { key, agent })?;
            self.redraw(window);
        }
        Ok(())
    }
}

impl HostCore {
    /// The folder of the chat in `window`.
    pub(in crate::application) fn chat_folder(&self, window: WindowId) -> Option<&CanonicalDirectory> {
        self.windows.get(&window)?.chat.as_ref().map(|chat| &chat.directory)
    }

    /// The list `window` has open over its composer.
    pub(in crate::application) fn open_offers(&self, window: WindowId) -> Option<OpenOffers> {
        let state = self.windows.get(&window).filter(|state| state.summary.surface == Surface::Conversation)?;
        let (key, folder) = (self.draft_key(window)?, self.chat_folder(window)?);
        let text = self.conversation.message_written(&key);
        let list = &state.parts.conversation().list;
        if list.closed_at.as_deref() == Some(text) {
            return None;
        }
        let asked = Asked::of(text)?;
        let nothing = FolderOffers::default();
        let offers = self.conversation.offers.get(folder).unwrap_or(&nothing);
        let catalog = I18nCatalog::new(state.summary.locale);
        let tier = self.conversation.snapshot().tier(&key).unwrap_or_default();
        let says = |offer: &Offer| {
            let (name, detail) = conversation_binding::offer_words(offer, tier, &catalog);
            format!("{name} {detail}")
        };
        let groups = match asked {
            Asked::Command { query } => commands_for(offers, query, |command| says(&Offer::Command(command.clone()))),
            Asked::Mention { query, .. } => {
                let agent = self.conversation.session.works_as(&key);
                let show_custom_agents = ui_value(&self.settings.shared_snapshot()).general.show_custom_agents;
                let chat = MentioningChat {
                    agent: &agent,
                    is_of_tier: tier.agent_name().is_some(),
                    is_begun: key.session.is_some(),
                    show_custom_agents,
                };
                let is_for = |(of, _): &&(CanonicalDirectory, String)| of == folder;
                let found = list.files.of.as_ref().filter(is_for).map_or(&[][..], |_| &list.files.found);
                mentions_for(offers, chat, query, found, says)
            }
        };
        let open = OpenOffers { groups, marked: list.marked };
        let marked = open.marked.min(open.len().saturating_sub(1));
        // Nothing was looked for yet, so there is nothing to say either.
        (open.len() > 0 || !asked.query().is_empty()).then_some(OpenOffers { marked, ..open })
    }

    /// The draft of `window` was written in. The list starts at its first line again, and what it lacks for
    /// what is asked now is asked for.
    pub(in crate::application) fn composer_typed(&mut self, window: WindowId) {
        let shown = self.windows.get(&window).is_some_and(|state| state.summary.surface == Surface::Conversation);
        let (Some(key), Some(folder)) = (self.draft_key(window), self.chat_folder(window).cloned()) else { return };
        let text = self.conversation.message_written(&key).to_owned();
        let asked = Asked::of(&text).filter(|_| shown);
        let mut own = self.own::<ConversationScope>();
        let Some(list) = own.window(window).map(|part| &mut part.list) else { return };
        if asked.is_none() {
            *list = ComposerList { files: std::mem::take(&mut list.files), ..ComposerList::default() };
            return;
        }
        (list.closed_at, list.marked) = (None, 0);
        if list.asked_in.replace(folder.clone()).as_ref() != Some(&folder) {
            self.read_offers(window, folder);
        }
        self.look_for_files(window);
    }

    /// Asks the engine what `folder` has. While it does not say, the list has what it had before.
    fn read_offers(&mut self, window: WindowId, folder: CanonicalDirectory) {
        let Some(engine) = self.server.engine().cloned() else { return };
        let read = move || -> Settle<ConversationScope> {
            let demand = EngineDemand::user("composer.offers");
            let offers = engine.on_connection(demand, |connection| connection.folder_offers(&folder).ok()).flatten();
            Box::new(move |own, _, _| {
                if let Some(offers) = offers {
                    own.offers.insert(folder, offers);
                }
                None
            })
        };
        // Refused, it is asked again when the list opens next.
        let read = Job::on(LaneName::Engine, read).asked_in(window).within(&[Scope::Account]).lost_untold();
        self.submit(read).ok();
    }

    /// Has the engine look for the files the composer of `window` asks for now, one search at a time.
    pub(in crate::application) fn look_for_files(&mut self, window: WindowId) {
        let (Some(key), Some(folder)) = (self.draft_key(window), self.chat_folder(window).cloned()) else { return };
        let Some(engine) = self.server.engine().cloned() else { return };
        let query = match Asked::of(self.conversation.message_written(&key)) {
            Some(Asked::Mention { query, .. }) if !query.is_empty() => query.to_owned(),
            _ => return,
        };
        let mut own = self.own::<ConversationScope>();
        let Some(files) = own.window(window).map(|part| &mut part.list.files) else { return };
        let of = Some((folder, query));
        if files.is_running || files.of == of {
            return;
        }
        files.is_running = true;
        let look = move || -> Settle<ConversationScope> {
            let demand = EngineDemand::user("composer.files");
            let found = of.as_ref().and_then(|(folder, query)| {
                engine.on_connection(demand, |connection| connection.found_files(folder, query).ok()).flatten()
            });
            Box::new(move |own, _, effects| {
                if let Some(files) = own.window(window).map(|part| &mut part.list.files) {
                    *files = FileSearch { of, found: found.unwrap_or_default(), is_running: false };
                    effects.raise(ConversationEffect::LookForFiles(window));
                }
                None
            })
        };
        let look = Job::on(LaneName::Engine, look).asked_in(window).within(&[Scope::Account]).lost_untold();
        let look = look.if_lost(move |own, _, _| {
            if let Some(part) = own.window(window) {
                part.list.files.is_running = false;
            }
        });
        if self.submit(look).is_err()
            && let Some(part) = self.own::<ConversationScope>().window(window)
        {
            part.list.files.is_running = false;
        }
    }
}

impl DesktopHost {
    /// A key while the composer of `window` has its list open. Whether it was for the list.
    pub(in crate::application) fn offers_key(&self, window: WindowId, key: &Key) -> bool {
        let Some(open) = self.core.borrow().open_offers(window) else { return false };
        let count = open.len();
        let marked = match key {
            Key::Escape => {
                let mut core = self.core.borrow_mut();
                let text = core.draft_key(window).map(|key| core.conversation.message_written(&key).to_owned());
                if let Some(part) = core.own::<ConversationScope>().window(window) {
                    part.list.closed_at = text;
                }
                core.windows.redraw(window);
                return true;
            }
            Key::Enter | Key::Tab => {
                if let Some(offer) = open.lines().get(open.marked) {
                    let taken = self.pick_offer(window, offer);
                    self.record_intent_result(window, taken);
                }
                return true;
            }
            _ if count == 0 => return false,
            Key::Down => (open.marked + 1) % count,
            Key::Up => (open.marked + count - 1) % count,
            _ => return false,
        };
        let mut core = self.core.borrow_mut();
        if let Some(part) = core.own::<ConversationScope>().window(window) {
            part.list.marked = marked;
        }
        core.windows.redraw(window);
        true
    }

    /// The line at `index` of the list as `window` last drew it was pressed.
    pub(super) fn press_offer(&self, window: WindowId, index: usize) -> Result<(), HostError> {
        let offer = {
            let core = self.core.borrow();
            let state = core.windows.get(&window).ok_or(HostError::UnknownWindow)?;
            match state.pressed(|drawn| Some(drawn)) {
                Some(drawn) => drawn.offers.as_ref().and_then(|lines| lines.get(index)).cloned(),
                None => core.open_offers(window).and_then(|open| open.lines().into_iter().nth(index)),
            }
        };
        offer.map_or(Ok(()), |offer| self.pick_offer(window, &offer))
    }

    fn pick_offer(&self, window: WindowId, offer: &Offer) -> Result<(), HostError> {
        let then = {
            let mut core = self.core.borrow_mut();
            let key = core.draft_key(window).ok_or(HostError::NoWorkspace)?;
            let folder = core.chat_folder(window).cloned().ok_or(HostError::NoWorkspace)?;
            let address = |path: &str| conversation_binding::address_in(&folder, path);
            let Some(picked) = pick(core.conversation.message_written(&key), offer, address) else { return Ok(()) };
            let then = picked.then.clone();
            core.conversation.session.apply(codepuppy_session::Command::PickOffer { key, picked })?;
            if let Offer::File { path } = offer {
                core.look_at_named_file(window, Path::new(folder.as_str()).join(path));
            }
            core.composer_typed(window);
            core.windows.redraw(window);
            then
        };
        match then {
            Then::Type | Then::WorkAs(_) => Ok(()),
            Then::Attach => self.conversation_action(window, ConversationAction::ChooseFiles),
            Then::OpenTerminal => {
                self.set_surface(window, Surface::Workspace);
                self.workspace_action(window, WorkspaceAction::NewTerminal)
            }
            Then::ManageAgents | Then::ManageExtensions => {
                self.set_surface(window, Surface::Customization);
                Ok(())
            }
        }
    }
}
