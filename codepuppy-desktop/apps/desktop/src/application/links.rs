//! Deep links: a `codepuppy://` link from the operating system lands in the newest ready window. The
//! way from a page to the account page is a link inside the desktop.

use super::*;

impl HostCore {
    /// Shows the Code Puppy account page in `window`: where a membership or a wallet balance is topped
    /// up, whichever page said that one is missing. Nothing outside the desktop is opened.
    pub(super) fn open_account(&mut self, window: WindowId) {
        self.switch_surface(window, Surface::Account);
    }

    /// Opens the page a delivered link asks for in `window`. The folder of a chat link is looked up
    /// on this thread; one that is not a canonical absolute path changes nothing.
    pub(super) fn land(&mut self, window: WindowId, route: &DeepLinkRoute) -> LinkOutcome {
        let folder = match route {
            DeepLinkRoute::OpenChat { directory: Some(raw), .. } if self.windows.contains_key(&window) => {
                CanonicalDirectory::new(raw.as_str()).ok().and_then(|directory| self.attach(&directory, window).ok())
            }
            _ => None,
        };
        self.arrive(window, route, folder)
    }

    /// Opens the page a delivered link asks for in `window`, with what it names selected: the chat's
    /// directory, session and prompt, the Customization Center's channel and package, the automation
    /// or the settings section. `folder` is what the lookup of the link's directory attached the
    /// window to; a chat link without a directory opens in the window's own folder.
    pub(super) fn arrive(
        &mut self,
        window: WindowId,
        route: &DeepLinkRoute,
        folder: Option<(WorkspaceId, CanonicalDirectory)>,
    ) -> LinkOutcome {
        let Some((surface, section)) = navigation::landing(route) else {
            return LinkOutcome::NotConnected(window);
        };
        match route {
            DeepLinkRoute::OpenChat { directory, session_id, prompt } => {
                let own = || {
                    let chat = self.windows.get(&window)?.chat.as_ref().filter(|_| directory.is_none())?;
                    Some((chat.workspace.clone(), chat.directory.clone()))
                };
                let Some((workspace, directory)) = folder.or_else(own) else { return LinkOutcome::Refused(window) };
                if session_id.is_none() {
                    self.leave_started_chat(window, workspace.clone());
                }
                self.enter_chat(window, workspace, directory, session_id.clone());
                // A chat of an earlier start is still with the engine only.
                let read = session_id.as_ref().map_or(Ok(()), |session| self.open_history(window, session));
                if let Err(error) = read {
                    self.windows.tell(window, error);
                }
                if let (Some(prompt), Some(key)) = (prompt, self.draft_key(window)) {
                    // A refused edit leaves the draft as it was; the page still opens.
                    self.append_draft(&key, prompt).ok();
                }
            }
            DeepLinkRoute::OpenExtensions { tab, package_id } => {
                let project = self.chat_project(window).map(|(project, ..)| project);
                // A package the ledger does not hold opens the channel with nothing selected.
                let selected = package_id.as_ref().and_then(|id| {
                    let installed = self.extensions.view().packages.iter().map(|row| &row.package);
                    let matching: Vec<_> = installed.filter(|package| &package.key.id == id).collect();
                    let preferred = matching.iter().find(|package| match &package.key.scope {
                        codepuppy_contracts::entities::InstallScope::Project { project_id } => {
                            project.as_ref() == Some(project_id)
                        }
                        codepuppy_contracts::entities::InstallScope::Global => true,
                    });
                    preferred.or(matching.first()).map(|package| feature_customization::ItemRef {
                        id: package.key.id.clone(),
                        scope: package.key.scope.clone(),
                    })
                });
                self.show_package(window, tab.map(navigation::extension_channel), selected);
            }
            DeepLinkRoute::OpenAutomations { automation_id } => self.select_automation(window, automation_id.clone()),
            DeepLinkRoute::OpenSettings { .. } | DeepLinkRoute::AuthCallback { .. } => {}
        }
        self.switch_surface(window, surface);
        if let Some(section) = section {
            self.go_to_section(window, section);
        }
        // A link to the memory section shows the memory as it is now, like a press on its tab.
        if section == Some(SettingsSectionTab::Memory) {
            self.observe_memory(Some(window));
        }
        self.kernel.redraw();
        LinkOutcome::Delivered(window)
    }

    /// Lands a link in a ready window, after whatever the window is still opening.
    pub(super) fn deliver(&mut self, window: WindowId, route: DeepLinkRoute) -> LinkOutcome {
        let link = Opening::Link(route);
        match self.windows.get_mut(&window) {
            Some(state) if self.start.is_staged() && (!state.opening.is_empty() || link.folder().is_some()) => {
                state.opening.push_back(link);
                self.open_waiting(window);
                LinkOutcome::Opening(window)
            }
            _ => match link {
                Opening::Link(route) => self.land(window, &route),
                Opening::Folder(_) => LinkOutcome::Refused(window),
            },
        }
    }
}

impl DesktopHost {
    /// Hands a `codepuppy://` link from the operating system (a cold-start argument, a second
    /// instance or open-url) to the host. The sign-in callback goes straight to the account flow
    /// (in the background of a staged start);
    /// every other link goes to the newest ready window, or waits for the first one.
    pub fn ingest_deep_link(&self, link: &str) -> Result<LinkOutcome, HostError> {
        self.ingest_link(link, false)
    }

    /// The link a notice stands for, which was clicked. The notice of a chat leads to the window that has it.
    pub(crate) fn follow_notice(&self, link: &str) -> Result<LinkOutcome, HostError> {
        self.ingest_link(link, true)
    }

    fn ingest_link(&self, link: &str, is_clicked: bool) -> Result<LinkOutcome, HostError> {
        let ingested = self.core.borrow_mut().links.ingest(link)?;
        match ingested {
            Ingested::Queued => Ok(LinkOutcome::Queued),
            Ingested::Deliver { window, route } => {
                let mut core = self.core.borrow_mut();
                let has_it = match &route {
                    DeepLinkRoute::OpenChat { session_id: Some(session), .. } if is_clicked => {
                        core.windows_with(session).pop()
                    }
                    _ => None,
                };
                Ok(core.deliver(has_it.unwrap_or(window), route))
            }
            Ingested::Auth(route) => self.complete_sign_in(route),
        }
    }

    /// Links waiting for a ready window.
    pub fn pending_deep_links(&self) -> usize {
        self.core.borrow().links.pending()
    }
}
