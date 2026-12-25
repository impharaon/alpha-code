//! Recording a shortcut (`ShortcutRecorder` of `kbd.tsx`): the field that was pressed hears every key before
//! anything else does, until one becomes the shortcut, Escape leaves it, or the keyboard goes elsewhere.

use codepuppy_ui::host::Mods;
use codepuppy_ui::{held_modifiers, recorded_chord};
use feature_settings::{ShortcutProblem, ShortcutRecording, shortcut_field_key, shortcut_taken_by};

use super::*;

/// The shortcut a window records, or recorded last.
#[derive(Clone, Debug)]
pub(super) struct Recorder {
    pub(super) shown: ShortcutRecording,
    /// Whether its field had the keyboard yet: only then can it go elsewhere.
    had_focus: bool,
}

impl Recorder {
    fn new(command: Command) -> Self {
        let shown = ShortcutRecording { command, is_listening: true, held: None, problem: None };
        Self { shown, had_focus: false }
    }

    /// It hears nothing more. What the keys are taken by stays to be read.
    fn stop(&mut self) {
        self.shown.is_listening = false;
        self.shown.held = None;
        self.shown.problem = self.shown.problem.filter(|problem| matches!(problem, ShortcutProblem::Taken(_)));
    }
}

/// What a key does to a shortcut that is recorded.
enum Heard {
    Left,
    Problem(ShortcutProblem),
    Recorded(String),
}

impl Own<'_, SettingsScope> {
    /// `window` records the shortcut of `command` from now on, unless it does already.
    pub(super) fn record_shortcut(&mut self, window: WindowId, command: Command) {
        if let Some(part) = self.window(window) {
            let is_recorded =
                part.recorder.as_ref().is_some_and(|now| now.shown.is_listening && now.shown.command == command);
            if !is_recorded {
                part.recorder = Some(Recorder::new(command));
            }
        }
        self.redraw(window);
    }

    /// What `act` does to the shortcut that is recorded in `window` now; `None` when none is.
    fn with_recorder<R>(&mut self, window: WindowId, act: impl FnOnce(&mut Recorder) -> R) -> Option<R> {
        let recorder = self.window(window)?.recorder.as_mut().filter(|recorder| recorder.shown.is_listening)?;
        let done = act(recorder);
        self.redraw(window);
        Some(done)
    }
}

impl DesktopHost {
    /// Takes a key for the shortcut that is recorded in `window`, if one is and its field has the keyboard.
    /// `base` and `place` are what the key types without modifiers and where it sits ([`recorded_chord`]).
    pub(crate) fn record_key(
        &self,
        window: WindowId,
        event: &KeyEvent,
        focused: Option<&str>,
        (base, place): (Option<char>, Option<char>),
    ) -> bool {
        let mut core = self.core.borrow_mut();
        let settings = core.settings.shared_snapshot();
        let Some(state) = core.windows.get(&window) else { return false };
        let recorder = state.parts.settings().recorder.as_ref();
        let Some(command) = recorder.filter(|now| now.shown.is_listening).map(|now| now.shown.command) else {
            return false;
        };
        if focused != shortcut_field_key(command) {
            return false;
        }
        let heard = match recorded_chord(event, base, place) {
            _ if event.key == Key::Escape => Heard::Left,
            None => Heard::Problem(ShortcutProblem::Unusable),
            Some(combo) => {
                let shortcuts = core.settings_props(window, state, &settings).shortcuts;
                match shortcut_taken_by(&shortcuts, command, &combo) {
                    Some(other) => Heard::Problem(ShortcutProblem::Taken(other)),
                    None => Heard::Recorded(combo),
                }
            }
        };
        let recorded = core.own::<SettingsScope>().with_recorder(window, |recorder| {
            recorder.shown.held = None;
            recorder.shown.problem = None;
            match heard {
                Heard::Problem(problem) => {
                    recorder.shown.problem = Some(problem);
                    None
                }
                Heard::Left => {
                    recorder.stop();
                    None
                }
                Heard::Recorded(combo) => {
                    recorder.stop();
                    Some(combo)
                }
            }
        });
        drop(core);
        if let Some(combo) = recorded.flatten() {
            let taken = self.settings_action(window, SettingsAction::SetShortcut(command, Some(combo)));
            self.record_intent_result(window, taken);
        }
        true
    }

    /// The modifiers `mods` are held in `window`.
    pub(crate) fn hold_modifiers(&self, window: WindowId, mods: Mods) {
        let mut core = self.core.borrow_mut();
        core.own::<SettingsScope>().with_recorder(window, |recorder| recorder.shown.held = held_modifiers(mods));
    }

    /// What has the keyboard in `window` is `focused`; nothing has it while the window itself has not. A field
    /// that records and lost it hears no more.
    pub(crate) fn follow_recording(&self, window: WindowId, focused: Option<&str>) {
        let mut core = self.core.borrow_mut();
        let Some(recorder) = core.windows.get(&window).and_then(|state| state.parts.settings().recorder.as_ref())
        else {
            return;
        };
        let is_focused = focused.is_some() && focused == shortcut_field_key(recorder.shown.command);
        if !recorder.shown.is_listening || is_focused == recorder.had_focus {
            return;
        }
        core.own::<SettingsScope>().with_recorder(window, |recorder| {
            recorder.had_focus = is_focused;
            if !is_focused {
                recorder.stop();
            }
        });
    }
}
