//! The page of a chat in a window: the chat itself with what it is worked on with, which are the models, the
//! folders and the way to plan first.

use codepuppy_session::composer::PLAN_AGENT;
use codepuppy_ui::I18nCatalog;
use feature_conversation::{FolderView, HistoryView, PageAction, PlanView, ViewProps};

use super::*;
use crate::application::frame::WindowTitle;
use crate::bindings::conversation::WaitsFor;
use crate::shell::SystemAsk;

impl HostCore {
    /// What the page of the chat in `state` shows.
    pub(in crate::application) fn chat_page(
        &self,
        window: WindowId,
        state: &WindowState,
        models: &ModelsSnapshot,
    ) -> ViewProps {
        let mut props = self.conversation_props(window, state);
        let session = props.session.as_ref();
        if let Some(timeline) = session.and_then(|session| self.conversation.snapshot().timeline(session)) {
            let (catalog, ahead) = (I18nCatalog::new(state.summary.locale), self.shell.offset_minutes());
            let hour = |at| conversation_binding::hour(at, ahead, &catalog);
            props.turns = conversation_binding::turns(&props, timeline, models, hour);
        }
        self.show_surroundings(&mut props, window, state, models);
        if let (Some(shown), Some(asked)) = (props.elicitation.as_mut(), self.elicitation_in(window)) {
            shown.is_unfilled = state.parts.conversation().unfilled.as_ref() == Some(&asked.prompt.id);
        }
        props
    }

    /// What the title bar says of the chat `state` is in: the folder it is in, its name and what it is at. `None`
    /// for a new one.
    pub(in crate::application) fn chat_title(&self, state: &WindowState) -> Option<WindowTitle> {
        let (snapshot, catalog) = (self.conversation.snapshot(), I18nCatalog::new(state.summary.locale));
        let chat = state.chat.as_ref()?;
        let session = chat.session.as_ref()?;
        let asks = self.approvals.view().pending.iter().any(|pending| pending.session == *session);
        let is_asked = || snapshot.elicitation_in(Some(session)).is_some_and(|asked| asked.is_open());
        let waits = if asks { Some(WaitsFor::Approval) } else { is_asked().then_some(WaitsFor::Answer) };
        let timeline = snapshot.timeline(session);
        let status = timeline.and_then(|timeline| conversation_binding::chat_status(timeline, waits));
        Some(WindowTitle {
            within: snapshot.folder_names(std::slice::from_ref(&chat.directory)).pop(),
            name: snapshot.chat_name(session).unwrap_or_else(|| catalog.text(Message::NavConversation).to_owned()),
            status: status.map(Node::from),
        })
    }

    /// The form `window` shows says from now on what it lacks.
    fn name_missing(&mut self, window: WindowId) {
        let Some(id) = self.elicitation_in(window).map(|asked| asked.prompt.id.clone()) else { return };
        if let Some(part) = self.own::<ConversationScope>().window(window) {
            part.unfilled = Some(id);
        }
        self.windows.redraw(window);
    }

    /// The page a press in `window` is judged against.
    pub(super) fn pressed_chat(&self, window: WindowId, state: &WindowState) -> ViewProps {
        self.chat_page(window, state, &self.window_models(window, &self.settings.shared_snapshot()))
    }

    /// What the title bar has for the chat of `window`.
    pub(in crate::application) fn chat_tools(&self, window: WindowId, state: &WindowState) -> Option<Node> {
        let session = state.chat.as_ref().and_then(|chat| chat.session.clone())?;
        let mut props = ViewProps::new(Some(session));
        self.show_record(window, &mut props);
        feature_conversation::tools(&props)
    }

