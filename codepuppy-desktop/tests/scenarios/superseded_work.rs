//! Scenario: what goes on in the background after the thing it was begun for has gone (design §6.10, ruling 1).
//! Someone signs out or another account signs in while a package is downloaded or an endpoint is saved: the
//! step that runs ends what was pressed, and the next one is not begun, for nobody and for no other account.
//! And an answer says nothing about what the window asked for since.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../support/entrypoints.rs"]
mod entrypoints;
#[path = "../support/wave1.rs"]
mod fixtures;
#[path = "../support/packages.rs"]
mod packages;
#[path = "../support/production.rs"]
mod production;
#[path = "../support/desktop.rs"]
mod support;
#[path = "../support/wave2.rs"]
mod wave2;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use codepuppy_contracts::entities::InstallScope;
use codepuppy_desktop::application::extensions_host::CustomizationServices;
use codepuppy_desktop::{DesktopHost, Surface, WindowShell};
use codepuppy_platform::network::http::{HttpExchangePort, HttpRequest, HttpResponse, TransportFailure};
use codepuppy_ui::Message;
use codepuppy_ui::components::{Button, StatusMark};
use codepuppy_ui::host::{Env, Runtime};
use codepuppy_workspace::{ClearLevel, ClearPhase};
use entrypoints::*;
use feature_account::FeatureAction as AccountAction;
use feature_customization::FeatureAction as CustomizationAction;
use feature_models::PickerAction;
use packages::pid;
use production::{account_of, poll_until};
use support::*;

const VIDEO: &str = "package:video";
const METADATA: &str = "channels/stable.json";

/// The network of the catalog, where an address waits for as long as its gate is closed.
struct HeldNetwork {
    network: Arc<dyn HttpExchangePort>,
    held: Mutex<BTreeMap<String, Arc<StepGate>>>,
}

impl HeldNetwork {
    fn hold(&self, address: &str) -> Arc<StepGate> {
        Arc::clone(self.held.lock().unwrap().entry(address.to_owned()).or_default())
    }
}

impl HttpExchangePort for HeldNetwork {
    fn exchange(&self, request: &HttpRequest) -> Result<HttpResponse, TransportFailure> {
        let url = request.url().as_str().to_owned();
        let gate =
            self.held.lock().unwrap().iter().find(|(address, _)| url.ends_with(*address)).map(|(_, gate)| gate.clone());
        if let Some(gate) = gate {
            gate.pass();
        }
        self.network.exchange(request)
    }
}

/// The Production host with its catalog behind a [`HeldNetwork`], and where the package [`VIDEO`] is
/// fetched from.
fn start(world: &World) -> (DesktopHost, Arc<HeldNetwork>, String) {
    let payload = publish_catalog(&world.platform);
    let offers = payload["packages"].as_array().unwrap();
    let video = offers.iter().find(|package| package["payloadUrl"].as_str().unwrap().contains("video")).unwrap();
    let address = video["payloadUrl"].as_str().unwrap().rsplit_once('/').unwrap().1.to_owned();
    let mut composed = world.compose();
    let services = composed.environment.customization.take().unwrap();
    let network = Arc::new(HeldNetwork { network: services.http, held: Mutex::default() });
    composed.environment.customization = Some(CustomizationServices { http: network.clone(), ..services });
    (composed.desktop_host(world.config(Some(world.directory()))), network, address)
}

fn window(host: &DesktopHost, surface: Surface) -> Runtime<WindowShell> {
    opened(host.open_window(surface).headless(VIEWPORT, Env::new(false, 2.0)))
}

/// Shows the catalog in the window and returns the key that installs [`VIDEO`].
fn video_offered(rt: &mut Runtime<WindowShell>) -> String {
    show_catalog(rt);
    install_key(rt, "Audio and video")
}

/// Whether the card of `install` says that it is being installed.
fn is_installing(rt: &Runtime<WindowShell>, install: &str) -> bool {
    let page = host_of(rt).page(id_of(rt)).unwrap();
    page.component::<StatusMark>(install).is_some()
}

/// Whether the page says that it looks for what is new. It has a word for that once something is installed.
fn is_checking(rt: &Runtime<WindowShell>) -> bool {
    let page = host_of(rt).page(id_of(rt)).unwrap();
    let check = page.component::<Button>("customization/refresh");
    check.is_some_and(|check| check.label == Message::CustomizationChecking.into())
}

fn is_installed(host: &DesktopHost) -> bool {
    host.package_state(&pid(VIDEO), &InstallScope::Global).is_some()
}

/// A download that ends says that the package is there. It says nothing of the refresh that was pressed
/// since and is still on its way, and a refresh that ends says nothing of the download.
#[test]
fn an_answer_ends_what_it_was_asked_for_and_not_what_the_window_waits_for_since() {
    for download_first in [true, false] {
        let world = World::new("superseded-notice");
        let (host, network, package) = start(&world);
        let mut rt = window(&host, Surface::Customization);
        let install = video_offered(&mut rt);
        let (download, refresh_of) = (network.hold(&package), network.hold(METADATA));
        press_only(&mut rt, &install);
        until(&mut rt, "the download", |_| download.entered() == 1);
        host.customization_action(id_of(&rt), CustomizationAction::RefreshCatalog).unwrap();
        until(&mut rt, "the refresh", |_| refresh_of.entered() == 1);
        assert!(is_installing(&rt, &install));

        if download_first {
            download.open();
            until(&mut rt, "the package", |rt| is_installed(host_of(rt)));
            assert!(is_checking(&rt), "the catalog was not read yet");
        } else {
            let idle = || host.runtime_diagnostics().lane_loads()["cloud"].held() == 0;
            refresh_of.open();
            until(&mut rt, "the catalog", |_| idle());
            assert!(is_installing(&rt, &install), "the package is not there yet");
        }
        download.open();
        refresh_of.open();
        refresh(&mut rt);
        assert!(is_installed(&host) && !is_installing(&rt, &install) && !is_checking(&rt));
        assert_eq!((download.overstayed(), refresh_of.overstayed()), (0, 0));
    }
}

