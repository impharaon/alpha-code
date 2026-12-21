import { expect, test } from "bun:test"
import architecture from "../../../../scripts/native-architecture/baseline/architecture.json"
import catalog from "../../../../scripts/native-architecture/baseline/contracts.json"
import { checkManifests, checkPolicy, checkRepoManifestLocations } from "../../../../scripts/native-architecture/rules"

const rules = checkPolicy(architecture, catalog.contracts)

function declarations(extra = "") {
  return new Map([
    [
      "Cargo.toml",
      '[workspace]\nmembers=["features/*","crates/*"]\n[workspace.dependencies]\n' +
        'files = { package="codepuppy-storage", path="crates/codepuppy-storage" }\n' +
        'contracts = { package="codepuppy-contracts", path="crates/codepuppy-contracts" }\n' +
        `rune = { git="${architecture.pins.runeGit}", rev="${architecture.pins.rune}" }`,
    ],
    [
      "features/settings/Cargo.toml",
      '[package]\nname="feature-settings"\n[dependencies]\n' +
        'widgets={ package="codepuppy-ui", path="../../crates/codepuppy-ui" }\n' +
        "contracts={ workspace=true }\n" +
        extra,
    ],
    ["crates/codepuppy-contracts/Cargo.toml", '[package]\nname="codepuppy-contracts"\n[dependencies]\nserde="1"'],
    ["crates/codepuppy-contracts/src/lib.rs", "pub struct Redacted<T>(T);\npub struct Auth { pub access_token: Redacted<String> }"],
    ["crates/codepuppy-ui/Cargo.toml", '[package]\nname="codepuppy-ui"\n[dependencies]\nrune={ workspace=true }'],
    ["crates/codepuppy-models/Cargo.toml", '[package]\nname="codepuppy-models"\n[dependencies]\ncontracts={ workspace=true }'],
    ["crates/codepuppy-platform/Cargo.toml", '[package]\nname="codepuppy-platform"\n[dependencies]\ncontracts={ workspace=true }'],
    ["crates/codepuppy-platform/src/lib.rs", '#[cfg(target_os = "windows")]\npub fn apply_dacl() {}'],
    ["crates/codepuppy-storage/Cargo.toml", '[package]\nname="codepuppy-storage"'],
    ["crates/codepuppy-storage/src/lib.rs", 'const NAME: &str = "settings.json";'],
  ])
}

test("G1: features use UI and zero-IO contracts while all 68 layout paths stay in codepuppy-storage", () => {
  const tree = declarations()
  expect(() => checkManifests(tree, rules)).not.toThrow()
  for (const snippet of [
    'fn open() { read("default.dat") }',
    'fn open() { read("packages.db") }',
    'fn open() { read("opencode.db") }',
    'fn open() { read("state/ui/legacy.json") }',
    'fn open() { read("credentials/auth.json") }',
    '#[cfg(test)]\nmod tests { #[test] fn ok() {} }\npub fn after_test() { read("capability-rules.json") }',
  ]) {
    const candidate = declarations()
    candidate.set("features/settings/src/lib.rs", snippet)
    expect(() => checkManifests(candidate, rules)).toThrow("G1")
  }
})

test("G2 & G3: authority overlap, view/contract writers, unowned contracts and brand leaks are rejected", () => {
  const dupAuthority = structuredClone(architecture)
  dupAuthority.authority.opencode.push("tool-policy-execution-gate")
  expect(() => checkPolicy(dupAuthority, catalog.contracts)).toThrow("G2")

  const viewWriter = structuredClone(architecture)
  viewWriter.writers["model-choice"] = "feature-models"
  expect(() => checkPolicy(viewWriter, catalog.contracts)).toThrow("G2")

  const contractWriter = structuredClone(architecture)
  contractWriter.writers["model-choice"] = "codepuppy-contracts"
  expect(() => checkPolicy(contractWriter, catalog.contracts)).toThrow("G2")

  expect(() => checkPolicy(architecture, { ...catalog.contracts, Incomplete: { writer: "missing" } })).toThrow("G3")

  const brandedUi = declarations()
  brandedUi.set("crates/codepuppy-ui/src/lib.rs", 'pub const LINK: &str = "https://opencode.ai/zen";')
  expect(() => checkManifests(brandedUi, rules)).toThrow("G2 E4")
})