    /// Puts what `window` has around its chat on `props`.
    fn show_surroundings(&self, props: &mut ViewProps, window: WindowId, state: &WindowState, models: &ModelsSnapshot) {
        let (snapshot, catalog) = (self.conversation.snapshot(), I18nCatalog::new(state.summary.locale));
        props.locale = state.summary.locale;
        let list = state.summary.picker_open.then(|| {
            let query = state.parts.models().picker_query();
            conversation_binding::models_list(models, &self.byok_rows(), query, &catalog)
        });
        props.models = conversation_binding::models_view(models, list);
        if let Some(key) = self.draft_key(window) {
            let tier = snapshot.tier(&key).unwrap_or_default();
            // A tier with an agent of its own goes before what was picked, which holds again behind it.
            let picked = snapshot.drafts.get(&key).and_then(|draft| draft.agent.as_deref());
            props.plan = PlanView {
                is_on: picked == Some(PLAN_AGENT) || self.conversation.session.works_as(&key) == PLAN_AGENT,
                locked: tier.agent_name().map(|_| catalog.tier_has_its_agent(tier)),
            };
        }
        let projects = snapshot.projects(&self.shell.layout().archived_projects, |_| 0);
        props.folder = state.chat.as_ref().map(|chat| chat.directory.clone());
        if let Some(folder) = &props.folder {
            let known = projects.iter().find(|project| project.folder == *folder).map(|project| project.name.clone());
            let own = || snapshot.folder_names(std::slice::from_ref(folder)).pop();
            props.folder_name = known.or_else(own).unwrap_or_default();
        }
        let default = self.workspace.default_folder().or(snapshot.projects.default_folder());
        let is_default = |folder: &CanonicalDirectory| Some(folder) == default;
        // Whoever has no chat in it yet can still begin one there.
        let unused = default.filter(|default| projects.iter().all(|project| project.folder != **default));
        let unused = unused.and_then(|folder| {
            let name = snapshot.folder_names(std::slice::from_ref(folder)).pop()?;
            Some(FolderView { folder: folder.clone(), name, is_default: true })
        });
        let named = projects.into_iter().map(|project| FolderView {
            is_default: is_default(&project.folder),
            folder: project.folder,
            name: project.name,
        });
        props.folders = unused.into_iter().chain(named).collect();
        if let Some(session) = props.session.as_ref().filter(|session| self.server.is_awaited(session)) {
            let is_due = self.server.is_history_due(session);
            props.history = if is_due { HistoryView::Reading } else { HistoryView::Unread };
        }
    }
}

impl DesktopHost {
    /// Does what the page of the chat in `window` asks for beside the chat itself.
    pub(super) fn chat_page_action(&self, window: WindowId, action: PageAction) -> Result<(), HostError> {
        match action {
            PageAction::NameMissing => {
                self.core.borrow_mut().name_missing(window);
                Ok(())
            }
            PageAction::ToggleModels => {
                // The list opens with all of them.
                self.picker_action(window, PickerAction::SetSearchQuery(String::new()))?;
                self.models_action(window, ModelsAction::TogglePicker)
            }
            PageAction::SelectModel(model) => self.picker_action(window, PickerAction::Select(model)),
            PageAction::SelectEffort(level) => self.picker_action(window, PickerAction::SelectVariant(level)),
            PageAction::AddProvider => self.picker_action(window, PickerAction::AddCustomProvider),
            PageAction::EnterKey(provider) => {
                self.picker_action(window, PickerAction::EditByokKey(provider))?;
                self.set_surface(window, Surface::Models);
                Ok(())
            }
            PageAction::SignIn => self.run_command(window, Command::AccountSignIn),
            PageAction::OpenAccount => self.run_command(window, Command::SurfaceAccount),
            PageAction::TogglePlan => self.core.borrow_mut().turn_plan(window),
            PageAction::OpenFolder(folder) => {
                self.workspace_action(window, WorkspaceAction::OpenDirectory { path: folder.as_str().to_owned() })
            }
            PageAction::ChooseFolder => self.run_command(window, Command::WorkspaceChoose),
            PageAction::NameFiles => {
                self.models_action(window, ModelsAction::AppendDraft(String::from("@")))?;
                let ask = SystemAsk::Focus(feature_conversation::COMPOSER);
                self.core.borrow_mut().windows.ask_system(window, ask);
                Ok(())
            }
            PageAction::OpenPlugins => {
                self.set_surface(window, Surface::Customization);
                Ok(())
            }
            PageAction::ClearQueue => {
                let queue = {
                    let core = self.core.borrow();
                    let session = core.chat_session(window).ok_or(HostError::NoChatSession)?;
                    let queued = core.conversation.snapshot().timeline(&session).map(|chat| chat.dock().queue());
                    queued.into_iter().flatten().map(|queued| queued.id.clone()).collect::<Vec<_>>()
                };
                // One that cannot be taken back does not keep the others.
                let taken = queue.into_iter().map(|item| {
                    self.conversation_action(window, feature_conversation::FeatureAction::CancelQueued(item))
                });
                let taken: Vec<_> = taken.collect();
                taken.into_iter().collect()
            }
            PageAction::ReadAgain => {
                let mut core = self.core.borrow_mut();
                let session = core.chat_session(window).ok_or(HostError::NoChatSession)?;
                core.kernel.redraw();
                core.open_history(window, &session)
            }
        }
    }
}