/// Account a installs a package and signs out, or hands over to account b, while its files are on their way.
#[test]
fn an_install_does_not_go_on_for_nobody_or_for_the_next_account() {
    for next in [None, Some("acct_b")] {
        let world = World::new("superseded-install");
        let (host, network, package) = start(&world);
        let mut rt = window(&host, Surface::Account);
        sign_in(&world, &mut rt, "account/sign-in", "acct_a");
        go(&mut rt, Surface::Customization);
        let install = video_offered(&mut rt);
        let download = network.hold(&package);
        press_only(&mut rt, &install);
        until(&mut rt, "the download", |_| download.entered() == 1);

        let epoch = host.account_snapshot().unwrap().epoch;
        host.account_action(id_of(&rt), AccountAction::SignOut { epoch }).unwrap();
        until(&mut rt, "the sign-out", |rt| account_of(host_of(rt)).is_none());
        if let Some(next) = next {
            world.platform.state().signing_in = next.to_owned();
            let edition = feature_account::AccountEditionChoice::Intl;
            host.account_action(id_of(&rt), AccountAction::SignIn(edition)).unwrap();
            until(&mut rt, "the authorize page", |_| world.browser.opened().len() == 2);
            let link = format!("codepuppy://auth/callback?state={}&code=code-{next}", world.browser.last_state());
            host.ingest_deep_link(&link).unwrap();
            until(&mut rt, "the next account", |rt| account_of(host_of(rt)).as_deref() == Some(next));
        }
        download.open();
        refresh(&mut rt);
        assert!(!is_installed(&host), "the next account ({next:?}) asked for nothing");
        assert_eq!((page_says(&rt), host.job_error(id_of(&rt))), (None, None));
        assert_eq!(download.overstayed(), 0);

        // Who is there now installs it as before.
        press(&mut rt, &install);
        assert!(is_installed(&host));
    }
}

/// The user saves an endpoint with its key, and right behind it signs out or clears the credentials. The key is theirs
/// whoever is signed in: a sign-out leaves it, and the next start has it. A clear takes it, and nothing puts it back.
#[test]
fn a_key_of_an_endpoint_saved_right_before_the_sign_out_stays_and_right_before_a_clear_goes() {
    for clears in [false, true] {
        let world = World::new("superseded-key");
        let host = world.start();
        let mut rt = window(&host, Surface::Account);
        sign_in(&world, &mut rt, "account/sign-in", "acct_a");
        go(&mut rt, Surface::Models);
        press(&mut rt, "models/picker");
        let save = |rt: &mut Runtime<WindowShell>, id: &str| {
            press(rt, "models/custom-add");
            for (field, text) in [
                ("models/custom-id", id),
                ("models/custom-name", id),
                ("models/custom-url", "https://lab.example.test/v1"),
                ("models/custom-model", "lab-large"),
                ("models/custom-key", "sk-a"),
            ] {
                fill(rt, field, text);
            }
            host.picker_action(id_of(rt), PickerAction::SaveCustomProvider).unwrap();
        };
        let keyed = |host: &DesktopHost| {
            let keyed = host.account_service().unwrap().snapshot().byok_providers;
            keyed.iter().map(|id| id.as_str().to_owned()).collect::<Vec<_>>()
        };

        save(&mut rt, "my-lab");
        if clears {
            host.clear_as_asked(id_of(&rt), ClearLevel::Credentials).unwrap();
            poll_until(&host, "the clear", |host| matches!(host.clear_phase(), ClearPhase::Completed { .. }));
        } else {
            let epoch = host.account_snapshot().unwrap().epoch;
            host.account_action(id_of(&rt), AccountAction::SignOut { epoch }).unwrap();
            // Both are done before the host looks again.
            let deadline = Instant::now() + Duration::from_secs(10);
            while host.runtime_diagnostics().lane_loads()["account"].unread != 2 {
                assert!(Instant::now() < deadline, "{:?}", host.runtime_diagnostics().lane_loads());
                std::thread::yield_now();
            }
        }
        refresh(&mut rt);
        let mut stored = if clears { Vec::new() } else { vec!["my-lab"] };
        assert_eq!(keyed(&host), stored, "cleared: {clears}");
        assert_eq!(account_of(&host), None);
        let is_told = element(&rt, "models/custom-cancel").is_some();
        assert!(clears || !is_told, "the form says that it was not saved");

        // Whoever is there now keeps a key as before.
        if is_told {
            press(&mut rt, "models/custom-cancel");
        }
        save(&mut rt, "my-lab-2");
        refresh(&mut rt);
        stored.push("my-lab-2");
        assert_eq!(keyed(&host), stored, "cleared: {clears}");
        drop((rt, host));

        let host = world.start();
        let _window = window(&host, Surface::Models);
        poll_until(&host, "the stored keys", |host| host.account_service().unwrap().are_keys_known());
        assert_eq!(keyed(&host), stored, "cleared: {clears}, at the next start");
        assert_eq!(account_of(&host), None);
    }
}
