//! The use cases of the host: the state of each, what each keeps in every window and what each does when
//! a receipt or another use case asks for it. Only this list names them all. What they are made of is in
//! their own files, so changing one of them changes nothing here.

use codepuppy_contracts::settings::SettingsAuthority;

use super::receipts::{Effects, Settle, Standing};
use super::*;
use crate::shell::SystemAsk;

/// What one use case keeps in a window.
pub(super) trait WindowPart: Default + 'static {
    /// The data root is emptied: nothing that was typed, chosen or told stays. Returns what was there.
    #[must_use]
    fn forget(&mut self) -> Self {
        std::mem::take(self)
    }

    /// The data root was not emptied after all: what [`Self::forget`] returned is there again, except where the
    /// window typed or chose something since. `stayed` is whether it is still in the folder it was in then.
    fn take_back(&mut self, left: Self, stayed: bool);
}

impl WindowPart for () {
    fn take_back(&mut self, (): Self, _: bool) {}
}

/// Puts `left` back into a field of a window that has nothing in it now.
pub(super) fn put_back(now: &mut String, left: String) {
    if now.is_empty() {
        *now = left;
    }
}

/// The state of a use case.
pub(super) trait UseCase: Sized + 'static {
    type Window: WindowPart;

    fn own(core: &mut HostCore) -> Own<'_, Self>;

    fn receipt(settle: Settle<Self>) -> HostReceipt;

    /// Only for [`Own`].
    fn part_mut(parts: &mut WindowParts, only: OwnOnly) -> &mut Self::Window;
}

/// Nothing outside this file can make one.
pub(super) struct OwnOnly(());

/// What a use case has of the host: its state and what it keeps in the windows. Of a window it sees
/// besides which page, folder and chat it is in and what it showed last, and says how it looks.
pub(super) struct Own<'a, S: UseCase> {
    state: &'a mut S,
    windows: &'a mut WindowManager,
}

impl<S: UseCase> std::ops::Deref for Own<'_, S> {
    type Target = S;

    fn deref(&self) -> &S {
        self.state
    }
}

impl<S: UseCase> std::ops::DerefMut for Own<'_, S> {
    fn deref_mut(&mut self) -> &mut S {
        self.state
    }
}

impl<S: UseCase> Own<'_, S> {
    /// What it keeps in `window`, if that is open.
    pub(super) fn window(&mut self, window: WindowId) -> Option<&mut S::Window> {
        self.windows.get_mut(&window).map(|state| S::part_mut(&mut state.parts, OwnOnly(())))
    }

    /// The state and what it keeps in `window` at once.
    pub(super) fn both(&mut self, window: WindowId) -> Option<(&mut S, &mut S::Window)> {
        let part = self.windows.get_mut(&window).map(|state| S::part_mut(&mut state.parts, OwnOnly(())))?;
        Some((self.state, part))
    }

    /// Every open window, the oldest first.
    pub(super) fn windows(&self) -> Vec<WindowId> {
        self.windows.ids()
    }

    pub(super) fn is_open(&self, window: WindowId) -> bool {
        self.windows.contains_key(&window)
    }

    /// Whether `window` shows the page `surface` now.
    pub(super) fn shows(&self, window: WindowId, surface: Surface) -> bool {
        self.windows.get(&window).is_some_and(|state| state.shows(surface))
    }

    pub(super) fn chat(&self, window: WindowId) -> Option<&ChatSlot> {
        self.windows.get(&window)?.chat.as_ref()
    }

    /// What `window` showed in its last frame.
    pub(super) fn presented(&self, window: WindowId) -> Option<&Presented> {
        self.windows.get(&window)?.presented.as_deref()
    }

    /// Something changed that `window` alone shows.
    pub(super) fn redraw(&mut self, window: WindowId) {
        self.windows.redraw(window);
    }

    /// `window` has the system do `ask`.
    pub(super) fn ask_system(&mut self, window: WindowId, ask: SystemAsk) {
        self.windows.ask_system(window, ask);
    }

    /// Takes what the input method composes in the field `key` of `window` and has not put there yet.
    pub(super) fn take_composed(&mut self, window: WindowId, key: &str) -> Option<String> {
        let open = self.windows.get_mut(&window)?.page_composing.as_mut().filter(|open| open.field == key)?;
        Some(std::mem::take(&mut open.shown))
    }

    /// `window` shows the settings `shown`: its next edit is based on them.
    pub(super) fn settings_shown(&mut self, window: WindowId, shown: &Option<SettingsAuthority>) {
        self.windows.settings_shown(window, shown);
    }

    /// `window` is in the other of light and dark for now; `saved` is the scheme of the settings.
    pub(super) fn turn_scheme(&mut self, window: WindowId, saved: Option<ThemeChoice>) {
        if let Some(state) = self.windows.get_mut(&window) {
            state.switch_scheme(saved);
        }
    }

    /// `window` is not switched to a scheme of its own any more.
    pub(super) fn follow_scheme(&mut self, window: WindowId) {
        self.windows.follow_scheme(window);
    }

    /// Something of the chat `session` is new: the windows that are in it are drawn again.
    pub(super) fn redraw_chat(&mut self, session: &SessionId) {
        self.windows.redraw_chat(session);
    }
}

