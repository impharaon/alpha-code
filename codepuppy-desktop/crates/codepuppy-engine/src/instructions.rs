//! The instruction files the host writes for its engines before it starts one: what product the
//! model works in and what that can do now, and how to answer (ADR-015#prompts, T11). And what the
//! commands of the engine say in this application.
//!
//! The wording is the one of `codepuppy-identity.ts` and `codepuppy-behavior.ts` in `packages/ext/host/main`
//! and of `codepuppy-prompts.ts` in `packages/ext/src`; the tests hold the bytes equal.
//! [`crate::PerceptionFiles`] writes the files: the engine only reads its data root, so a file that is not
//! there stays missing for it.

use serde_json::{Map, Value, json};

use crate::perception::{
    CapabilitySummary, CloudCapability, EndpointRouteMode, PerceptionBudgets, PerceptionError, PerceptionInputs,
    PerceptionPlan, RuntimeVisibility, plan_perception,
};

/// How to answer. The same for every engine.
const BEHAVIOR: &str = include_str!("../assets/response-guidance.md");

/// The commands the engine brings (`applyPromptTakeover`), as its configuration has them. A review is the work of an
/// agent of its own.
pub fn factory_commands() -> Map<String, Value> {
    let init = json!({
        "template": include_str!("../assets/command-init.md"),
        "description": "guided AGENTS.md setup",
    });
    let review = json!({
        "template": include_str!("../assets/command-review.md"),
        "description": "review changes [commit|branch|pr], defaults to uncommitted",
        "subagent": true,
    });
    [("init", init), ("review", review)].map(|(name, command)| (name.to_owned(), command)).into_iter().collect()
}

/// Room for the texts as they are with something to spare: both are read at the start of every
/// conversation.
const BUDGETS: PerceptionBudgets = PerceptionBudgets { identity_bytes: 4 * 1024, behavior_bytes: 8 * 1024 };

/// The search tool of the cloud, which the kill switch takes away.
const CLOUD_WEB_SEARCH: &str = "cloud_web_search";

/// The cloud tools the extension registers, in the order of `CLOUD_NATIVE_TOOLS`
/// (`packages/schema/src/codepuppy-cloud-tools.ts`).
const CLOUD_TOOLS: [&str; 10] = [
    CLOUD_WEB_SEARCH,
    "cloud_web_fetch",
    "cloud_vision",
    "cloud_image_generate",
    "cloud_decide",
    "cloud_account_status",
    "cloud_dispatch",
    "cloud_status",
    "cloud_cancel",
    "cloud_video_understand",
];

/// What the model can really do in the engine that is about to start.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SessionCapabilities {
    /// No tool of CodePuppy searches the web: the switch the engine is started with.
    pub web_search_killed: bool,
    /// An account is signed in and its credential is valid, so the cloud tools answer.
    pub cloud_ready: bool,
    /// The computer-use package that comes with the application is installed and enabled.
    pub computer_use: bool,
}

fn identity(capabilities: SessionCapabilities) -> String {
    let SessionCapabilities { web_search_killed, cloud_ready, computer_use } = capabilities;
    let mut text = String::from(
        "# Code Puppy\n\n\
         You are running inside **Code Puppy**, a macOS coding agent.\n\
         When the user asks what app, product, or tool this is, refer to yourself as \"Code Puppy\".\n\n\
         ## Capabilities available this session\n",
    );
    // The local search needs no account; both go with the switch.
    if !web_search_killed {
        text.push_str(
            "- Web search is enabled for every model in this app (not just the default provider) — reach for it \
             whenever a task needs current or external information.\n",
        );
    }
    if cloud_ready {
        let offered = CLOUD_TOOLS.iter().filter(|name| !web_search_killed || **name != CLOUD_WEB_SEARCH);
        let names: Vec<String> = offered.map(|name| format!("`{name}`")).collect();
        text.push_str(&format!(
            "- Code Puppy cloud tools are ready for the signed-in account: {}. Billed ones charge that account per \
             call; `cloud_account_status` is free and shows the allowance. A task started with `cloud_dispatch` \
             posts its files back to this session by itself.\n",
            names.join(", "),
        ));
    } else {
        text.push_str(
            "- Code Puppy has built-in cloud tools (`cloud_*`). They need a signed-in Code Puppy account and were \
             not ready when this engine started: call `codepuppy_access` to check before relying on any of them.\n",
        );
    }
    if computer_use {
        text.push_str(
            "- Computer use is on: call `tools[\"codepuppy-computer-use\"].<tool>(…)` inside `execute` to read and \
             operate app and browser windows in the background. Load the `computer-use` skill, then start read-only \
             with `tools[\"codepuppy-computer-use\"].list_windows({})`.\n",
        );
    }
    text.push_str(
        "\nThis note sets the product name and the capability facts above. In every other respect behave exactly as \
         configured — do not change your coding behavior here.\n",
    );
    text
}

