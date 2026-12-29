//! What does not work where a window is, and what the button beside it does. Nothing is kept of it: it is read
//! off the extensions and the models whenever it is shown, and is gone as soon as they work again.

use codepuppy_extensions::standing::PackageTrouble;
use feature_customization::{AccountOf, CustomizationChannel, ItemRef};

use super::*;
use crate::bindings::problems::{self as problems_binding, Problem};

impl HostCore {
    /// What does not work where `state` is.
    pub(super) fn problems(&self, state: &WindowState) -> Vec<Problem> {
        let open = self.workspace.snapshot().open;
        let here = state.chat.as_ref().and_then(|chat| open.into_iter().find(|open| open.id == chat.workspace));
        let project = here.map(|open| (open.project, open.directory));
        let language = customization::language(state.summary.locale);
        // Whoever is signed in alone has models of the platform.
        let models = self.without_catalog().filter(|_| self.account.signed_in().is_some());
        let view = self.extensions.view();
        problems_binding::problems(&view.packages, &view.written, project.as_ref(), language, models)
    }

    /// The same in the words of the window.
    pub(super) fn problem_views(&self, state: &WindowState) -> Vec<ProblemView> {
        let catalog = codepuppy_ui::I18nCatalog::new(state.summary.locale);
        self.problems(state).iter().map(|problem| problem.view(&catalog)).collect()
    }
}

impl DesktopHost {
    /// Does what the button beside the problem at `index` of those the title bar of `window` listed says.
    pub(super) fn solve_listed(&self, window: WindowId, index: usize) -> Result<(), HostError> {
        let key = {
            let core = self.core.borrow();
            let state = core.windows.get(&window).ok_or(HostError::UnknownWindow)?;
            state.pressed(|drawn| drawn.problems.get(index)).map(|problem| problem.key.clone())
        };
        key.map_or(Ok(()), |key| self.solve_problem(window, &key, false))
    }

    /// Shows the page of the installed extension `item` in `window`.
    pub(super) fn show_package(&self, window: WindowId, item: ItemRef) {
        self.set_surface(window, Surface::Customization);
        self.core.borrow_mut().own::<ExtensionsScope>().open_package(window, item);
    }

    /// Does what the button beside the problem `key` in `window` says. One that is gone by now needs nothing. Where the
    /// window `stays` the user signs in without leaving what they are at.
    pub(super) fn solve_problem(&self, window: WindowId, key: &str, stays: bool) -> Result<(), HostError> {
        let problem = {
            let core = self.core.borrow();
            let state = core.windows.get(&window).ok_or(HostError::UnknownWindow)?;
            core.problems(state).into_iter().find(|problem| problem.key() == key)
        };
        let (item, trouble) = match problem {
            None => return Ok(()),
            Some(Problem::Models(_)) => {
                self.core.borrow_mut().ask_for_lists();
                return Ok(());
            }
            Some(Problem::Start(of, obstacle)) if obstacle.way_on().is_some() => {
                return self.core.borrow_mut().help_start(window, &of);
            }
            Some(problem @ (Problem::Start(..) | Problem::Connector { .. })) => {
                self.set_surface(window, Surface::Customization);
                let channel = Some(CustomizationChannel::Connectors);
                self.core.borrow_mut().own::<ExtensionsScope>().show_package(window, channel, None);
                let Problem::Connector { name, wants_sign_in: true } = problem else { return Ok(()) };
                let of = AccountOf::Written(name);
                return self.customization_action(window, CustomizationAction::AuthorizeConnector(of));
            }
            Some(Problem::Package { item, trouble, .. }) => (item, trouble),
        };
        if trouble == PackageTrouble::Paused {
            return self.customization_action(window, CustomizationAction::ResetQuarantine(item));
        }
        // Its page has the fields of its keys, and says how a connection goes.
        if !(stays && trouble == PackageTrouble::NeedsSignIn) {
            self.show_package(window, item.clone());
        }
        match trouble {
            PackageTrouble::NeedsSignIn => {
                let of = AccountOf::Package { item, part: None };
                self.customization_action(window, CustomizationAction::AuthorizeConnector(of))
            }
            PackageTrouble::Disconnected => {
                self.customization_action(window, CustomizationAction::TestConnection { item, part: None })
            }
            PackageTrouble::NeedsKey | PackageTrouble::Failed | PackageTrouble::Paused => Ok(()),
        }
    }
}