macro_rules! use_cases {
    ($($(#[$doc:meta])* $case:ident($scope:ident, $window:ty, $effect:ty): $state:ident, $carry:ident;)+) => {
        /// What a background job came to, for the use case that asked.
        pub(super) enum HostReceipt { $($case(Settle<$scope>),)+ }

        /// Something a use case is asked to do.
        pub(super) enum HostEffect {
            /// `window` says why something failed that it did not ask for itself just now.
            Tell { window: WindowId, error: HostError },
            /// Every window on the page `surface` says it.
            TellPage { surface: Surface, error: HostError },
            /// `window` has the system do `ask`.
            AskSystem { window: WindowId, ask: SystemAsk },
            $($(#[$doc])* $case($effect),)+
        }

        /// What the use cases keep in one window. Everybody can read it; only the use case writes its own
        /// ([`Own::window`]).
        #[derive(Default)]
        pub(crate) struct WindowParts { $($state: $window,)+ }

        impl WindowParts {
            $(
                #[allow(dead_code, reason = "nobody reads the part of a use case that keeps nothing in a window")]
                pub(crate) const fn $state(&self) -> &$window { &self.$state }
            )+

            /// The data root is emptied. Returns what was there.
            #[must_use]
            pub(crate) fn forget(&mut self) -> Self { Self { $($state: self.$state.forget(),)+ } }

            /// It was not emptied after all: `left` is what was there.
            pub(crate) fn take_back(&mut self, left: Self, stayed: bool) {
                $(self.$state.take_back(left.$state, stayed);)+
            }
        }

        $(
            impl UseCase for $scope {
                type Window = $window;

                fn own(core: &mut HostCore) -> Own<'_, Self> {
                    Own { state: &mut core.$state, windows: &mut core.windows }
                }

                fn receipt(settle: Settle<Self>) -> HostReceipt { HostReceipt::$case(settle) }

                fn part_mut(parts: &mut WindowParts, _: OwnOnly) -> &mut $window { &mut parts.$state }
            }

            impl From<$effect> for HostEffect {
                fn from(effect: $effect) -> Self { Self::$case(effect) }
            }
        )+

        impl HostCore {
            /// Has the use case of `receipt` settle it, with nothing but its own state.
            pub(super) fn settle_own(
                &mut self,
                receipt: HostReceipt,
                standing: Standing,
                effects: &mut Effects,
            ) -> Option<HostError> {
                match receipt { $(HostReceipt::$case(settle) => settle(&mut self.own(), standing, effects),)+ }
            }

            /// Has the use case of `effect` do it.
            pub(super) fn carry(&mut self, effect: HostEffect) -> Result<(), HostError> {
                match effect {
                    HostEffect::Tell { window, error } => self.windows.tell(window, error),
                    HostEffect::AskSystem { window, ask } => self.windows.ask_system(window, ask),
                    HostEffect::TellPage { surface, error } => {
                        for window in self.windows.on_page(surface) {
                            self.windows.tell(window, error.clone());
                        }
                    }
                    $(HostEffect::$case(effect) => return self.$carry(effect),)+
                }
                Ok(())
            }
        }
    };
}

use_cases! {
    Settings(SettingsScope, SettingsWindow, SettingsEffect): settings, settings_effect;
    Account(AccountScope, AccountWindow, AccountEffect): account, account_effect;
    Engine(ServerScope, (), EngineEffect): server, engine_effect;
    Models(ModelsScope, ModelsWindow, ModelsEffect): models, models_effect;
    Conversation(ConversationScope, ConversationWindow, ConversationEffect): conversation, conversation_effect;
    Approvals(ApprovalHost, ApprovalsWindow, ApprovalsEffect): approvals, approvals_effect;
    Extensions(ExtensionsScope, CustomizationWindow, ExtensionsEffect): extensions, extensions_effect;
    Automation(AutomationScope, AutomationWindow, AutomationEffect): automation, automation_effect;
    Cloud(CloudScope, CloudWindow, CloudEffect): cloud, cloud_effect;
    Workspace(WorkspaceScope, WorkspacePart, WorkspaceEffect): workspace, workspace_effect;
    /// Changes a chat of the sidebar, or takes in how the windows were arranged.
    Shell(ShellScope, ShellWindow, ShellEffect): shell, shell_effect;
    Palette(PaletteScope, PaletteWindow, PaletteEffect): palette, palette_effect;
    /// A site was taken back.
    Sites(SitesScope, SitesWindow, SitesEffect): sites, sites_effect;
    /// The rules of the tools were changed.
    ToolRules(ToolRulesScope, ToolRulesWindow, ToolRulesEffect): tool_rules, tool_rules_effect;
    DataClear(ClearScope, ClearWindow, ClearDone): data_clear, clear_effect;
    System(SystemScope, SystemWindow, SystemEffect): system, system_effect;
    Runtimes(RuntimesScope, (), RuntimesEffect): runtimes, runtimes_effect;
}
