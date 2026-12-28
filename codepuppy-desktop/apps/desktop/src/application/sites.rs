//! The sites the assistant may connect to, as the settings list them and take them back (EP-05, EP-09).
//!
//! The [`EgressDesk`] keeps them and closes what is taken back at once. They are the same for every project and
//! every window, so what was read of them is kept once, and read again as soon as the desk says something else.

use feature_settings::allowed::SitesView;

use super::approval_desk::EgressDesk;
use super::approval_desk::sites::{EgressListing, ListingMark};
use super::tool_rules::shows_tools;
use super::*;
use crate::bindings::allowed::{self as binding, SiteId};

#[derive(Default)]
pub(super) struct SitesScope {
    /// `None` where no connection is held for the user.
    desk: Option<Arc<EgressDesk>>,
    read: Option<(ListingMark, EgressListing)>,
    /// What is being read.
    reading: Option<ListingMark>,
}

/// What one window takes back.
#[derive(Default)]
pub(crate) struct SitesWindow {
    going: BTreeSet<String>,
    /// It counts no more, but would again at the next start: that could not be written.
    unwritten: Option<String>,
}

impl WindowPart for SitesWindow {
    fn take_back(&mut self, left: Self, _: bool) {
        self.unwritten = self.unwritten.take().or(left.unwritten);
    }
}

impl DesktopHost {
    /// Asks about the connections `egress` holds in the chats on screen, and lists what it lets through.
    pub fn serve_egress(&self, egress: Arc<EgressDesk>) {
        let mut core = self.core.borrow_mut();
        core.approvals.lock().serve_egress(Arc::clone(&egress));
        core.sites.desk = Some(egress);
    }
}

impl HostCore {
    /// Reads the sites again while a window lists them and the desk says something else than was read.
    pub(super) fn follow_sites(&mut self) {
        let Some(desk) = self.sites.desk.clone() else { return };
        if !self.windows.values().any(shows_tools) {
            return;
        }
        let mark = desk.listing_mark();
        let read = self.sites.read.as_ref().map(|(mark, _)| mark);
        if read == Some(&mark) || self.sites.reading.as_ref() == Some(&mark) {
            return;
        }
        let of = mark.clone();
        let work = move || -> Settle<SitesScope> {
            let listing = desk.listing();
            Box::new(move |own, _, _| {
                own.reading.take_if(|reading| *reading == of);
                own.read = Some((of, listing));
                None
            })
        };
        // Another poll reads them.
        let work = Job::on(LaneName::Files, work).within(&[]).the_latest("sites").lost_untold();
        if self.submit(work.if_lost(|own, _, _| own.reading = None)).is_ok() {
            self.sites.reading = Some(mark);
        }
    }

    /// The sites as the page of `state` lists them; `None` where the assistant connects as the user set up.
    pub(super) fn sites_view(&self, state: &WindowState) -> Option<SitesView> {
        self.sites
            .desk
            .as_ref()
            .filter(|_| codepuppy_platform::host_target() == codepuppy_platform::HostTarget::MacOs)?;
        let part = state.parts.sites();
        let listing = self.sites.read.as_ref().map(|(_, listing)| listing);
        let listing = listing.cloned().unwrap_or_default();
        Some(SitesView {
            failed: part.unwritten.clone(),
            ..binding::sites(&listing, &part.going, |at| self.shell.offset_at(at))
        })
    }

    /// Takes the site `id` of the page of `window` back: its connections end, and the next one is asked about.
    pub(super) fn revoke_site(&mut self, window: WindowId, id: String) -> Result<(), HostError> {
        let Some((desk, site)) = self.sites.desk.clone().zip(SiteId::parse(&id)) else { return Ok(()) };
        let (going, lost) = (id.clone(), id.clone());
        let work = move || -> Settle<SitesScope> {
            let is_done = match &site {
                SiteId::Site(site) => desk.forget_site(site).is_ok(),
                SiteId::ThisRun(lease) => {
                    desk.withdraw(*lease);
                    true
                }
            };
            Box::new(move |own, _, effects| {
                own.site_ended(window, id, is_done);
                effects.look_again(SitesEffect::Changed);
                None
            })
        };
        let work = Job::on(LaneName::Decision, work).asked_in(window).within(&[]).lost_untold();
        self.submit(work.if_lost(move |own, _, effects| {
            own.site_ended(window, lost, false);
            effects.look_again(SitesEffect::Changed);
        }))?;
        if let Some(part) = self.own::<SitesScope>().window(window) {
            part.unwritten.take_if(|unwritten| *unwritten == going);
            part.going.insert(going);
        }
        self.windows.redraw(window);
        Ok(())
    }

    pub(super) fn sites_effect(&mut self, effect: SitesEffect) -> Result<(), HostError> {
        match effect {
            SitesEffect::Changed => self.follow_sites(),
        }
        Ok(())
    }
}

/// What the sites do for their own receipts.
pub(super) enum SitesEffect {
    /// One was taken back.
    Changed,
}

impl Own<'_, SitesScope> {
    fn site_ended(&mut self, window: WindowId, id: String, is_done: bool) {
        if let Some(part) = self.window(window) {
            part.going.remove(&id);
            if !is_done {
                part.unwritten = Some(id);
            }
        }
    }
}
