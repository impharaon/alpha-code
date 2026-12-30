//! The page of a chat in a window: the chat itself with what it is worked on with, which are the models, the
//! folders and the way to plan first.

use codepuppy_session::composer::PLAN_AGENT;
use codepuppy_ui::I18nCatalog;
use feature_account::WebPage;
use feature_conversation::{FolderView, HistoryView, PageAction, PlanView, StepSignIn, ViewProps};
use feature_customization::{AccountOf, ItemRef};

use super::*;
use crate::application::frame::WindowTitle;
use crate::bindings::conversation::ModelListFacts;
use crate::bindings::sidebar::package_key;
use crate::shell::SystemAsk;

impl ConversationScope {
    /// The session of the chat `key`: a new one is a chat as soon as its first message is on its way.
    fn chat_of(&self, key: DraftKey) -> Option<SessionId> {
        let is_on_its_way = |sent: &&SubmissionRecord| sent.state == codepuppy_session::SubmissionState::Sending;
        let sent = self.snapshot().latest_submission(&key).filter(is_on_its_way);
        key.session.or_else(|| sent?.submission.session_id.clone())
    }

    /// Whether the chat `key` plans before it works, and why that cannot be changed now.
    fn plan(&self, key: &DraftKey, catalog: &I18nCatalog) -> PlanView {
        let tier = self.snapshot().tier(key).unwrap_or_default();
        // A tier with an agent of its own goes before what was picked, which holds again behind it.
        let picked = self.snapshot().drafts.get(key).and_then(|draft| draft.agent.as_deref());
        PlanView {
            is_on: picked == Some(PLAN_AGENT) || self.session.works_as(key) == PLAN_AGENT,
            locked: tier.agent_name().map(|_| catalog.tier_has_its_agent(tier)),
        }
    }

    /// The folder `current` is in with its name, and those a new chat can begin in. `default` is the one of
    /// whoever is in no project; the folders of `archived` projects are left out.
    fn folders(
        &self,
        current: Option<&CanonicalDirectory>,
        default: Option<&CanonicalDirectory>,
        archived: &[CanonicalDirectory],
    ) -> (String, Vec<FolderView>) {
        let snapshot = self.snapshot();
        let projects = snapshot.projects(archived, |_| 0);
        let name = |folder: &CanonicalDirectory| {
            let known = projects.iter().find(|project| project.folder == *folder).map(|project| project.name.clone());
            known.or_else(|| snapshot.folder_names(std::slice::from_ref(folder)).pop()).unwrap_or_default()
        };
        let current = current.map(name).unwrap_or_default();
        // Whoever has no chat in it yet can still begin one there.
        let unused = default.filter(|default| projects.iter().all(|project| project.folder != **default));
        let unused = unused.map(|folder| FolderView { folder: folder.clone(), name: name(folder), is_default: true });
        let named = projects.iter().map(|project| FolderView {
            is_default: Some(&project.folder) == default,
            folder: project.folder.clone(),
            name: project.name.clone(),
        });
        (current, unused.into_iter().chain(named).collect())
    }
}

impl Own<'_, ConversationScope> {
    /// The form `window` shows says from now on what it lacks.
    fn name_missing(&mut self, window: WindowId) {
        let asked = self.elicitation_of(self.chat(window)).map(|asked| asked.prompt.id.clone());
        if let Some(part) = self.window(window) {
            part.unfilled = asked;
        }
    }
}

