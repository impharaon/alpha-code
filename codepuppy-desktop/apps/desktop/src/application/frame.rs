//! Frame projection: what one window draws now, recorded as what it showed.

use codepuppy_ui::{Columns, I18nCatalog, PageRoom};

use super::system::broken::{Step, holds_a_page, instead_of, unless_it_fails};
use super::*;
use crate::bindings::gone;
use crate::shell::SystemAsk;
use crate::windows::{PresentedSettings, PresentedWorkspace};

impl HostCore {
    /// What every place of `window` shows now under `settings`, with what the rail and the sidebar are drawn
    /// from. All of it is of that one revision, which whoever asks has read.
    fn places(&self, window: WindowId, settings: &SettingsSnapshot) -> Option<Places> {
        let state = self.windows.get(&window)?;
        let account = self.account_frame();
        let models = self.window_models(window, settings);
        let surface = state.summary.surface;
        // A page that failed is left alone until the user wants it again.
        let mut broken = state.parts.system().broken_on(surface);
        let of_workspace = if surface == Surface::Workspace { Place::Page } else { Place::Rail };
        let shows_workspace = state.shows(Surface::Workspace) && !broken.contains(&of_workspace);
        let workspace = shows_workspace.then(|| {
            let workspace = state.chat.as_ref().map(|chat| chat.workspace.clone());
            let props = unless_it_fails(of_workspace, Step::Facts, || self.workspace_page_props(window, state));
            if props.is_none() {
                broken.push(of_workspace);
            }
            Some(PresentedWorkspace { workspace, props: props? })
        });
        let workspace = workspace.flatten();
        let page = (!broken.contains(&Place::Page)).then(|| {
            unless_it_fails(Place::Page, Step::Facts, || match surface {
                Surface::Settings => Some(PresentedPage::Settings(Box::new(PresentedSettings {
                    rules: state.parts.approvals().saved_rules().cloned(),
                    tools: state.parts.tool_rules().of().cloned(),
                    props: self.settings_props(window, state, settings),
                }))),
                Surface::Models if state.parts.models().shows_providers() => {
                    Some(PresentedPage::Providers(Box::new(self.providers_props(state, settings, &models))))
                }
                Surface::Models => {
                    Some(PresentedPage::Models(Box::new(self.models_props(window, state, settings, &models))))
                }
                Surface::Customization => {
                    Some(PresentedPage::Customization(Box::new(self.customization_props(window, state))))
                }
                Surface::Automations => {
                    Some(PresentedPage::Automations(Box::new(self.automation_props(state, settings))))
                }
                Surface::Conversation if !state.misses_chat() => {
                    Some(PresentedPage::Conversation(Box::new(self.chat_page(window, state, &models))))
                }
                Surface::Account => {
                    Some(PresentedPage::Account(Box::new(self.account_props_from(&account, state.summary.locale))))
                }
                Surface::Conversation | Surface::Workspace => None,
            })
        });
        if page.as_ref().is_some_and(Option::is_none) {
            broken.push(Place::Page);
        }
        let page = page.flatten().flatten();
        let sidebar = self.sidebar(window, state, settings);
        let problems = self.problem_views(state);
        let drawing = Drawing {
            window,
            state,
            account: &account,
            models: &models,
            workspace: workspace.as_ref(),
            page: page.as_ref(),
            sidebar: &sidebar,
            problems: &problems,
        };
        let mut nodes = BTreeMap::new();
        for place in Place::ALL {
            let draws = || self.draw(place, &drawing, settings);
            let drawn = match holds_a_page(place) {
                true if broken.contains(&place) => None,
                true => unless_it_fails(place, Step::Page, draws),
                false => Some(draws()),
            };
            if drawn.is_none() && !broken.contains(&place) {
                broken.push(place);
            }
            if let Some(node) = drawn.unwrap_or_else(|| Some(instead_of(place))) {
                nodes.insert(place, node);
            }
        }
        if let Some(open) = &state.page_composing {
            nodes.values_mut().for_each(|node| node.show_composition(open.field, &open.shown));
        }
        let (account_epoch, reading) = (account.epoch, account.reading);
        let account = reading.and_then(|reading| reading.snapshot.account);
        Some(Places { nodes, workspace, page, sidebar, problems, broken, account_epoch, account })
    }

    /// What the title bar of `window` says, whose state is `state`.
    fn title(&self, window: WindowId, state: &WindowState) -> WindowTitle {
        let catalog = I18nCatalog::new(state.summary.locale);
        let surface = state.summary.surface;
        let page = catalog.text(match surface {
            Surface::Settings => state.parts.settings().section().message(),
            surface => surface.label(),
        });
        let name = match surface.mode() {
            SurfaceMode::Chat if shows_no_chat(state) => String::new(),
            SurfaceMode::Settings => format!("{} › {page}", catalog.text(Message::SettingsTitle)),
            SurfaceMode::Chat => match self.chat_title(window, state) {
                Some(title) => return title,
                None => page.to_owned(),
            },
            SurfaceMode::Extensions | SurfaceMode::Automations => page.to_owned(),
        };
        WindowTitle { name, ..WindowTitle::default() }
    }
}

/// What the title bar of a window says.
#[derive(Default)]
pub(crate) struct WindowTitle {
    /// What the page is in: the folder of a chat.
    pub(crate) within: Option<String>,
    pub(crate) name: String,
    /// What a chat is at.
    pub(crate) status: Option<Node>,
}

/// Whether the page of `state` stands for a chat that is gone.
fn shows_no_chat(state: &WindowState) -> bool {
    state.summary.surface == Surface::Conversation && state.misses_chat()
}

