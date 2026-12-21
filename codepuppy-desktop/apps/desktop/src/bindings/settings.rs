//! Settings binding: projects the committed UI preferences and turns a field action into a
//! revision-guarded submission for the settings domain's serial queue.

use codepuppy_contracts::settings::{SettingsAuthority, SettingsWriteError};
use feature_settings::{FeatureAction, ViewProps};

/// Page data, or `None` until the settings domain has published a UI authority.
pub fn project(snapshot: &codepuppy_settings::Snapshot, last_error: Option<SettingsWriteError>) -> Option<ViewProps> {
    snapshot.ui.as_ref().map(|authority| ViewProps {
        followup: authority.value.general.followup,
        font_size: authority.value.appearance.font_size,
        last_error,
    })
}

/// Submission carrying the revision the page saw; the domain re-reads and merges.
pub fn dispatch(action: FeatureAction, seen: &SettingsAuthority) -> codepuppy_settings::Command {
    let mut value = Box::new(seen.value.clone());
    match action {
        FeatureAction::SetFollowup(delivery) => value.general.followup = delivery,
        FeatureAction::SetFontSize(size) => value.appearance.font_size = size,
    }
    codepuppy_settings::Command::SubmitUi { expected: seen.revision.clone(), value }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use codepuppy_contracts::primitives::{RevisionToken, Sha256Digest};
    use codepuppy_contracts::session::PromptDelivery;
    use codepuppy_contracts::settings::CodePuppySettings;

    use super::*;

    #[test]
    fn field_action_submits_only_that_field_with_the_seen_revision() {
        let seen = SettingsAuthority {
            value: CodePuppySettings::default(),
            revision: RevisionToken::from_digest(Sha256Digest::from_bytes([7; 32])),
        };
        let codepuppy_settings::Command::SubmitUi { expected, value } =
            dispatch(FeatureAction::SetFollowup(PromptDelivery::Steer), &seen)
        else {
            panic!("expected a UI submission")
        };
        assert_eq!(expected, seen.revision);
        assert_eq!(value.general.followup, PromptDelivery::Steer);
        assert_eq!(value.appearance, seen.value.appearance);
    }

    #[test]
    fn unread_settings_project_to_nothing() {
        assert_eq!(project(&codepuppy_settings::Snapshot::unread(), None), None);
    }
}