/// The instruction files of an engine whose model can do `capabilities`.
pub fn plan_instructions(capabilities: SessionCapabilities) -> Result<PerceptionPlan, PerceptionError> {
    let cloud = match capabilities {
        SessionCapabilities { web_search_killed: true, .. } => CloudCapability::KillSwitch,
        SessionCapabilities { cloud_ready: true, .. } => CloudCapability::Ready,
        _ => CloudCapability::SignedOut,
    };
    let inputs = PerceptionInputs {
        identity_markdown: identity(capabilities),
        behavior_markdown: BEHAVIOR.to_owned(),
        instruction_files: Vec::new(),
        skill_directories: Vec::new(),
        capabilities: CapabilitySummary { endpoint_route: EndpointRouteMode::Direct, cloud },
        runtime: RuntimeVisibility::default(),
    };
    plan_perception(inputs, BUDGETS)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    /// What `script` prints, run with Bun from `packages/ext` on the published sources. Bun is found
    /// through `BUN`, else on the `PATH`.
    fn published(script: &str) -> serde_json::Value {
        let bun = std::env::var_os("BUN").unwrap_or_else(|| "bun".into());
        let output = std::process::Command::new(bun)
            .args(["-e", script])
            .current_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../../../packages/ext"))
            .output()
            .expect("the published sources need Bun");
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        serde_json::from_slice(&output.stdout).unwrap()
    }

    #[test]
    fn the_commands_say_what_the_published_sources_have_them_say() {
        let published = published(
            "import { applyPromptTakeover } from './src/codepuppy-prompts'
             const takeover = {}
             applyPromptTakeover(takeover)
             console.log(JSON.stringify(Object.fromEntries(Object.entries(takeover.command).map(
               ([name, { subtask, ...command }]) => [name, { ...command, ...(subtask ? { subagent: true } : {}) }]))))",
        );
        assert_eq!(Value::Object(factory_commands()), published);
    }

    #[test]
    fn every_engine_is_told_what_the_published_sources_say() {
        let published = published(
            "import { CLOUD_NATIVE_TOOLS } from '../schema/src/codepuppy-cloud-tools'
             import { CODEPUPPY_BEHAVIOR_MD } from './host/main/codepuppy-behavior'
             import { buildCodePuppyCapabilities, buildCodePuppyIdentity } from './host/main/codepuppy-identity'
             const bits = [false, true]
             const identities = bits.flatMap((killed) => bits.flatMap((ready) => bits.map((computerUse) =>
               buildCodePuppyIdentity(
                 buildCodePuppyCapabilities({
                   localWebSearch: !killed,
                   cloudWebSearch: !killed && ready,
                   cloudAccess: ready ? 'ready' : 'logged-out',
                   computerUse,
                 }),
                 CLOUD_NATIVE_TOOLS.filter((name) => !killed || name !== 'cloud_web_search'),
               ))))
             console.log(JSON.stringify({ identities, behavior: CODEPUPPY_BEHAVIOR_MD }))",
        );
        let mut identities = published["identities"].as_array().unwrap().iter();
        for web_search_killed in [false, true] {
            for cloud_ready in [false, true] {
                for computer_use in [false, true] {
                    let capabilities = SessionCapabilities { web_search_killed, cloud_ready, computer_use };
                    let plan = plan_instructions(capabilities).unwrap();
                    let identity = std::str::from_utf8(plan.identity()).unwrap();
                    assert_eq!(identity, identities.next().unwrap().as_str().unwrap(), "{capabilities:?}");
                    assert_eq!(std::str::from_utf8(plan.behavior()).unwrap(), published["behavior"].as_str().unwrap());
                }
            }
        }
        assert!(identities.next().is_none());
    }
}