test("G3 R1 & E3: codepuppy-contracts rejects serde_json::Value holes and unredacted secret String fields in prod", () => {
  const untyped = declarations()
  untyped.set("crates/codepuppy-contracts/src/lib.rs", "pub struct Hole { pub payload: serde_json::Value }")
  expect(() => checkManifests(untyped, rules)).toThrow("G3 R1")

  const rawSecret = declarations()
  rawSecret.set("crates/codepuppy-contracts/src/lib.rs", "pub struct Leak { pub refresh_token: Option<String> }")
  expect(() => checkManifests(rawSecret, rules)).toThrow("G3 E3")

  const goldenTestOnly = declarations()
  goldenTestOnly.set(
    "crates/codepuppy-contracts/src/lib.rs",
    'pub struct Clean { pub id: u64 }\n#[cfg(test)]\nmod tests {\n  fn golden() { let _v: serde_json::Value = serde_json::from_str("{}").unwrap(); }\n}',
  )
  expect(() => checkManifests(goldenTestOnly, rules)).not.toThrow()
})

test("G4 D1, D2 & E5: target, build, optional, renamed, lockfile closure and Rune git pins are enforced", () => {
  for (const edge of [
    "files = { workspace=true }",
    '[target.\'cfg(windows)\'.build-dependencies]\nfiles={package="codepuppy-storage",path="../../crates/codepuppy-storage"}',
    'kit={ package="opencode-kit", version="*", optional=true }',
    'session={ package="session-view", version="*" }',
    '[dev-dependencies]\nsdk={package="opencode-ai",version="*"}',
    'copy={package="codepuppy-ui", path="../../crates/codepuppy-storage"}',
  ]) expect(() => checkManifests(declarations(edge), rules)).toThrow("G4")

  expect(() => rules.checkEdge("codepuppy-engine", "codepuppy-session", "test")).not.toThrow()
  expect(() => rules.checkEdge("codepuppy-engine", "codepuppy-settings", "test")).not.toThrow()
  expect(() => rules.checkEdge("codepuppy-engine", "codepuppy-storage", "test")).not.toThrow()
  expect(() => rules.checkEdge("codepuppy-storage", "codepuppy-engine", "test")).toThrow("G4")
  expect(() => rules.checkEdge("codepuppy-platform", "codepuppy-settings", "test")).toThrow("G4")
  expect(() => rules.checkEdge("codepuppy-models", "rune", "test")).toThrow("G4")
  expect(() => rules.checkEdge("codepuppy-models", "reqwest", "test")).toThrow("G4")
  expect(() => rules.checkEdge("codepuppy-contracts", "tokio", "test")).toThrow("G4")
  expect(() => rules.checkEdge("codepuppy-contracts", "rusqlite", "test")).toThrow("G4")

  const badRunePin = declarations()
  badRunePin.set(
    "crates/codepuppy-ui/Cargo.toml",
    '[package]\nname="codepuppy-ui"\n[dependencies]\nrune={ git="https://github.com/anomalyco/rune", rev="0000000000000000000000000000000000000000" }',
  )
  expect(() => checkManifests(badRunePin, rules)).toThrow("G4 E5")

  const poisonedUiLock = declarations()
  poisonedUiLock.set(
    "Cargo.lock",
    '[[package]]\nname = "codepuppy-ui"\ndependencies = ["rune-bridge 0.1.0"]\n[[package]]\nname = "rune-bridge"\ndependencies = ["opencode-kit 0.1.0"]\n[[package]]\nname = "opencode-kit"\n',
  )
  expect(() => checkManifests(poisonedUiLock, rules)).toThrow("G4 D2 Cargo.lock")

  const poisonedContractLock = declarations()
  poisonedContractLock.set(
    "Cargo.lock",
    '[[package]]\nname = "codepuppy-contracts"\ndependencies = ["helper 0.1.0"]\n[[package]]\nname = "helper"\ndependencies = ["rusqlite 0.32.0"]\n[[package]]\nname = "rusqlite"\n',
  )
  expect(() => checkManifests(poisonedContractLock, rules)).toThrow("G4 D1 Cargo.lock")
})

