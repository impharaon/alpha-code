//! The command `codepuppy` in a terminal, as the page 运行环境 shows and installs it.

use codepuppy_platform::system::command_line::CommandLineState;

use super::*;

/// What the page has to say of it. A system without such a command has none.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum CommandLineEntry {
    /// Nobody has looked yet.
    #[default]
    Unread,
    /// `Unsupported`: this copy of the application was not installed and cannot be opened by a command.
    Found(Result<CommandLineState, SystemFailure>),
    /// It is being put in its place, new or again.
    Installing,
    /// That failed; it can be tried again.
    NotInstalled(SystemFailure),
}

/// What the host keeps of it.
pub(super) struct CommandLine {
    port: Option<Arc<dyn CommandLinePort>>,
    entry: CommandLineEntry,
}

impl CommandLine {
    pub(super) const fn new(port: Option<Arc<dyn CommandLinePort>>) -> Self {
        Self { port, entry: CommandLineEntry::Unread }
    }
}

impl SystemScope {
    /// How the command in a terminal stands; `None` on a system that has none.
    pub(in crate::application) fn command_line(&self) -> Option<&CommandLineEntry> {
        self.command_line.port.is_some().then_some(&self.command_line.entry)
    }
}

impl HostCore {
    /// Looks how it stands. What was known is shown until then.
    pub(in crate::application) fn look_at_command_line(&mut self) -> Result<(), HostError> {
        let CommandLine { port: Some(port), entry } = &self.system.command_line else { return Ok(()) };
        if *entry == CommandLineEntry::Installing {
            return Ok(());
        }
        let port = Arc::clone(port);
        let look = move || -> Settle<SystemScope> {
            let found = port.state();
            Box::new(move |own, _, _| {
                // An installation that began since says it better.
                if own.command_line.entry != CommandLineEntry::Installing {
                    own.command_line.entry = CommandLineEntry::Found(found);
                }
                None
            })
        };
        Ok(self.submit(Job::on(LaneName::Folder, look).within(&[]))?)
    }

    /// Puts it in its place. A file of somebody else stays, and is named then.
    pub(in crate::application) fn install_command_line(&mut self, window: WindowId) -> Result<(), HostError> {
        let CommandLine { port: Some(port), entry } = &self.system.command_line else { return Ok(()) };
        if *entry == CommandLineEntry::Installing {
            return Ok(());
        }
        let port = Arc::clone(port);
        let install = move || -> Settle<SystemScope> {
            let (installed, found) = (port.install(), port.state());
            let entry = match (installed, found) {
                (Err(why), Ok(CommandLineState::Missing | CommandLineState::Broken) | Err(_)) => {
                    CommandLineEntry::NotInstalled(why)
                }
                (_, found) => CommandLineEntry::Found(found),
            };
            Box::new(move |own, _, effects| {
                own.command_line.entry = entry;
                effects.look_again(SystemEffect::CommandLineInstalled(window));
                None
            })
        };
        let install = Job::on(LaneName::Folder, install).asked_in(window).within(&[]).lost_untold();
        let lost = CommandLineEntry::NotInstalled(SystemFailure::Unknown);
        self.submit(install.if_lost(|own, _, _| own.command_line.entry = lost))?;
        self.system.command_line.entry = CommandLineEntry::Installing;
        self.kernel.redraw();
        Ok(())
    }
}

impl DesktopHost {
    /// How the command in a terminal stands; `None` on a system that has none.
    pub fn command_line(&self) -> Option<CommandLineEntry> {
        self.core.borrow().system.command_line().cloned()
    }

    /// `window` begins to show it, so it is looked at.
    pub fn look_at_command_line(&self, window: WindowId) {
        let asked = self.core.borrow_mut().look_at_command_line();
        self.record_intent_result(window, asked);
    }

    /// The user wants it installed or repaired, and says so in `window`.
    pub fn install_command_line(&self, window: WindowId) {
        let asked = self.core.borrow_mut().install_command_line(window);
        self.record_intent_result(window, asked);
    }
}
