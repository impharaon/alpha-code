//! Integration (G4, AC-04): the same journey through the same host, first over a replay
//! registration source and an in-memory settings store, then with the composition root swapping
//! in the engine models file and the settings file of a real data root. Snapshots, rendered page
//! trees and drawn elements are identical, and the committed document bytes are the same: no
//! domain, feature or binding knows which port it was given.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../support/desktop.rs"]
mod support;

use std::fs;
use std::sync::Arc;

use codepuppy_contracts::layout::{BuildChannel, LayoutKey};
use codepuppy_contracts::session::{PromptAdmission, PromptDelivery};
use codepuppy_desktop::{Composition, HostEnvironment, Presented, Surface};
use codepuppy_engine::ReplayRegistrationSource;
use codepuppy_ui::Locale;
use feature_models::DRAFT_KEY;
use support::*;

const REGISTERED: [(&str, &str); 2] = [(PLATFORM, "fable"), (BYOK, "deepseek-chat")];

/// Everything one run produced that another run with other ports must reproduce.
#[derive(Debug, PartialEq)]
struct Observed {
    settings: codepuppy_settings::Snapshot,
    models: codepuppy_models::Snapshot,
    session: codepuppy_session::Snapshot,
    presented: Vec<Presented>,
    drawn: Vec<Vec<Drawn>>,
    delivered: Vec<(PromptDelivery, String)>,
}

/// The journey over `composition`'s host, with the environment `environment` builds around the
/// engine transport.
fn journey(
    composition: &Composition,
    environment: impl FnOnce(Arc<dyn codepuppy_session::Ports>) -> HostEnvironment,
) -> Observed {
    let transport = ScriptedTransport::new(vec![PromptAdmission::Admitted], Vec::new());
    let host = composition.desktop_host(config(Locale::ZhCn), environment(transport.clone()));
    let models_window = host.open_window(Surface::Models);
    let settings_window = host.open_window(Surface::Settings);
    let (models_id, settings_id) = (models_window.window(), settings_window.window());
    let mut models_rt = runtime(models_window, false);
    let mut settings_rt = runtime(settings_window, true);

    press(&mut settings_rt, "settings/followup-steer");
    press(&mut settings_rt, "settings/tab-appearance");
    press(&mut settings_rt, "settings/font-size-option#8");
    press(&mut settings_rt, "settings/tab-models");
    press(&mut settings_rt, "settings/new-chat-option#2");
    refresh(&mut models_rt);
    press(&mut models_rt, "models/picker");
    press(&mut models_rt, "models/picker-option-byok");
    press(&mut models_rt, DRAFT_KEY);
    type_text(&mut models_rt, "端口替换前后行为一致");
    press(&mut models_rt, "models/send");
    refresh(&mut settings_rt);

    Observed {
        settings: host.settings_snapshot(),
        models: host.models_snapshot(),
        session: host.session_snapshot(),
        presented: vec![host.presented(models_id).unwrap(), host.presented(settings_id).unwrap()],
        drawn: vec![rendered(&models_rt), rendered(&settings_rt)],
        delivered: transport.submitted().into_iter().map(|sent| (sent.delivery, sent.text)).collect(),
    }
}

#[test]
fn swapping_replay_and_memory_ports_for_file_ports_changes_nothing_observable() {
    let memory = MemorySettings::default();
    let scratch = TempRoot::new("ports-memory", BuildChannel::Prod);
    let in_memory = journey(&scratch.compose(), |prompts| {
        let replay = ReplayRegistrationSource::new(Ok(ready(&REGISTERED)));
        memory_environment(memory.clone(), Box::new(replay), Some(prompts))
    });

    let root = TempRoot::new("ports", BuildChannel::Prod);
    let composition = root.compose();
    write_engine_models(&composition, &REGISTERED);
    let on_disk = journey(&composition, |prompts| environment(Some(prompts)));

    assert_eq!(in_memory.delivered, vec![(PromptDelivery::Steer, String::from("端口替换前后行为一致"))]);
    let ui = &in_memory.settings.ui.as_ref().unwrap().value;
    assert_eq!((ui.general.followup, ui.appearance.font_size), (PromptDelivery::Steer, 16));
    assert_eq!(ui.models.new_chat, format!("{BYOK}/deepseek-chat"));
    assert_eq!(in_memory.models.preflight, None);
    assert_eq!(in_memory, on_disk);
    let committed = fs::read(composition.layout.path(LayoutKey::Settings)).unwrap();
    assert_eq!(memory.bytes().unwrap(), committed, "both stores hold the same document bytes");
}

#[test]
fn a_missing_engine_models_file_is_loading_not_an_empty_registration() {
    let root = TempRoot::new("ports-missing", BuildChannel::Dev);
    let composition = root.compose();
    let host = file_host(&composition, None, config(Locale::ZhCn));
    let models = host.models_snapshot();
    assert_eq!(models.engine.facts, codepuppy_contracts::models::EngineModelFacts::NotReady);
    assert_eq!(models.preflight, Some(codepuppy_contracts::models::PreflightBlockReason::NotReady));
    assert!(!root.path.exists(), "building the host reads; it writes nothing");

    // The registration source is swapped at the composition root; the host keeps working.
    write_engine_models(&composition, &REGISTERED);
    host.replace_registration(Box::new(codepuppy_engine::FileRegistrationSource::new(&composition.layout, GENERATION)))
        .unwrap();
    assert_eq!(host.models_snapshot().preflight, None);
}
