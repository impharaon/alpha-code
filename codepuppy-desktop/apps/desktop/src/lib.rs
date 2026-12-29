//! CodePuppy native desktop host (ADR-060, design §6.6). The crate is organised by responsibility:
//!
//! * [`bootstrap`]: channel, data root, command line and start facts;
//! * [`composition`]: the one production composition root that builds adapters and the host;
//! * [`application`]: use cases that forward typed actions to the owning domain and apply receipts;
//! * [`runtime`]: bounded background lanes, on-demand resources, receipt fences and lease scopes;
//! * [`windows`]: each window's own state and leases;
//! * [`navigation`]: pages and where a deep link lands;
//! * [`commands`]: each closed command mapped to its typed action;
//! * [`shell`]: Rune events and view assembly;
//! * [`waiting`]: the window of a launch the running application does not answer;
//! * [`bindings`]: per-feature read-only projections and action forwarding.
//!
//! It makes no business decision itself: domains decide and own their facts.
#![forbid(unsafe_code)]

pub mod application;
pub mod bootstrap;
pub mod commands;
pub mod composition;
pub mod navigation;
pub mod recovery;
pub mod runtime;
pub mod shell;
pub mod waiting;
pub mod windows;

/// Per-feature read-only projections and action forwarding.
pub mod bindings {
    pub mod about;
    pub mod account;
    pub mod activity;
    pub(crate) mod allowed;
    pub mod automation;
    pub mod broken;
    pub mod build_identity;
    pub(crate) mod chat_installs;
    pub(crate) mod cloud_task;
    pub(crate) mod components;
    pub(crate) mod connector_sign_in;
    pub(crate) mod connector_start;
    pub mod conversation;
    pub mod customization;
    pub mod dialog;
    pub(crate) mod drawings;
    pub mod gone;
    pub mod models;
    pub mod package_tools;
    pub mod palette;
    pub mod pictures;
    pub mod problems;
    pub(crate) mod produced;
    pub mod project_trust;
    pub(crate) mod providers;
    pub mod review;
    pub mod settings;
    pub mod sidebar;
    pub(crate) mod sources;
    pub mod status;
    pub(crate) mod tool_rules;
    pub mod updates;
    pub(crate) mod wall_time;
    pub mod workspace;
}

pub use application::automation_wakes::ScheduledWakes;
pub use application::notices::{NoticeClicks, Notices};
pub use application::pages::Place;
pub use application::{
    BackgroundPlan, BackgroundResume, CustomListState, DesktopHost, EpochPropagation, HostError, LinkOutcome,
    UpdateState, UserFiles, Woken,
};
pub use bindings::account::{AccountGateway, GatewayError, UnavailableAccountGateway};
pub use bootstrap::{
    ArgumentError, BUILD_CHANNEL, EngineSummary, HeadlessSummary, LaunchError, LaunchMode, LaunchOptions, WINDOW_TITLE,
    claim_data_root, desktop_host, engine_smoke, headless_smoke, launch, launch_config, parse_arguments,
    production_host, run, run_at, wake,
};
pub use composition::account_link::CatalogFeedPort;
pub use composition::engine::{EngineActivatorPort, EngineRuntimePorts, LazyEngine};
pub use composition::production::{HostSeams, ProductionPorts};
pub use composition::profiles::{ComposedHost, CompositionProfile, compose_for_profile};
pub use composition::{
    AccountEpochSink, Composition, CompositionError, HostConfig, HostEnvironment, PlatformWriteHardening,
    SealedAccountComposition, SettingsPortsBox, StartOrder, WalletPagePort, compose, compose_with_sealer,
};
pub use navigation::Surface;
pub use recovery::{RecoveryAction, RecoveryWindow, Trouble};
pub use runtime::TaskSubmitError;
pub use shell::{WALLET_SIZE, WalletShell, WindowShell};
pub use waiting::WaitingWindow;
pub use windows::{ChatSlot, Presented, WINDOW_SIZE, WindowSummary};