test("G4 R5, E5 & E6: direct IO, OS cfg outside platform, ambient clocks/env, unsafe and prod unwrap fail closed", () => {
  const directIo = declarations()
  directIo.set("crates/codepuppy-models/src/lib.rs", "pub fn load() { let _ = std::fs::read_to_string; }")
  expect(() => checkManifests(directIo, rules)).toThrow("G4 R5")

  const osCfgOutsidePlatform = declarations()
  osCfgOutsidePlatform.set("crates/codepuppy-models/src/lib.rs", '#[cfg(target_os = "macos")]\npub fn mac_only() {}')
  expect(() => checkManifests(osCfgOutsidePlatform, rules)).toThrow("G4 E5")

  const ambientClock = declarations()
  ambientClock.set("crates/codepuppy-models/src/lib.rs", "pub fn ts() { let _ = std::time::SystemTime::now(); }")
  expect(() => checkManifests(ambientClock, rules)).toThrow("G4 E6")

  const ambientEnv = declarations()
  ambientEnv.set("crates/codepuppy-models/src/lib.rs", 'pub fn home() { let _ = std::env::var("HOME"); }')
  expect(() => checkManifests(ambientEnv, rules)).toThrow("G4 E6")

  const unsafeBlock = declarations()
  unsafeBlock.set("crates/codepuppy-models/src/lib.rs", "pub fn bad() { unsafe { core::hint::unreachable_unchecked() } }")
  expect(() => checkManifests(unsafeBlock, rules)).toThrow("G4 R5")

  const prodUnwrap = declarations()
  prodUnwrap.set("crates/codepuppy-models/src/lib.rs", "pub fn bad(x: Option<u8>) -> u8 { x.unwrap() }")
  expect(() => checkManifests(prodUnwrap, rules)).toThrow("G4 R5")

  const unclosedCfgTest = declarations()
  unclosedCfgTest.set("crates/codepuppy-models/src/lib.rs", "#[cfg(test)]\nmod tests {\npub fn hidden() { None::<u8>.unwrap(); }")
  expect(() => checkManifests(unclosedCfgTest, rules)).toThrow("G4 unclosed")
})

test("G4: unregistered Cargo manifests outside allowed workspaces and layer/adapter cycles are rejected", () => {
  expect(() =>
    checkRepoManifestLocations(
      [
        { file: "packages/process-daemon/Cargo.toml", raw: '[package]\nname="process-daemon"' },
        { file: "packages/desktop/Cargo.toml", raw: '[package]\nname="opencode-desktop"' },
      ],
      architecture.workspace,
      rules.layers,
    ),
  ).not.toThrow()

  expect(() =>
    checkRepoManifestLocations(
      [{ file: "rogue-rust/Cargo.toml", raw: '[package]\nname="innocent-helper"' }],
      architecture.workspace,
      rules.layers,
    ),
  ).toThrow("G4 unregistered Cargo manifest")

  expect(() =>
    checkRepoManifestLocations(
      [{ file: "packages/process-daemon/sub/Cargo.toml", raw: '[package]\nname="codepuppy-sneaky"' }],
      architecture.workspace,
      rules.layers,
    ),
  ).toThrow("G4 native package outside")

  expect(() => checkManifests(new Map([["src/lib.rs", ""]]), rules)).toThrow("G4")

  const layerCycle = structuredClone(architecture)
  layerCycle.allowed_layer_edges.adapter.push("application")
  expect(() => checkPolicy(layerCycle, catalog.contracts)).toThrow("G4 cycle")

  const adapterCycle = structuredClone(architecture)
  adapterCycle.allowed_adapter_edges["codepuppy-storage"].push("codepuppy-engine")
  expect(() => checkPolicy(adapterCycle, catalog.contracts)).toThrow("G4 cycle")
})