impl HostCore {
    /// What the page of the chat in `state` shows: the chat with the models, the folders and the account around it.
    pub(in crate::application) fn chat_page(
        &self,
        window: WindowId,
        state: &WindowState,
        models: &ModelsSnapshot,
    ) -> ViewProps {
        let (snapshot, catalog) = (self.conversation.snapshot(), I18nCatalog::new(state.summary.locale));
        let mut props = self.conversation_props_with(window, state, models);
        props.locale = state.summary.locale;
        props.unconfigured = self.settings.configuration_fault(&catalog);
        props.late = self.server.late().map(conversation_binding::late_engine);
        props.has_recording = self.workspace.has_recording(window);
        let chat = self.draft_key(window).and_then(|key| self.conversation.chat_of(key));
        props.waits_for = chat.and_then(|chat| self.approvals.view().waits_for(&chat, snapshot));
        if let Some(timeline) = props.session.as_ref().and_then(|session| snapshot.timeline(session)) {
            let hour = |at| conversation_binding::hour(at, self.shell.offset_at(at), &catalog);
            let folder = state.chat.as_ref().map(|chat| &chat.directory);
            let files =
                |opened: &_, made: &[_]| self.workspace.files_of_turn(timeline.session_id(), opened, (folder, made));
            props.turns = conversation_binding::turns(&props, snapshot, timeline, models, hour, files);
            conversation_binding::say_when_plans_return(&mut props, |at| self.shell.offset_at(at), &catalog);
        }
        if let Some(session) = &props.session {
            conversation_binding::show_tasks(&mut props.timeline, &self.workspace.connector_tasks(session));
            let icon_of = |connector: &str, tool: &str| self.workspace.connector_icon(state, connector, tool);
            conversation_binding::show_icons(&mut props.timeline, icon_of);
        }
        let asked = self.conversation.elicitation_of(state.chat.as_ref());
        if let (Some(shown), Some(asked)) = (props.elicitation.as_mut(), asked) {
            shown.is_unfilled = state.parts.conversation().unfilled.as_ref() == Some(&asked.prompt.id);
        }
        let list = state.summary.composer_picker_open.then(|| {
            let (is_known, now) = (self.start.account_known(), self.kernel.clock.now_utc());
            let access = self.models.platform_access().filter(|_| is_known);
            let purse = conversation_binding::purse_view(access, self.account.overview(catalog.locale()), &catalog);
            let facts = ModelListFacts {
                models,
                lists: self.models.catalog_facts(),
                providers: &self.models.byok_rows(is_known),
                purse,
                unlisted: self.models.unlisted(),
                outdated: self.models.outdated_platform(now),
                now,
                offset: self.shell.offset_at(now),
            };
            conversation_binding::models_list(facts, state.parts.models().picker_query(), &catalog)
        });
        props.models = conversation_binding::models_view(models, self.models.without_catalog(), list);
        if let Some(key) = self.draft_key(window) {
            props.plan = self.conversation.plan(&key, &catalog);
        }
        props.folder = state.chat.as_ref().map(|chat| chat.directory.clone());
        let default = self.workspace.default_folder().or(snapshot.projects.default_folder());
        let archived = &self.shell.layout().archived_projects;
        (props.folder_name, props.folders) = self.conversation.folders(props.folder.as_ref(), default, archived);
        if let Some(session) = props.session.as_ref().filter(|session| self.server.is_awaited(session)) {
            let is_due = self.server.is_history_due(session);
            props.history = if is_due { HistoryView::Reading } else { HistoryView::Unread };
        }
        if let Some(folder) = props.folder.clone().filter(|_| props.has_files_of_tasks()) {
            let path_of = |run: &str, id: Option<&str>, name: &str| self.workspace.saved_file(&folder, run, id, name);
            conversation_binding::find_task_files(&mut props, &folder, path_of);
        }
        self.show_files(&mut props, state, models);
        props
    }

