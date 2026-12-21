//! Models binding: projects the models snapshot into picker props and forwards picker
//! actions unchanged to the models domain. It recomputes nothing.

use codepuppy_contracts::models::EngineModelFacts;
use feature_models::{FeatureAction, ModelRow, Readiness, ViewProps};

/// Read-only page data for the current snapshot.
pub fn project(snapshot: &codepuppy_models::Snapshot, picker_open: bool) -> ViewProps {
    ViewProps {
        readiness: match snapshot.engine.facts {
            EngineModelFacts::NotReady => Readiness::Loading,
            EngineModelFacts::Ready(_) => Readiness::Ready,
        },
        rows: snapshot
            .choices
            .iter()
            .map(|choice| ModelRow {
                key: choice.key.clone(),
                name: choice.name.clone(),
                selectable: choice.selectable,
            })
            .collect(),
        selected: snapshot.selected.clone(),
        selected_invalid: snapshot.selected_invalid,
        preflight: snapshot.preflight,
        picker_open,
    }
}

/// Domain command for a page action; `None` for page-private state (picker open/closed).
pub fn dispatch(action: FeatureAction) -> Option<codepuppy_models::Command> {
    match action {
        FeatureAction::Select(key) => Some(codepuppy_models::Command::Select(key)),
        FeatureAction::OpenPicker | FeatureAction::ClosePicker => None,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use codepuppy_contracts::entities::AccountEpoch;
    use codepuppy_contracts::models::{ModelId, ModelKey, ModelSource, ProviderId};

    use super::*;

    #[test]
    fn not_ready_facts_project_to_loading_and_selection_is_forwarded() {
        let snapshot = codepuppy_models::Snapshot::initial(AccountEpoch::new(1));
        let props = project(&snapshot, false);
        assert_eq!(props.readiness, Readiness::Loading);
        assert_eq!(feature_models::view(&props).validate(), Ok(()));
        let key = ModelKey {
            source: ModelSource::Custom,
            provider_id: ProviderId::new("local").unwrap(),
            model_id: ModelId::new("m").unwrap(),
        };
        assert_eq!(dispatch(FeatureAction::Select(key.clone())), Some(codepuppy_models::Command::Select(key)));
        assert_eq!(dispatch(FeatureAction::OpenPicker), None);
    }
}
