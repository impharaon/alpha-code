//! The credentials are renewed before they end, whether or not anybody calls something with them: an engine that
//! runs, and an automation at night, find ones that are good. When that is due is in
//! [`AccountService::renewal_due`].

use super::*;

impl HostCore {
    /// Renews the credentials if that is due, one renewal per account epoch at a time.
    pub(in crate::application) fn follow_renewal(&mut self) {
        if self.account.renewing_epoch == Some(self.account.published_epoch) || !self.start.account_known() {
            return;
        }
        let Some((service, gateway)) = self.account.connection() else { return };
        let Some((epoch, held)) = service.renewal_due() else { return };
        let renew = move || -> Settle<AccountScope> {
            // What came of it is in the account domain, and so is when to try again.
            service.renew_if_due(gateway.as_ref(), epoch, held).ok();
            Box::new(move |own, _, effects| {
                own.renewing_epoch.take_if(|active| *active == epoch);
                effects.look_again(AccountEffect::CredentialsUsed(Some(held)));
                None
            })
        };
        let lost = move |own: &mut Own<'_, AccountScope>, _: Standing, _: &mut Effects| {
            own.renewing_epoch.take_if(|active| *active == epoch);
        };
        let renewal = Job::on(LaneName::Renewal, renew).within(&[]).lost_untold().draws_what_it_says().by_itself();
        if self.submit(renewal.if_lost(lost)).is_ok() {
            self.account.renewing_epoch = Some(epoch);
        }
    }
}