/// The trees of one window by the place each stands in.
struct Places {
    nodes: BTreeMap<Place, Node>,
    workspace: Option<PresentedWorkspace>,
    page: Option<PresentedPage>,
    sidebar: Sidebar,
    problems: Vec<ProblemView>,
    /// The places whose page failed.
    broken: Vec<Place>,
    account_epoch: AccountEpoch,
    account: Option<AccountId>,
}

impl DesktopHost {
    /// The page tree `window` would render now; with the rail open beside it, both.
    pub fn page(&self, window: WindowId) -> Option<Node> {
        let core = self.core.borrow();
        let mut nodes = core.places(window, &core.settings.shared_snapshot())?.nodes;
        let page = nodes.remove(&Place::Page)?;
        Some(match nodes.remove(&Place::Rail) {
            Some(rail) => Node::Column { key: "app/pages", children: vec![page, rail] },
            None => page,
        })
    }

    /// What `place` of `window` would show now.
    pub fn place(&self, window: WindowId, place: Place) -> Option<Node> {
        let core = self.core.borrow();
        core.places(window, &core.settings.shared_snapshot())?.nodes.remove(&place)
    }
}

/// What one frame of a window draws.
pub(crate) enum Frame {
    /// The window was closed; it draws nothing until Rune drops it.
    Closed {
        locale: Locale,
        theme: DesktopTheme,
    },
    Open(Box<OpenFrame>),
}

/// What an open window draws: its places under its own theme, its columns, and the account epoch its
/// account presses carry.
pub(crate) struct OpenFrame {
    pub(crate) summary: WindowSummary,
    pub(crate) theme: DesktopTheme,
    pub(crate) title: WindowTitle,
    /// The room the page has beside the columns.
    pub(crate) room: PageRoom,
    pub(crate) columns: Columns,
    pub(crate) places: BTreeMap<Place, Node>,
    pub(crate) account_epoch: AccountEpoch,
}

impl DesktopHost {
    /// Projects `window` for one frame and records it as what the window showed: its next edits
    /// are based on it and its account presses carry its account epoch. On its first frame a
    /// window takes the deep-link stream and what waited for it. `width` is how wide the window is.
    pub(crate) fn present(&self, window: WindowId, env: Env, width: f32) -> Frame {
        let mut guard = self.core.borrow_mut();
        let core = &mut *guard;
        core.mark(StartupMilestone::FirstFrame);
        core.kernel.diagnostics.frame().watch_current_thread();
        core.kernel.diagnostics.enter_phase(codepuppy_contracts::runtime::StartupPhase::L1);
        if let Some(state) = core.windows.get_mut(&window)
            && !state.links_ready
        {
            state.links_ready = true;
            let links = core.links.mark_ready(window).into_iter();
            state.opening.extend(links.map(|route| Opening::Link { route, by_user: false }));
            core.open_waiting(window);
            core.observe_home(window);
        }
        if let Some(state) = core.windows.get_mut(&window) {
            state.columns.fit(width);
        }
        let settings = core.settings.shared_snapshot();
        let ui = ui_value(&settings);
        let places = core.places(window, &settings);
        if let Some(places) = &places {
            core.found_broken(window, &places.broken);
        }
        let title = core.windows.get(&window).map(|state| core.title(window, state));
        let is_gone = core.windows.get(&window).is_some_and(shows_no_chat);
        let generation = core.kernel.generation;
        let approval =
            core.windows.get(&window).and_then(|state| core.shown_approval(state)).map(PendingApproval::presented);
        let elicitation = core.elicitation_in(window).map(|asked| asked.prompt.id.clone());
        let offers = core.open_offers(window).map(|open| open.lines());
        let draft = core.draft_key(window);
        let (Some(state), Some(places)) = (core.windows.get_mut(&window), places) else {
            let look = DesktopTheme::for_env(ui.appearance.color_scheme, env, ui.appearance.font_size);
            return Frame::Closed { locale: core.kernel.locale, theme: look };
        };
        let summary = state.summary;
        let palette = state.parts.palette().rows();
        let project = state.parts.extensions().project_known().cloned();
        let scheme = state.scheme(settings.ui.as_ref().map(|ui| ui.value.appearance.color_scheme));
        let theme = DesktopTheme::for_env(scheme, env, ui.appearance.font_size);
        let was_gone = state.presented.as_ref().is_some_and(|before| {
            before.places.get(&Place::Page).is_some_and(|page| page.find(gone::GONE_KEY).is_some())
        });
        let is_chat =
            !places.broken.contains(&Place::Page) && matches!(places.page, Some(PresentedPage::Conversation(_)));
        let room = match is_chat {
            true => PageRoom::Whole,
            false if is_gone => PageRoom::Width,
            false => PageRoom::Column,
        };
        let account_epoch = places.account_epoch;
        state.presented = Some(Arc::new(Presented {
            surface: summary.surface,
            theme,
            system_dark: env.system_dark,
            settings: settings.ui.clone(),
            document: settings.state,
            account_epoch,
            account: places.account,
            followup: ui.general.followup,
            font_size: ui.appearance.font_size,
            places: places.nodes.clone(),
            approval,
            elicitation,
            draft,
            sidebar: places.sidebar,
            problems: places.problems,
            offers,
            palette,
            project,
            workspace: places.workspace,
            page: places.page,
        }));
        state.rendered_generation = generation;
        state.is_changed = false;
        let (title, columns, places) = (title.unwrap_or_default(), state.columns, places.nodes);
        if core.may_begin().is_ok() {
            core.follow_looks();
        }
        if is_gone && !was_gone {
            // What had the keyboard on the page before is gone with the chat.
            core.windows.ask_system(window, SystemAsk::Focus(gone::NEW_KEY));
        }
        Frame::Open(Box::new(OpenFrame { summary, theme, title, room, columns, places, account_epoch }))
    }
}

#[cfg(test)]
mod tests;