    /// What the title bar says of the chat `window` is in: the folder it is in, its name and what it is at. `None`
    /// for a new one.
    pub(in crate::application) fn chat_title(&self, window: WindowId, state: &WindowState) -> Option<WindowTitle> {
        let (snapshot, catalog) = (self.conversation.snapshot(), I18nCatalog::new(state.summary.locale));
        let chat = state.chat.as_ref()?;
        let session = &self.conversation.chat_of(self.draft_key(window)?)?;
        let waits_for = self.approvals.view().waits_for(session, snapshot);
        let is_called = snapshot.call_in(session).is_some();
        let status = conversation_binding::chat_status(snapshot.timeline(session), is_called, waits_for);
        Some(WindowTitle {
            within: snapshot.folder_names(std::slice::from_ref(&chat.directory)).pop(),
            name: snapshot.chat_name(session).unwrap_or_else(|| catalog.text(Message::NavConversation).to_owned()),
            status: status.map(Node::from),
        })
    }
}

impl DesktopHost {
    /// Does what the page of the chat in `window` asks for beside the chat itself.
    pub(in crate::application) fn chat_page_action(
        &self,
        window: WindowId,
        action: PageAction,
    ) -> Result<(), HostError> {
        match action {
            PageAction::NameMissing => {
                let mut core = self.core.borrow_mut();
                core.own::<ConversationScope>().name_missing(window);
                core.windows.redraw(window);
                Ok(())
            }
            PageAction::OpenConfiguration => self.core.borrow_mut().open_configuration(window),
            PageAction::RestartEngine => self.core.borrow_mut().restart_engine(window),
            PageAction::ToggleModels => {
                // The list opens with all of them, and with what there is now to pay them from.
                self.picker_action(window, PickerAction::SetSearchQuery(String::new()))?;
                self.core.borrow_mut().account_seen_again();
                self.models_action(window, ModelsAction::TogglePicker)
            }
            PageAction::SelectModel(model) => self.picker_action(window, PickerAction::Select(model)),
            PageAction::SelectEffort(level) => self.picker_action(window, PickerAction::SelectVariant(level)),
            PageAction::AddProvider => self.picker_action(window, PickerAction::AddCustomProvider),
            PageAction::EnterKey(provider) => {
                self.set_surface(window, Surface::Models);
                self.core.borrow_mut().windows.show_picker(window, true);
                self.picker_action(window, PickerAction::EditByokKey(provider))
            }
            PageAction::SignIn => self.run_command(window, Command::AccountSignIn),
            PageAction::TopUp => self.core.borrow_mut().open_web(window, WebPage::TopUp),
            PageAction::PayOver => self.core.borrow_mut().open_web(window, WebPage::Account),
            PageAction::OpenSettings => self.run_command(window, Command::SurfaceSettings),
            PageAction::ReadAccount => {
                self.core.borrow_mut().look_at_account();
                Ok(())
            }
            PageAction::ReadLists => {
                self.core.borrow_mut().ask_for_lists();
                Ok(())
            }
            PageAction::TogglePlan => self.core.borrow_mut().own::<ConversationScope>().turn_plan(window),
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
            PageAction::Write => {
                let ask = SystemAsk::Focus(feature_conversation::COMPOSER);
                self.core.borrow_mut().windows.ask_system(window, ask);
                Ok(())
            }
            PageAction::OpenPlugins => {
                self.set_surface(window, Surface::Customization);
                Ok(())
            }
            PageAction::ShowPackage { package: id, scope } => {
                self.show_package(window, ItemRef { id, scope });
                Ok(())
            }
            PageAction::SolvePackage { package: id, scope } => {
                self.solve_problem(window, &package_key(&ItemRef { id, scope }), true)
            }
            PageAction::SignInConnector(connector) => {
                let of = match connector {
                    StepSignIn::Package { package: id, scope, part } => {
                        AccountOf::Package { item: ItemRef { id, scope }, part: Some(part) }
                    }
                    StepSignIn::Written(name) => AccountOf::Written(name),
                };
                self.customization_action(window, CustomizationAction::AuthorizeConnector(of))
            }
            PageAction::ClearQueue => {
                let key = self.draft_key(window).ok_or(HostError::NoChatSession)?;
                let queue = self.core.borrow().conversation.snapshot().waiting_in(&key);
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
