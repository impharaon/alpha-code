import { expect, test } from "bun:test"
import { spawnSync } from "node:child_process"
import { cpSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { dirname, join } from "node:path"
import architecture from "../../../../scripts/native-architecture/baseline/architecture.json"
import capabilityWiring from "../../../../scripts/native-architecture/baseline/capability-wiring.json"
import catalog from "../../../../scripts/native-architecture/baseline/contracts.json"
import moduleStandards from "../../../../scripts/native-architecture/baseline/module-standards.json"
import runtimeBenchmarks from "../../../../scripts/native-architecture/baseline/runtime-benchmarks.json"
import runtimeComponents from "../../../../scripts/native-architecture/baseline/runtime-components.json"
import runtimeResources from "../../../../scripts/native-architecture/baseline/runtime-resources.json"
import runtimeTransitions from "../../../../scripts/native-architecture/baseline/runtime-transitions.json"
import older from "../../../../scripts/native-architecture/records-before-native.json"
import rustWorkspaces from "../../../../scripts/native-architecture/baseline/rust-workspaces.json"
import lock from "../../../../scripts/native-architecture/baseline/source.lock.json"
import { checkFoundation, type FoundationInputs } from "../../../../scripts/native-architecture/foundation"
import { checkG6, collectG6Violations } from "../../../../scripts/native-architecture/g6"
import { checkG7, collectG7Violations, type RuntimeInputs } from "../../../../scripts/native-architecture/g7"
import { checkG8, collectG8Violations, G8_GATE } from "../../../../scripts/native-architecture/g8"
// The suites of G3's wire vectors, G8, G9, G10, T08, T24 and what they stand on live beside their gates and run here, which is where the test gate looks.
import "../../../../scripts/native-architecture/wire.cases"
import "../../../../scripts/native-architecture/g8.test"
import "../../../../scripts/native-architecture/g9.cases"
import "../../../../scripts/native-architecture/g10.cases"
import "../../../../scripts/native-architecture/t08-consumers.cases"
import "../../../../scripts/native-architecture/t24-parity.cases"
import "../../../../scripts/native-package/benchmarks.cases"
import "../../../../scripts/native-package/detached.cases"
import {
  checkG11Native,
  collectG11Violations,
  readDecisionRegistry,
  readG11Files,
} from "../../../../scripts/native-architecture/g11"
import {
  analyzeModule,
  analyzePort,
  buildWorkspaceModel,
  classifyChange,
  type ImpactInputs,
  verifyWithCargoMetadata,
} from "../../../../scripts/native-architecture/impact"
import {
  checkG5,
  checkManifests,
  checkPolicy,
  checkRepoManifestLocations,
  collectG5Violations,
  readWorkspaceSources,
} from "../../../../scripts/native-architecture/rules"
import { names as snapshotNames, verifySnapshot } from "../../../../scripts/native-architecture/snapshot"
import {
  hasCommit,
  readInventory,
  type UpstreamInventory,
  verifyUpstreamInventory,
} from "../../../../scripts/native-architecture/upstream-inventory"
import { layoutPaths } from "./user-data-layout"

const rules = checkPolicy(architecture, catalog.contracts)
const repoRoot = join(import.meta.dir, "../../../..")
const realWorkspaceRoot = join(repoRoot, architecture.workspace)
const crates = [...rules.layers.keys()]
const inventory = readInventory()
const manifestSources = { inventory, rustWorkspaces }

function declarations(extra = "") {
  return new Map([
    [
      "Cargo.toml",
      '[workspace]\nmembers=["apps/*","features/*","crates/*"]\n[workspace.dependencies]\n' +
        'files = { package="codepuppy-storage", path="crates/codepuppy-storage" }\n' +
        'contracts = { package="codepuppy-contracts", path="crates/codepuppy-contracts" }\n' +
        `rune = { git="${architecture.pins.runeGit}", rev="${architecture.pins.rune}" }`,
    ],
    [
      "apps/desktop/Cargo.toml",
      '[package]\nname="codepuppy-desktop"\n[dependencies]\ncontracts={ workspace=true }',
    ],
    ["apps/desktop/src/main.rs", "fn main() {}"],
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

function cleanLockfile() {
  return [
    '[[package]]\nname = "codepuppy-desktop"\nversion = "0.1.0"\ndependencies = ["codepuppy-contracts 0.1.0"]',
    '[[package]]\nname = "feature-settings"\nversion = "0.1.0"\ndependencies = ["codepuppy-ui 0.1.0", "codepuppy-contracts 0.1.0"]',
    '[[package]]\nname = "codepuppy-contracts"\nversion = "0.1.0"\ndependencies = ["serde 1.0.0"]',
    '[[package]]\nname = "codepuppy-ui"\nversion = "0.1.0"\ndependencies = ["rune 0.1.0"]',
    '[[package]]\nname = "codepuppy-models"\nversion = "0.1.0"\ndependencies = ["codepuppy-contracts 0.1.0"]',
    '[[package]]\nname = "codepuppy-platform"\nversion = "0.1.0"\ndependencies = ["codepuppy-contracts 0.1.0"]',
    '[[package]]\nname = "codepuppy-storage"\nversion = "0.1.0"',
    '[[package]]\nname = "serde"\nversion = "1.0.0"',
    '[[package]]\nname = "rune"\nversion = "0.1.0"\n' + runeLockSource(architecture.pins.rune),
  ].join("\n")
}

function runeLockSource(rev: string) {
  return `source = "git+${architecture.pins.runeGit}?rev=${rev}#${rev}"`
}

test("G1: all 68 live LAYER_LAYOUT paths and legacy/derived filenames are rejected outside codepuppy-storage", () => {
  const tree = declarations()
  expect(() => checkManifests(tree, rules)).not.toThrow()

  const allLivePaths = Object.values(layoutPaths("")).map(rel => rel.slice(1))
  expect(allLivePaths.length).toBe(68)
  for (const relPath of [...allLivePaths, "default.dat", "opencode.db", "user-last-good-automation.jsonc"]) {
    const candidate = declarations()
    candidate.set("features/settings/src/lib.rs", `pub fn open() -> &'static str { "${relPath}" }`)
    expect(() => checkManifests(candidate, rules)).toThrow("G1")
  }
})

test("G2 & G3: authority overlap, view/contract writers, unowned contracts and all upstream brand literals fail closed", () => {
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

  for (const brand of ["OpenCode", "Zen", "opencode.ai", "https://opencode.ai/zen", "ChatGPT plan"]) {
    const brandedUi = declarations()
    brandedUi.set("crates/codepuppy-ui/src/lib.rs", `pub const COPY: &str = "${brand}";`)
    expect(() => checkManifests(brandedUi, rules)).toThrow("G2 E4")
  }

  const ordinaryWord = declarations()
  ordinaryWord.set("crates/codepuppy-ui/src/lib.rs", 'pub const STATE: &str = "frozen citizen dozen";')
  expect(() => checkManifests(ordinaryWord, rules)).not.toThrow()
})

test("G3 R1 & E3: grouped Value imports and unredacted secrets in contract or domain crates are rejected", () => {
  for (const snippet of [
    "pub struct Hole { pub payload: serde_json::Value }",
    "use serde_json::{Map, Value};\npub struct Hole { pub payload: Value }",
    "use serde_json::*;\npub struct Hole { pub payload: Value }",
  ]) {
    const untyped = declarations()
    untyped.set("crates/codepuppy-contracts/src/lib.rs", snippet)
    expect(() => checkManifests(untyped, rules)).toThrow("G3 R1")
  }

  const contractSecret = declarations()
  contractSecret.set("crates/codepuppy-contracts/src/lib.rs", "pub struct Leak { pub refresh_token: Option<String> }")
  expect(() => checkManifests(contractSecret, rules)).toThrow("G3 E3")

  const domainSecret = declarations()
  domainSecret.set("crates/codepuppy-models/src/lib.rs", "pub struct Cred { pub password: String }")
  expect(() => checkManifests(domainSecret, rules)).toThrow("G3 E3")

  const redactedDomainSecret = declarations()
  redactedDomainSecret.set(
    "crates/codepuppy-models/src/lib.rs",
    "pub struct Redacted<T>(T);\npub struct Cred { pub password: Option<Redacted<String>>, pub has_password: bool }",
  )
  expect(() => checkManifests(redactedDomainSecret, rules)).not.toThrow()

  // An alias is judged by the path it names: `sj::Value` is `serde_json::Value`.
  for (const snippet of [
    "use serde_json as sj;\npub struct H { pub v: sj::Value }",
    "extern crate serde_json as sj;\npub struct H { pub v: sj::Value }",
    "use serde_json::Value as AnyJson;\npub struct H { pub v: AnyJson }",
  ]) {
    const aliased = declarations()
    aliased.set("crates/codepuppy-contracts/src/lib.rs", snippet)
    expect(() => checkManifests(aliased, rules), snippet).toThrow("G3 R1")
  }

  const goldenTestOnly = declarations()
  goldenTestOnly.set(
    "crates/codepuppy-contracts/src/lib.rs",
    'pub struct Clean { pub id: u64 }\n#[cfg(test)]\nmod tests {\n  fn golden() { let _v: serde_json::Value = serde_json::from_str("{}").unwrap(); }\n}',
  )
  expect(() => checkManifests(goldenTestOnly, rules)).not.toThrow()
})

test("G4 D1, D2 & E5: UI prod allowlist, mandatory Rune git+rev pin, and version-aware Cargo.lock closures hold", () => {
  for (const edge of [
    "files = { workspace=true }",
    '[target.\'cfg(windows)\'.build-dependencies]\nfiles={package="codepuppy-storage",path="../../crates/codepuppy-storage"}',
    'kit={ package="opencode-kit", version="*", optional=true }',
    'session={ package="session-view", version="*" }',
    '[dev-dependencies]\nsdk={package="opencode-ai",version="*"}',
    'copy={package="codepuppy-ui", path="../../crates/codepuppy-storage"}',
  ]) expect(() => checkManifests(declarations(edge), rules)).toThrow("G4")

  const unapprovedUiProdDep = declarations()
  unapprovedUiProdDep.set("crates/codepuppy-ui/Cargo.toml", '[package]\nname="codepuppy-ui"\n[dependencies]\nserde="1"')
  expect(() => checkManifests(unapprovedUiProdDep, rules)).toThrow("G4 D2")

  const versionOnlyRune = declarations()
  versionOnlyRune.set("crates/codepuppy-ui/Cargo.toml", '[package]\nname="codepuppy-ui"\n[dependencies]\nrune="0.13"')
  expect(() => checkManifests(versionOnlyRune, rules)).toThrow("G4 E5")

  const wrongRevRune = declarations()
  wrongRevRune.set(
    "crates/codepuppy-ui/Cargo.toml",
    '[package]\nname="codepuppy-ui"\n[dependencies]\nrune={ git="https://github.com/anomalyco/rune", rev="0000000000000000000000000000000000000000" }',
  )
  expect(() => checkManifests(wrongRevRune, rules)).toThrow("G4 E5")

  expect(() => rules.checkEdge("codepuppy-engine", "codepuppy-session", "test")).not.toThrow()
  expect(() => rules.checkEdge("codepuppy-engine", "codepuppy-settings", "test")).not.toThrow()
  expect(() => rules.checkEdge("codepuppy-engine", "codepuppy-storage", "test")).not.toThrow()
  expect(() => rules.checkEdge("codepuppy-storage", "codepuppy-engine", "test")).toThrow("G4")
  expect(() => rules.checkEdge("codepuppy-platform", "codepuppy-settings", "test")).toThrow("G4")
  expect(() => rules.checkEdge("codepuppy-models", "rune", "test")).toThrow("G4")
  expect(() => rules.checkEdge("codepuppy-models", "reqwest", "test")).toThrow("G4")
  expect(() => rules.checkEdge("codepuppy-contracts", "tokio", "test")).toThrow("G4")
  expect(() => rules.checkEdge("codepuppy-contracts", "rusqlite", "test")).toThrow("G4")

  // Multi-version lockfile disambiguation: bridge 1.0.0 (UI) is clean while bridge 2.0.0 (engine) pulls opencode-kit.
  const multiVersionCleanUi = declarations()
  multiVersionCleanUi.set("crates/codepuppy-engine/Cargo.toml", '[package]\nname="codepuppy-engine"')
  multiVersionCleanUi.set(
    "Cargo.lock",
    cleanLockfile().replace(
      'dependencies = ["rune 0.1.0"]',
      'dependencies = ["rune 0.1.0", "bridge 1.0.0"]',
    ) +
      '\n[[package]]\nname = "codepuppy-engine"\nversion = "0.1.0"\ndependencies = ["bridge 2.0.0"]' +
      '\n[[package]]\nname = "bridge"\nversion = "1.0.0"' +
      '\n[[package]]\nname = "bridge"\nversion = "2.0.0"\ndependencies = ["opencode-kit 0.1.0"]' +
      '\n[[package]]\nname = "opencode-kit"\nversion = "0.1.0"\n',
  )
  expect(() => checkManifests(multiVersionCleanUi, rules)).not.toThrow()

  const missingLockMember = declarations()
  missingLockMember.set("Cargo.lock", '[[package]]\nname = "serde"\nversion = "1.0.0"\n')
  expect(() => checkManifests(missingLockMember, rules)).toThrow("G4 Cargo.lock missing declared workspace package")

  const poisonedUiLock = declarations()
  poisonedUiLock.set(
    "Cargo.lock",
    cleanLockfile().replace(
      '[[package]]\nname = "rune"\nversion = "0.1.0"\n' + runeLockSource(architecture.pins.rune),
      '[[package]]\nname = "rune"\nversion = "0.1.0"\ndependencies = ["opencode-kit 0.1.0"]\n' +
        runeLockSource(architecture.pins.rune) +
        '\n[[package]]\nname = "opencode-kit"\nversion = "0.1.0"',
    ),
  )
  expect(() => checkManifests(poisonedUiLock, rules)).toThrow("G4 D2 Cargo.lock")

  const poisonedContractLock = declarations()
  poisonedContractLock.set(
    "Cargo.lock",
    cleanLockfile().replace(
      '[[package]]\nname = "serde"\nversion = "1.0.0"',
      '[[package]]\nname = "serde"\nversion = "1.0.0"\ndependencies = ["rusqlite 0.32.0"]\n[[package]]\nname = "rusqlite"\nversion = "0.32.0"',
    ),
  )
  expect(() => checkManifests(poisonedContractLock, rules)).toThrow("G4 D1 Cargo.lock")
})

test("G4 R5 & E6: paths through a `use ... as` alias are judged by the path the alias names", () => {
  for (const snippet of [
    'use std as system;\nfn f() { let _ = system::fs::read("a"); }',
    'use std::{fs as f};\nfn g() { let _ = f::read("a"); }',
    'use std as system;\nuse system::fs as files;\nfn h() { let _ = files::read("a"); }',
    'use std::process as proc;\nfn k() { let _ = proc::Command::new("a"); }',
  ]) {
    const aliased = declarations()
    aliased.set("features/settings/src/lib.rs", snippet)
    expect(() => checkManifests(aliased, rules), snippet).toThrow("G4 R5")
  }
  for (const snippet of [
    'use std::env as e;\npub fn f() -> bool { e::var("HOME").is_ok() }',
    "use std::time::SystemTime as Wall;\npub fn g() { let _ = Wall::now(); }",
  ]) {
    const aliased = declarations()
    aliased.set("crates/codepuppy-models/src/lib.rs", snippet)
    expect(() => checkManifests(aliased, rules), snippet).toThrow("G4 E6")
  }
  // `use<..>` in a return type captures parameters; it is no import and hides none that follows.
  const captures = declarations()
  const capturing = "pub fn job(&self) -> impl FnOnce() -> u8 + Send + use<> {\n    || 1\n}\n"
  captures.set("features/settings/src/lib.rs", capturing)
  expect(() => checkManifests(captures, rules)).not.toThrow()
  captures.set("features/settings/src/lib.rs", capturing + 'use std::fs as f;\nfn g() { let _ = f::read("a"); }')
  expect(() => checkManifests(captures, rules)).toThrow("G4 R5")
  // An alias of an allowed path stays allowed, and `as _` binds nothing.
  const harmless = declarations()
  harmless.set(
    "features/settings/src/lib.rs",
    "use std::collections::BTreeMap as Map;\nuse std::fmt::Write as _;\npub fn f() -> Map<u8, u8> { Map::new() }",
  )
  expect(() => checkManifests(harmless, rules)).not.toThrow()
})

test("G4 R5, E5 & E6: lexer handles nested comments, field #[cfg(test)], grouped imports, nested cfg, app layer and unsafe{}", () => {
  // Nested block comment containing unwrap() and std::fs must not false-positive.
  const nestedComment = declarations()
  nestedComment.set(
    "crates/codepuppy-models/src/lib.rs",
    "/* outer /* inner std::fs::read(\"a\").unwrap() */ still comment .unwrap() */\npub fn clean() -> u8 { 1 }",
  )
  expect(() => checkManifests(nestedComment, rules)).not.toThrow()

  // Struct field #[cfg(test)] must NOT swallow subsequent production unwrap().
  const fieldCfgTest = declarations()
  fieldCfgTest.set(
    "crates/codepuppy-models/src/lib.rs",
    "pub struct S { #[cfg(test)] pub probe: u8, pub live: u8 }\npub fn leak(x: Option<u8>) -> u8 { x.unwrap() }",
  )
  expect(() => checkManifests(fieldCfgTest, rules)).toThrow("G4 R5")

  // Application layer (apps/desktop) direct IO and unwrap() must also be rejected.
  const appIo = declarations()
  appIo.set("apps/desktop/src/main.rs", 'fn main() { let _ = std::fs::read("a"); }')
  expect(() => checkManifests(appIo, rules)).toThrow("G4 R5")

  const appUnwrap = declarations()
  appUnwrap.set("apps/desktop/src/main.rs", "fn main() { let _ = Some(1u8).unwrap(); }")
  expect(() => checkManifests(appUnwrap, rules)).toThrow("G4 R5")

  // Nested grouped use tree `use std::{collections::{BTreeMap}, fs}` must be rejected.
  const nestedUseIo = declarations()
  nestedUseIo.set("crates/codepuppy-models/src/lib.rs", "use std::{collections::{BTreeMap}, fs};")
  expect(() => checkManifests(nestedUseIo, rules)).toThrow("G4 R5")

  // Nested `#[cfg(all(not(foo), target_os = "macos"))]` outside codepuppy-platform must be rejected.
  const nestedOsCfg = declarations()
  nestedOsCfg.set("crates/codepuppy-models/src/lib.rs", '#[cfg(all(not(feature = "x"), target_os = "macos"))]\npub fn f() {}')
  expect(() => checkManifests(nestedOsCfg, rules)).toThrow("G4 E5")

  // Whitespace-free `unsafe{*p}` must be rejected.
  const tightUnsafe = declarations()
  tightUnsafe.set("crates/codepuppy-models/src/lib.rs", "pub fn bad(p: *const u8) -> u8 { unsafe{*p} }")
  expect(() => checkManifests(tightUnsafe, rules)).toThrow("G4 R5")

  // Ambient clock & grouped std::env import in domain crate must be rejected.
  const ambientClock = declarations()
  ambientClock.set("crates/codepuppy-models/src/lib.rs", "pub fn ts() { let _ = std::time::SystemTime::now(); }")
  expect(() => checkManifests(ambientClock, rules)).toThrow("G4 E6")

  const groupedEnv = declarations()
  groupedEnv.set("crates/codepuppy-models/src/lib.rs", "use std::env::{consts, var};")
  expect(() => checkManifests(groupedEnv, rules)).toThrow("G4 E6")
})

test("G4: unregistered Cargo manifests outside allowed workspaces and layer/adapter cycles are rejected", () => {
  // Upstream manifests now pass only with the exact package the pinned tree declares at that path (ADR-061).
  expect(() =>
    checkRepoManifestLocations(
      [
        { file: "packages/process-daemon/Cargo.toml", raw: '[package]\nname="opencode-pty"' },
        { file: "packages/desktop/Cargo.toml", raw: '[workspace]\nmembers=["apps/*"]' },
      ],
      architecture.workspace,
      rules.layers,
      manifestSources,
    ),
  ).not.toThrow()

  expect(() =>
    checkRepoManifestLocations(
      [{ file: "rogue-rust/Cargo.toml", raw: '[package]\nname="innocent-helper"' }],
      architecture.workspace,
      rules.layers,
      manifestSources,
    ),
  ).toThrow("G4 unregistered Cargo manifest")

  expect(() =>
    checkRepoManifestLocations(
      [{ file: "packages/process-daemon/sub/Cargo.toml", raw: '[package]\nname="codepuppy-sneaky"' }],
      architecture.workspace,
      rules.layers,
      manifestSources,
    ),
  ).toThrow("G4 native package outside")

  expect(() => checkManifests(new Map([["src/lib.rs", ""]]), rules)).toThrow("G4")

  const layerCycle = structuredClone(architecture)
  layerCycle.allowed_layer_edges.adapter.push("application")
  expect(() => checkPolicy(layerCycle, catalog.contracts)).toThrow("G4 cycle")

  const adapterCycle = structuredClone(architecture)
  const adapterEdges: Record<string, string[]> = adapterCycle.allowed_adapter_edges
  adapterEdges["codepuppy-storage"]!.push("codepuppy-engine")
  expect(() => checkPolicy(adapterCycle, catalog.contracts)).toThrow("G4 cycle")
})

function crateDir(name: string) {
  const layer = rules.layers.get(name)
  if (layer === "application") return "apps/desktop"
  if (layer === "feature") return "features/" + name.replace(/^feature-/, "")
  return "crates/" + name
}

// Every legal internal edge the policy grants a crate, so the synthetic tree exercises the full DAG.
function legalDependencies(name: string) {
  const layer = rules.layers.get(name)
  if (layer === "application") return crates.filter(other => other !== name)
  if (layer === "contract") return []
  if (layer === "feature") return ["codepuppy-ui", "codepuppy-contracts"]
  if (layer === "adapter") {
    const adapters: Record<string, string[]> = architecture.allowed_adapter_edges
    const domains: Record<string, string[]> = architecture.adapter_domains
    return [...adapters[name]!, ...domains[name]!.map(domain => "codepuppy-" + domain), "codepuppy-contracts"]
  }
  return ["codepuppy-contracts"]
}

function completeWorkspace() {
  const files = new Map<string, string>()
  files.set(
    "Cargo.toml",
    '[workspace]\nresolver = "2"\nmembers = ["apps/*", "features/*", "crates/*"]\n[workspace.dependencies]\n' +
      crates.map(name => `${name} = { path = "${crateDir(name)}" }`).join("\n") +
      "\n",
  )
  const lock = ["version = 4"]
  for (const name of crates) {
    const deps = legalDependencies(name)
    const dir = crateDir(name)
    files.set(
      dir + "/Cargo.toml",
      `[package]\nname = "${name}"\nversion = "0.1.0"\nedition = "2024"\n\n[dependencies]\n` +
        deps.map(dep => `${dep} = { workspace = true }`).join("\n") +
        "\n",
    )
    const binary = rules.layers.get(name) === "application"
    files.set(
      dir + (binary ? "/src/main.rs" : "/src/lib.rs"),
      binary ? "fn main() {}\n" : "pub fn ready() -> u8 {\n    1\n}\n",
    )
    lock.push(
      `[[package]]\nname = "${name}"\nversion = "0.1.0"` +
        (deps.length ? `\ndependencies = [\n${deps.map(dep => ` "${dep}",`).join("\n")}\n]` : ""),
    )
  }
  files.set("Cargo.lock", lock.join("\n\n") + "\n")
  return files
}

type Tree = Map<string, string>

function withoutCrate(tree: Tree, name: string) {
  const prefix = crateDir(name) + "/"
  return new Map([...tree].filter(([file]) => !file.startsWith(prefix)))
}

function appendSource(file: string, snippet: string) {
  return (tree: Tree) => new Map(tree).set(file, (tree.get(file) ?? "") + "\n" + snippet + "\n")
}

// Inserts under the existing [dependencies] header so real manifests stay valid TOML.
function addDependency(file: string, line: string) {
  const header = /^\[dependencies\][ \t]*(?:#.*)?$/m
  return (tree: Tree) => {
    const raw = tree.get(file) ?? ""
    const next = header.test(raw)
      ? raw.replace(header, found => found + "\n" + line)
      : raw + "\n[dependencies]\n" + line + "\n"
    return new Map(tree).set(file, next)
  }
}

// One intentional violation per category; each must fail closed with its own gate code at its own location.
const mutations: Array<{ name: string; expected: string; apply: (tree: Tree) => Tree }> = [
  {
    name: "G1 hardcoded controlled path in a feature",
    expected: "G1 features/settings/src/lib.rs",
    apply: appendSource("features/settings/src/lib.rs", 'pub const MUTATION_PATH: &str = "settings.json";'),
  },
  {
    name: "G2 E4 upstream brand literal in UI",
    expected: "G2 E4 crates/codepuppy-ui/src/lib.rs",
    apply: appendSource("crates/codepuppy-ui/src/lib.rs", 'pub const MUTATION_COPY: &str = "OpenCode Zen";'),
  },
  {
    name: "G3 R1 untyped serde_json::Value in contracts",
    expected: "G3 R1 crates/codepuppy-contracts/src/lib.rs",
    apply: appendSource(
      "crates/codepuppy-contracts/src/lib.rs",
      "pub struct MutationHole { pub payload: serde_json::Value }",
    ),
  },
  {
    name: "G3 E3 unredacted secret field in a domain",
    expected: "G3 E3 crates/codepuppy-models/src/lib.rs",
    apply: appendSource("crates/codepuppy-models/src/lib.rs", "pub struct MutationLeak { pub api_key: String }"),
  },
  {
    name: "G4 illegal feature -> adapter edge",
    expected: "G4 features/settings/Cargo.toml dependencies.mutation_storage: feature-settings -> codepuppy-storage",
    apply: addDependency(
      "features/settings/Cargo.toml",
      'mutation_storage = { package = "codepuppy-storage", path = "../../crates/codepuppy-storage" }',
    ),
  },
  {
    name: "G4 E5 OS-conditional compilation outside codepuppy-platform",
    expected: "G4 E5 crates/codepuppy-models/src/lib.rs",
    apply: appendSource(
      "crates/codepuppy-models/src/lib.rs",
      '#[cfg(target_os = "macos")]\npub fn mutation_macos_only() {}',
    ),
  },
  {
    name: "G4 R5 direct std::fs IO in the application",
    expected: "G4 R5 apps/desktop/src/main.rs: direct std::fs IO",
    apply: appendSource(
      "apps/desktop/src/main.rs",
      "fn mutation_read(path: &str) {\n    let _ = std::fs::read(path);\n}",
    ),
  },
  {
    name: "G4 R5 production unwrap in the application",
    expected: "G4 R5 apps/desktop/src/main.rs: .unwrap()",
    apply: appendSource(
      "apps/desktop/src/main.rs",
      "fn mutation_unwrap(value: Option<u8>) -> u8 {\n    value.unwrap()\n}",
    ),
  },
  {
    name: "G4 E6 ambient clock in a domain",
    expected: "G4 E6 crates/codepuppy-models/src/lib.rs",
    apply: appendSource(
      "crates/codepuppy-models/src/lib.rs",
      "pub fn mutation_clock() {\n    let _ = std::time::SystemTime::now();\n}",
    ),
  },
  {
    name: "G4 incomplete workspace",
    expected: "G4 incomplete workspace: missing codepuppy-preview",
    apply: tree => withoutCrate(tree, "codepuppy-preview"),
  },
  {
    name: "G4 crate manifest without its entry source",
    expected: "G4 missing crate entry source crates/codepuppy-models/src/lib.rs",
    apply: tree => {
      const next = new Map(tree)
      next.delete("crates/codepuppy-models/src/lib.rs")
      return next
    },
  },
  {
    name: "G4 E5 Cargo.lock Rune package off the pinned rev",
    expected: "G4 E5 Cargo.lock: Rune package rune-drift drifted from pinned git/rev",
    apply: tree =>
      new Map(tree).set(
        "Cargo.lock",
        (tree.get("Cargo.lock") ?? "") +
          '\n[[package]]\nname = "rune-drift"\nversion = "0.0.1"\n' +
          runeLockSource("0000000000000000000000000000000000000000") +
          "\n",
      ),
  },
  {
    name: "G4 HC-03 engine-only library reached transitively through a domain",
    expected:
      "G4 HC-03 Cargo.lock: application member codepuppy-desktop transitively links engine-only opencode-ai via " +
      "codepuppy-desktop -> codepuppy-settings -> engine-bridge -> opencode-ai",
    apply: tree => {
      const raw = tree.get("Cargo.lock") ?? ""
      const entry = /(name = "codepuppy-settings"\nversion = "[^"]+"\ndependencies = \[\n)/
      expect(entry.test(raw)).toBe(true)
      return new Map(tree).set(
        "Cargo.lock",
        raw.replace(entry, '$1 "engine-bridge",\n') + engineBridgeLock,
      )
    },
  },
]

const engineBridgeLock =
  '\n[[package]]\nname = "engine-bridge"\nversion = "0.1.0"\ndependencies = ["opencode-ai"]\n' +
  '\n[[package]]\nname = "opencode-ai"\nversion = "0.1.0"\n'

function proveGate(tree: Tree) {
  expect(() => checkManifests(tree, rules, { requireCompleteWorkspace: true })).not.toThrow()
  expect(mutations.length).toBe(13)
  for (const mutation of mutations) {
    const mutated = mutation.apply(tree)
    expect(() => checkManifests(mutated, rules, { requireCompleteWorkspace: true }), mutation.name).toThrow(
      mutation.expected,
    )
  }
  for (const name of crates) {
    expect(() => checkManifests(withoutCrate(tree, name), rules, { requireCompleteWorkspace: true }), name).toThrow(
      "G4 incomplete workspace: missing " + name,
    )
  }
}

test("G4: a complete 23-crate workspace passes and removing any one crate fails closed by name", () => {
  expect(crates.length).toBe(23)
  const full = completeWorkspace()
  expect(() => checkManifests(full, rules, { requireCompleteWorkspace: true })).not.toThrow()
  for (const name of crates) {
    expect(() => checkManifests(withoutCrate(full, name), rules, { requireCompleteWorkspace: true })).toThrow(
      "G4 incomplete workspace: missing " + name,
    )
  }
  // Completeness is opt-in: the partial synthetic trees above stay valid without it and fail with it.
  expect(() => checkManifests(declarations(), rules)).not.toThrow()
  expect(() => checkManifests(declarations(), rules, { requireCompleteWorkspace: true })).toThrow(
    "G4 incomplete workspace",
  )
})

test("G1–G4: every mutation category fails closed against the synthetic complete workspace", () => {
  proveGate(completeWorkspace())
})

test.if(existsSync(join(realWorkspaceRoot, "Cargo.toml")))(
  "G1–G4: the real codepuppy-desktop workspace passes and every mutation category fails closed against it",
  () => {
    const real = readWorkspaceSources(realWorkspaceRoot)
    expect(real.has("Cargo.lock")).toBe(true)
    proveGate(real)
  },
)

// ---------------------------------------------------------------------------------------------------------------
// Design §6.8: the 12 locked inputs and their cross-checks.

const baselineDir = join(repoRoot, "scripts/native-architecture/baseline")
const foundation: FoundationInputs = {
  moduleStandards,
  capabilityWiring,
  rustWorkspaces,
  runtime: {
    components: runtimeComponents,
    resources: runtimeResources,
    transitions: runtimeTransitions,
    benchmarks: runtimeBenchmarks,
  },
}

test("§6.8: all 12 architecture and runtime inputs are locked to one merged documentation commit", () => {
  expect(snapshotNames.length).toBe(12)
  expect(Object.keys(lock.files).sort()).toEqual([...snapshotNames].sort())
  expect(lock.commit).toBe("ff38dc1fc6522ce55f7b7ca92970d294ba9e7921")
  expect(verifySnapshot()).toBe(lock.commit)
  for (const name of ["module-standards.json", "capability-wiring.json", "rust-workspaces.json", "runtime-resources.json"]) {
    const copy = mkdtempSync(join(tmpdir(), "native-baseline-"))
    cpSync(baselineDir, copy, { recursive: true })
    expect(verifySnapshot(copy)).toBe(lock.commit)
    writeFileSync(join(copy, name), readFileSync(join(copy, name), "utf8") + " ")
    expect(() => verifySnapshot(copy), name).toThrow("Refresh the locked snapshot instead of editing " + name)
  }
})

test("§6.8: module standards, capability wiring, Rust workspace classes and runtime owners agree with architecture.json", () => {
  expect(() => checkFoundation(architecture, foundation)).not.toThrow()
  const cases: Array<[string, (inputs: FoundationInputs) => void]> = [
    ["G4 desktop policy drift", inputs => { inputs.rustWorkspaces.classes.desktop.engineOnlyClosureRoots = "ui-feature-contract" }],
    ["G4 desktop policy drift", inputs => { inputs.rustWorkspaces.classes.desktop.dependencyRules.pop() }],
    ["G4 invalid engine-native candidate", inputs => {
      inputs.rustWorkspaces.classes.engineNative.candidateManifest = "packages/elsewhere/Cargo.toml"
    }],
    ["G4 invalid engine-native candidate", inputs => { inputs.rustWorkspaces.classes.engineNative.desktopLink = true }],
    ["G4 unverified upstream reference", inputs => { inputs.rustWorkspaces.classes.upstream.inventoryFrom = "hand-list" }],
    ["G5 port Ports::commit_document provider codepuppy-platform may not serve codepuppy-settings", inputs => {
      inputs.moduleStandards.portTargets.find(item => item.symbol === "Ports::commit_document")!.provider = "codepuppy-platform"
    }],
    ["G5 port AccountGateway consumer is not a domain: feature-account", inputs => {
      inputs.moduleStandards.portTargets[0]!.consumer = "feature-account"
    }],
    ["G5 duplicate port target AccountGateway", inputs => {
      inputs.moduleStandards.portTargets.push({ ...inputs.moduleStandards.portTargets[0]! })
    }],
    ["G5 unused port target", inputs => {
      inputs.moduleStandards.portTargets.push({ symbol: "OrphanPort", consumer: "codepuppy-settings", provider: "codepuppy-storage" })
    }],
    ["G5 wiring coverage", inputs => {
      inputs.capabilityWiring.capabilities = inputs.capabilityWiring.capabilities.filter(item => item.id !== "settings.save")
    }],
    ["G5 runtime component owner/resource settings", inputs => { inputs.runtime.components.components.settings.writer = "nobody" }],
    ["G5 invalid draft input benchmarks", inputs => { inputs.runtime.benchmarks.version = 2 }],
  ]
  for (const [expected, mutate] of cases) {
    const copy = structuredClone(foundation)
    mutate(copy)
    expect(() => checkFoundation(architecture, copy), expected).toThrow(expected)
  }
})

// ---------------------------------------------------------------------------------------------------------------
// HC-03 / ADR-061: upstream manifest classification and the engine-only closure.

const pinned = "anomalyco/opencode@" + architecture.pins.opencode
const verifyInventory = (candidate: UpstreamInventory) => () =>
  verifyUpstreamInventory(candidate, rustWorkspaces, architecture.pins, repoRoot)

test("ADR-061: the committed upstream inventory follows pins.opencode and fails closed on drift", () => {
  expect(inventory.revision).toBe(architecture.pins.opencode)
  expect(inventory.candidateRoots).toEqual(rustWorkspaces.classes.upstream.candidateRoots)
  expect(inventory.manifests.length).toBe(109)
  expect(verifyInventory(inventory)()).toEqual({ crossVerified: hasCommit(repoRoot, architecture.pins.opencode) })
  expect(verifyInventory({ ...inventory, revision: "0".repeat(40) })).toThrow("G4 upstream inventory was generated from")
  expect(verifyInventory({ ...inventory, candidateRoots: inventory.candidateRoots.slice(0, 2) })).toThrow(
    "G4 upstream inventory candidate roots drifted",
  )
  expect(
    verifyInventory({ ...inventory, manifests: [...inventory.manifests, { path: "rogue/Cargo.toml", package: "rogue", blob: "0".repeat(40) }] }),
  ).toThrow("G4 upstream inventory path outside candidate roots rogue/Cargo.toml")
})

test.if(hasCommit(repoRoot, architecture.pins.opencode))(
  "ADR-061: a hand-edited inventory entry differs from the pinned git tree and fails closed",
  () => {
    for (const edit of [
      (copy: UpstreamInventory) => { copy.manifests[1]!.package = "opencode-ai-renamed" },
      (copy: UpstreamInventory) => { copy.manifests.pop() },
      (copy: UpstreamInventory) => { copy.manifests[0]!.blob = "0".repeat(40) },
    ]) {
      const copy = structuredClone(inventory)
      edit(copy)
      expect(verifyInventory(copy)).toThrow("differs from the pinned git tree")
    }
  },
)

function upstreamManifest(entry: UpstreamInventory["manifests"][number]) {
  return { file: entry.path, raw: entry.package ? `[package]\nname = "${entry.package}"\nversion = "0.0.0"` : "[workspace]\nmembers = []" }
}

function classify(entries: Array<{ file: string; raw: string }>, workspaces = rustWorkspaces) {
  return () => checkRepoManifestLocations(entries, architecture.workspace, rules.layers, { inventory, rustWorkspaces: workspaces })
}

const pkg = (file: string, name: string) => [{ file, raw: `[package]\nname = "${name}"\nversion = "0.0.0"` }]

// One or more fixtures per rust-workspaces.json negative case; each names the manifest and the package.
const manifestNegatives: Record<string, Array<[Array<{ file: string; raw: string }>, string]>> = {
  "unknown-manifest": [
    [pkg("rogue-rust/Cargo.toml", "innocent-helper"),
      "G4 unregistered Cargo manifest outside codepuppy-desktop: rogue-rust/Cargo.toml (package innocent-helper) is not in the pinned upstream inventory " + pinned],
    // A candidate-root prefix is no longer enough: the exact path must be in the pinned tree.
    [pkg("packages/ai-rs/crates/opencode-ai-extra/Cargo.toml", "opencode-ai-extra"),
      "G4 unregistered Cargo manifest outside codepuppy-desktop: packages/ai-rs/crates/opencode-ai-extra/Cargo.toml (package opencode-ai-extra)"],
    [[{ file: "packages/process-daemon/vendor/Cargo.toml", raw: "[workspace]\nmembers = []" }],
      "G4 unregistered Cargo manifest outside codepuppy-desktop: packages/process-daemon/vendor/Cargo.toml (virtual workspace)"],
  ],
  "upstream-impersonation": [
    [pkg("packages/process-daemon/Cargo.toml", "process-daemon"),
      "G4 upstream impersonation: packages/process-daemon/Cargo.toml (package process-daemon) but pinned " + pinned + " declares package opencode-pty there"],
    [pkg("packages/desktop/Cargo.toml", "opencode-desktop"),
      "G4 upstream impersonation: packages/desktop/Cargo.toml (package opencode-desktop) but pinned " + pinned + " declares a virtual workspace there"],
    [pkg("packages/sneaky/Cargo.toml", "opencode-ai"),
      "G4 upstream impersonation: packages/sneaky/Cargo.toml (package opencode-ai) reuses an upstream package name that pinned " + pinned + " places at packages/ai-rs/crates/opencode-ai/Cargo.toml"],
  ],
  "escaped-desktop-member": [
    [pkg("tools/settings/Cargo.toml", "feature-settings"),
      "G4 native package outside codepuppy-desktop: tools/settings/Cargo.toml (package feature-settings) is an escaped desktop member"],
    [pkg("packages/desktop/crates/codepuppy-storage/Cargo.toml", "codepuppy-storage"),
      "G4 native package outside codepuppy-desktop: packages/desktop/crates/codepuppy-storage/Cargo.toml (package codepuppy-storage)"],
  ],
  "native-name-wrong-path": [
    [pkg("crates/codepuppy-engine-native/Cargo.toml", "codepuppy-engine-native"),
      "G4 engine-native candidate crates/codepuppy-engine-native/Cargo.toml (package codepuppy-engine-native) is not registered"],
  ],
  "unregistered-loader": [
    [pkg("packages/codepuppy-engine-native/Cargo.toml", "codepuppy-engine-native"),
      "G4 engine-native candidate packages/codepuppy-engine-native/Cargo.toml (package codepuppy-engine-native) is not registered: rust-workspaces.json engineNative.registered=false"],
    [pkg("packages/codepuppy-engine-native/Cargo.toml", "engine-loader"),
      "G4 engine-native candidate packages/codepuppy-engine-native/Cargo.toml (package engine-loader) is not registered"],
  ],
}

test("HC-03 / ADR-061: pinned upstream manifests pass; unknown, impersonated, escaped and engine-native manifests fail by name", () => {
  expect(classify(inventory.manifests.map(upstreamManifest))).not.toThrow()
  for (const [name, fixtures] of Object.entries(manifestNegatives)) {
    for (const [entries, expected] of fixtures) expect(classify(entries), name).toThrow(expected)
  }
  // Registration alone is not an exemption: the pair must match and the loader/ownership checks must exist.
  const registered = structuredClone(rustWorkspaces)
  registered.classes.engineNative.registered = true
  expect(classify(pkg("packages/codepuppy-engine-native/Cargo.toml", "codepuppy-engine-native"), registered)).toThrow(
    "registration also requires the managed-engine loader and north-star-guard self-ownership checks",
  )
  expect(classify(pkg("crates/codepuppy-engine-native/Cargo.toml", "codepuppy-engine-native"), registered)).toThrow(
    "does not match the registered pair codepuppy-engine-native @ packages/codepuppy-engine-native/Cargo.toml",
  )
})

// A tree with one desktop member whose lockfile may reach opencode-ai through an intermediate crate.
function singleMemberTree(name: string, lockDeps: string[], extraLock = engineBridgeLock) {
  const dir = crateDir(name)
  const binary = rules.layers.get(name) === "application"
  return new Map([
    ["Cargo.toml", '[workspace]\nmembers = ["apps/*", "features/*", "crates/*"]\n'],
    [dir + "/Cargo.toml", `[package]\nname = "${name}"\nversion = "0.1.0"\n`],
    [dir + (binary ? "/src/main.rs" : "/src/lib.rs"), binary ? "fn main() {}\n" : "pub fn ready() -> u8 {\n    1\n}\n"],
    ["Cargo.lock", `version = 4\n\n[[package]]\nname = "${name}"\nversion = "0.1.0"\ndependencies = [${lockDeps.map(dep => `"${dep}"`).join(", ")}]\n` + extraLock],
  ])
}

test("HC-03: engine-only libraries are rejected in the resolved closure of every one of the 23 desktop members", () => {
  for (const name of crates) {
    const layer = rules.layers.get(name)!
    expect(() => checkManifests(singleMemberTree(name, []), rules), name).not.toThrow()
    const expected = layer === "ui" || layer === "feature"
      ? "G4 D2 Cargo.lock: " + name + " transitively depends on opencode-ai"
      : layer === "contract"
        ? "G4 D1 Cargo.lock: codepuppy-contracts transitively depends on opencode-ai"
        : `G4 HC-03 Cargo.lock: ${layer} member ${name} transitively links engine-only opencode-ai via ${name} -> engine-bridge -> opencode-ai`
    expect(() => checkManifests(singleMemberTree(name, ["engine-bridge"]), rules), name).toThrow(expected)
  }
  // desktop-model-dispatch: the application may not link the model SDK, directly or transitively.
  expect(() => checkManifests(singleMemberTree("codepuppy-desktop", ["opencode-ai"]), rules)).toThrow(
    "G4 HC-03 Cargo.lock: application member codepuppy-desktop transitively links engine-only opencode-ai via codepuppy-desktop -> opencode-ai",
  )
  // Only engine_process_only is global: the engine adapter may still reach opencode-kit.
  expect(() =>
    checkManifests(singleMemberTree("codepuppy-engine", ["opencode-kit"], '\n[[package]]\nname = "opencode-kit"\nversion = "0.1.0"\n'), rules),
  ).not.toThrow()
})

test("HC-03: every rust-workspaces.json negative case has a failing fixture", () => {
  const covered = new Set([...Object.keys(manifestNegatives), "transitive-engine-only-link", "desktop-model-dispatch"])
  expect([...covered].sort()).toEqual([...rustWorkspaces.negativeCases].sort())
})

// ---------------------------------------------------------------------------------------------------------------
// G5: public module APIs and responsibility boundaries.

// A complete workspace whose public surfaces follow module-standards.json.
function g5Workspace() {
  const files = completeWorkspace()
  for (const name of architecture.layers.domain) {
    const own = moduleStandards.portTargets.filter(item => item.consumer === name)
    const methods = own.filter(item => item.symbol.startsWith("Ports::")).map(item => `    fn ${item.symbol.slice(7)}(&self);`)
    const traits = own.filter(item => !item.symbol.includes("::")).map(item => `pub trait ${item.symbol}: Send + Sync {}`)
    files.set(crateDir(name) + "/src/lib.rs",
      ["pub struct Snapshot;", "pub enum Command {}", "pub enum DomainError {}", "pub trait Ports: Send + Sync {", ...methods, "}", ...traits, ""].join("\n"))
  }
  for (const name of architecture.layers.feature) {
    files.set(crateDir(name) + "/src/lib.rs", "use codepuppy_ui::Node;\n\npub struct ViewProps;\npub enum FeatureAction {}\npub fn view(_props: &ViewProps) -> Node {\n    Node\n}\n")
  }
  files.set("crates/codepuppy-ui/src/lib.rs", "pub struct Node;\n")
  // One store handle (private state), the plain records it returns and a free write function.
  files.set("crates/codepuppy-storage/src/lib.rs", [
    "pub mod packages_db;",
    "pub use packages_db::PackagesDb;",
    "pub fn write_durable(_bytes: &[u8]) {}",
    "",
  ].join("\n"))
  files.set("crates/codepuppy-storage/src/packages_db.rs", [
    "pub struct PackagesDb {\n    rows: u8,\n}",
    "impl PackagesDb {\n    pub fn open() -> Self {\n        Self { rows: 0 }\n    }\n}",
    "pub enum LedgerComponentKind {\n    Skill,\n}",
    "pub struct LedgerPackage {\n    pub name: String,\n    pub kinds: std::collections::BTreeMap<String, LedgerComponentKind>,\n}",
    "",
  ].join("\n"))
  files.set("apps/desktop/src/lib.rs", "pub mod application;\npub mod bindings;\npub mod composition;\n")
  // One switch of the settings that a page shows by, from the host's committed copy to the page.
  files.set("crates/codepuppy-contracts/src/lib.rs", "pub mod models;\npub mod settings;\n")
  files.set("crates/codepuppy-contracts/src/models.rs", "pub enum PreflightBlockReason {\n    NotReady,\n    ByokNotRegistered,\n}\n")
  files.set("crates/codepuppy-contracts/src/settings.rs", [
    "pub struct GeneralSettings {\n    pub show_reasoning_summaries: bool,\n    pub open_files_with: String,\n}",
    "pub struct CodePuppySettings {\n    pub general: GeneralSettings,\n}",
    "pub enum SettingsWriteError {\n    RevisionConflict,\n    WriteFailed,\n}",
    "",
  ].join("\n"))
  files.set("features/conversation/src/lib.rs", files.get("features/conversation/src/lib.rs")!
    .replace("pub struct ViewProps;", "pub struct ViewProps {\n    pub show_reasoning_summaries: bool,\n}"))
  files.set("apps/desktop/src/application/mod.rs", "pub mod conversation;\n\npub fn run() {}\n")
  files.set("apps/desktop/src/application/conversation.rs", [
    "use codepuppy_contracts::models::PreflightBlockReason;\nuse codepuppy_contracts::settings::{CodePuppySettings, SettingsWriteError};",
    "use crate::bindings::conversation as conversation_binding;",
    "impl Host {",
    "    fn page(&self) -> feature_conversation::ViewProps {",
    "        let ui = ui_value(&self.settings.shared_snapshot());",
    "        let show_reasoning = ui.general.show_reasoning_summaries;",
    "        conversation_binding::props(self.session, show_reasoning)",
    "    }",
    "    fn blocked(&mut self, stopped: Option<PreflightBlockReason>) -> bool {",
    "        if stopped == Some(PreflightBlockReason::ByokNotRegistered) {\n            self.register();\n        }",
    "        matches!(stopped, Some(PreflightBlockReason::NotReady))",
    "    }",
    "}",
    "",
  ].join("\n"))
  files.set("apps/desktop/src/composition/mod.rs", "use codepuppy_storage::PackagesDb;\n\npub fn compose() -> PackagesDb {\n    PackagesDb::open()\n}\n")
  files.set("apps/desktop/src/bindings.rs", "pub mod account;\npub mod conversation;\n")
  files.set("apps/desktop/src/bindings/conversation.rs", [
    "use feature_conversation::ViewProps;",
    "pub fn props(session: &Session, show_reasoning: bool) -> ViewProps {",
    "    let mut props = ViewProps::new(session);",
    "    props.show_reasoning_summaries = show_reasoning;",
    "    props",
    "}",
    "",
  ].join("\n"))
  files.set("apps/desktop/src/bindings/account.rs", "pub fn route() -> u8 {\n    1\n}\n")
  return files
}

function edit(file: string, from: string, to: string) {
  return (tree: Tree) => {
    const raw = tree.get(file) ?? ""
    expect(raw.includes(from), file + " contains " + from).toBe(true)
    return new Map(tree).set(file, raw.replace(from, to))
  }
}

const g5Mutations: Array<{ name: string; expected: string | RegExp; apply: (tree: Tree) => Tree }> = [
  {
    name: "domain without Ports",
    expected: "G5 crates/codepuppy-cloud/src/lib.rs:1: domain codepuppy-cloud must export core role Ports as a trait",
    apply: edit("crates/codepuppy-cloud/src/lib.rs", "pub trait Ports: Send + Sync {\n}", ""),
  },
  {
    name: "domain importing another domain through an alias",
    expected: /G5 crates\/codepuppy-settings\/src\/lib\.rs:\d+: domain codepuppy-settings imports domain codepuppy-models \(codepuppy_models\)/,
    apply: appendSource("crates/codepuppy-settings/src/lib.rs", "use codepuppy_models as models;\npub fn peek(_: &models::Snapshot) {}"),
  },
  {
    name: "competing port trait in the bindings",
    expected: /G5 apps\/desktop\/src\/bindings\/account\.rs:\d+: codepuppy-desktop defines competing trait AccountGateway for port AccountGateway; the port belongs to codepuppy-account/,
    apply: appendSource("apps/desktop/src/bindings/account.rs", "pub trait AccountGateway: Send + Sync {}"),
  },
  {
    name: "competing method-form port in the bindings",
    expected: /codepuppy-desktop defines competing trait LocalSettingsStore for port Ports::commit_document/,
    apply: appendSource("apps/desktop/src/bindings/account.rs", "pub trait LocalSettingsStore {\n    fn commit_document(&self);\n}"),
  },
  {
    name: "competing method-form port in the application",
    expected: /G5 apps\/desktop\/src\/application\/mod\.rs:\d+: codepuppy-desktop defines competing trait SettingsSink for port Ports::commit_document; the port belongs to codepuppy-settings/,
    apply: appendSource("apps/desktop/src/application/mod.rs", "pub trait SettingsSink {\n    fn commit_document(&self, bytes: &[u8]);\n}"),
  },
  {
    name: "competing method-form port in another domain",
    expected: /codepuppy-models defines competing trait PolicyWriter for port Ports::persist_policy/,
    apply: appendSource("crates/codepuppy-models/src/lib.rs", "trait PolicyWriter {\n    fn persist_policy(&self);\n}"),
  },
  {
    name: "competing method-form port in an adapter",
    expected: /codepuppy-storage defines competing trait LedgerStore for port Ports::commit_enabled/,
    apply: appendSource("crates/codepuppy-storage/src/lib.rs", "pub trait LedgerStore {\n    fn commit_enabled(&self);\n}"),
  },
  {
    name: "store handle named in the bindings",
    expected: /G5 apps\/desktop\/src\/bindings\/account\.rs:\d+: binding references codepuppy_storage::packages_db::PackagesDb/,
    apply: appendSource("apps/desktop/src/bindings/account.rs", "pub fn count(_db: &codepuppy_storage::PackagesDb) {}"),
  },
  {
    name: "store handle reached through a renamed composition re-export",
    expected: /G5 apps\/desktop\/src\/bindings\/account\.rs:\d+: binding references codepuppy_storage::packages_db::PackagesDb/,
    apply: tree => appendSource("apps/desktop/src/bindings/account.rs", "use crate::composition::Ledger;\npub fn count(_db: &Ledger) {}")(
      appendSource("apps/desktop/src/composition/mod.rs", "pub use codepuppy_storage::PackagesDb as Ledger;")(tree)),
  },
  {
    name: "store handle reached through a storage glob import",
    expected: /binding references codepuppy_storage::packages_db::PackagesDb/,
    apply: appendSource("apps/desktop/src/bindings/account.rs", "use codepuppy_storage::*;\npub fn open() {\n    PackagesDb::open();\n}"),
  },
  {
    name: "storage write function called from the bindings",
    expected: /binding references codepuppy_storage::write_durable/,
    apply: appendSource("apps/desktop/src/bindings/account.rs", "use codepuppy_storage as store;\npub fn save() {\n    store::write_durable(b\"{}\");\n}"),
  },
  {
    name: "ledger port written from the bindings",
    expected: /G5 apps\/desktop\/src\/bindings\/account\.rs:\d+: binding calls write port Ports::commit_document/,
    apply: appendSource("apps/desktop/src/bindings/account.rs", "pub fn save(host: &crate::application::Host) {\n    host.ports.commit_document(b\"{}\");\n}"),
  },
  {
    name: "competing port trait in another domain's adapter",
    expected: /codepuppy-storage defines competing trait CredentialSealer for port CredentialSealer/,
    apply: appendSource("crates/codepuppy-storage/src/lib.rs", "pub trait CredentialSealer: Send + Sync {}"),
  },
  {
    name: "port moved out of its consumer",
    expected: "G5 crates/codepuppy-account/src/lib.rs:1: port AccountGateway must be a public trait defined by its consumer codepuppy-account",
    apply: edit("crates/codepuppy-account/src/lib.rs", "pub trait AccountGateway: Send + Sync {}", ""),
  },
  {
    name: "port kept private",
    expected: "port CredentialSealer must be a public trait defined by its consumer codepuppy-account",
    apply: edit("crates/codepuppy-account/src/lib.rs", "pub trait CredentialSealer", "trait CredentialSealer"),
  },
  {
    name: "method-form port without its method",
    expected: "port Ports::commit_document must be a public trait method defined by its consumer codepuppy-settings (found trait without commit_document)",
    apply: edit("crates/codepuppy-settings/src/lib.rs", "    fn commit_document(&self);\n", ""),
  },
  {
    name: "competing root view entry",
    expected: /G5 features\/workspace\/src\/lib\.rs:\d+: feature feature-workspace exposes competing view entry view_page/,
    apply: appendSource("features/workspace/src/lib.rs", "pub fn view_page(_props: &ViewProps) -> Node {\n    Node\n}"),
  },
  {
    name: "competing view entry re-exported from a private module",
    expected: "feature feature-models exposes competing view entry view_picker",
    apply: appendSource("features/models/src/lib.rs", "mod picker {\n    pub fn view_picker() -> u8 {\n        3\n    }\n}\npub use picker::view_picker;"),
  },
  {
    name: "competing view entry in a public submodule",
    expected: /G5 features\/models\/src\/picker\.rs:1: feature feature-models exposes competing view entry picker::view_picker/,
    apply: tree => appendSource("features/models/src/lib.rs", "pub mod picker;")(tree)
      .set("features/models/src/picker.rs", "pub fn view_picker(_open: bool) -> codepuppy_ui::Node {\n    codepuppy_ui::Node\n}\n"),
  },
  {
    name: "second page entry under another name in a public submodule",
    expected: "feature feature-models exposes competing view entry page::view;",
    apply: appendSource("features/models/src/lib.rs", "pub mod page {\n    pub fn view(_props: &super::ViewProps) -> codepuppy_ui::Node {\n        codepuppy_ui::Node\n    }\n}"),
  },
  ...[
    { name: "without ViewProps", to: "view() -> Node", found: "view ( ) - > Node" },
    { name: "with an extra argument", to: "view(_props: &ViewProps, _wide: bool) -> Node", found: "view ( _props : & ViewProps , _wide : bool ) - > Node" },
    { name: "taking ViewProps by value", to: "view(_props: ViewProps) -> Node", found: "view ( _props : ViewProps ) - > Node" },
    { name: "without a Node result", to: "view(_props: &ViewProps) -> Option<Node>", found: "view ( _props : & ViewProps ) - > Option < Node >" },
  ].map(({ name, to, found }) => ({
    name: "root view " + name,
    expected: "G5 features/account/src/lib.rs:5: feature feature-account must export view(&ViewProps) -> Node (found fn " + found + ")",
    apply: edit("features/account/src/lib.rs", "view(_props: &ViewProps) -> Node", to),
  })),
  {
    name: "feature without FeatureAction",
    expected: "G5 features/settings/src/lib.rs:1: feature feature-settings must export FeatureAction",
    apply: edit("features/settings/src/lib.rs", "pub enum FeatureAction {}\n", ""),
  },
  {
    name: "wave struct in the application",
    expected: /G5 apps\/desktop\/src\/lib\.rs:\d+: production identifier Wave3 organizes code by delivery wave/,
    apply: appendSource("apps/desktop/src/lib.rs", "struct Wave3 {\n    count: u8,\n}"),
  },
  {
    name: "wave field in the application",
    expected: "production identifier wave2 organizes code by delivery wave",
    apply: appendSource("apps/desktop/src/bindings/account.rs", "pub struct Host {\n    pub wave2: u8,\n}"),
  },
  {
    name: "wave module path in the application",
    expected: "G5 apps/desktop/src/wave1_host.rs: production module path carries a delivery wave name",
    apply: tree => appendSource("apps/desktop/src/lib.rs", "mod wave1_host;")(tree).set("apps/desktop/src/wave1_host.rs", "pub fn run() {}\n"),
  },
  // What a page shows by comes from the committed settings.
  ...[
    { name: "a literal in the call", from: "props(self.session, show_reasoning)", to: "props(self.session, false)", line: 8 },
    { name: "a literal in a local", from: "show_reasoning = ui.general.show_reasoning_summaries", to: "show_reasoning = true", line: 7 },
    { name: "a literal on one of two ways", from: "show_reasoning = ui.general.show_reasoning_summaries", to: "show_reasoning = if self.wide() { ui.general.show_reasoning_summaries } else { false }", line: 7 },
    { name: "the default settings", from: "ui = ui_value(&self.settings.shared_snapshot())", to: "ui = CodePuppySettings::default()", line: 7 },
  ].map(({ name, from, to, line }) => ({
    name: "shown preference from " + name,
    expected: `G5 apps/desktop/src/application/conversation.rs:${line}: show_reasoning_summaries of feature-conversation is a fixed value; it is the user's preference in UserSettingsV1`,
    apply: edit("apps/desktop/src/application/conversation.rs", from, to),
  })),
  {
    name: "shown preference from a value of the host's own",
    expected: "conversation.rs:7: show_reasoning_summaries of feature-conversation is not read from the committed settings",
    apply: edit("apps/desktop/src/application/conversation.rs", "= ui.general.show_reasoning_summaries", "= self.show_reasoning"),
  },
  {
    name: "shown preference from another switch",
    expected: "conversation.rs:7: show_reasoning_summaries of feature-conversation is not read from the committed settings",
    apply: edit("apps/desktop/src/application/conversation.rs", "= ui.general.show_reasoning_summaries", "= ui.general.auto_save"),
  },
  // A name says nothing: what counts is where its value comes from, and every value it is given before the read.
  ...[
    {
      name: "settings of the page's own under the usual name", line: 7, found: "a fixed value",
      from: "ui = ui_value(&self.settings.shared_snapshot());\n        let show_reasoning = ui.", to: "settings = CodePuppySettings::default();\n        let show_reasoning = settings.",
    },
    { name: "a draft called settings", line: 7, found: "not read from the committed settings", from: "&self.settings.shared_snapshot()", to: "&self.draft.settings" },
    {
      name: "a value replaced in a branch", line: 9, found: "a fixed value",
      from: "let show_reasoning = ui.general.show_reasoning_summaries;", to: "let mut show_reasoning = ui.general.show_reasoning_summaries;\n        if self.narrow() {\n            show_reasoning = false;\n        }",
    },
    {
      name: "a value replaced on the next round of a loop", line: 11, found: "a fixed value",
      from: "        conversation_binding::props(self.session, show_reasoning)\n",
      to: "        let mut show_reasoning = show_reasoning;\n        while self.drawing() {\n            conversation_binding::props(self.session, show_reasoning);\n            show_reasoning = false;\n        }\n",
    },
    {
      name: "a value given in the branches only", line: 11, found: "a fixed value",
      from: "let show_reasoning = ui.general.show_reasoning_summaries;", to: "let show_reasoning;\n        if self.wide() {\n            show_reasoning = ui.general.show_reasoning_summaries;\n        } else {\n            show_reasoning = true;\n        }",
    },
    {
      name: "a copy of the settings that was changed", line: 8, found: "a fixed value",
      from: "        let show_reasoning = ui.", to: "        ui.general.show_reasoning_summaries = false;\n        let show_reasoning = ui.",
    },
    {
      name: "a copy of the settings handed out to be changed", line: 8, found: "not read from the committed settings",
      from: "        let show_reasoning = ui.", to: "        self.adjust(&mut ui);\n        let show_reasoning = ui.",
    },
    {
      name: "a name a pattern binds again", line: 9, found: "not read from the committed settings",
      from: "        conversation_binding::props(self.session, show_reasoning)\n",
      to: "        if let Some(show_reasoning) = self.forced {\n            return conversation_binding::props(self.session, show_reasoning);\n        }\n        conversation_binding::props(self.session, show_reasoning)\n",
    },
  ].map(({ name, from, to, line, found }) => ({
    name: "shown preference from " + name,
    expected: `G5 apps/desktop/src/application/conversation.rs:${line}: show_reasoning_summaries of feature-conversation is ${found}`,
    apply: edit("apps/desktop/src/application/conversation.rs", from, to),
  })),
  {
    name: "shown preference replaced in the binding",
    expected: "G5 apps/desktop/src/bindings/conversation.rs:4: show_reasoning_summaries of feature-conversation is a fixed value",
    apply: edit("apps/desktop/src/bindings/conversation.rs", "    let mut props = ViewProps::new(session);\n", "    let mut props = ViewProps::new(session);\n    if session.is_new() { show_reasoning = false; }\n"),
  },
  {
    name: "shown preference fixed in the binding",
    expected: "G5 apps/desktop/src/bindings/conversation.rs:4: show_reasoning_summaries of feature-conversation is a fixed value",
    apply: edit("apps/desktop/src/bindings/conversation.rs", "= show_reasoning;", "= false;"),
  },
  {
    name: "shown preference left at the page's default",
    expected: "nothing sets show_reasoning_summaries of feature-conversation, so the user's preference in UserSettingsV1 has no effect",
    apply: edit("apps/desktop/src/bindings/conversation.rs", "    props.show_reasoning_summaries = show_reasoning;\n", ""),
  },
  {
    name: "a second caller with a literal",
    expected: /G5 apps\/desktop\/src\/application\/mod\.rs:\d+: show_reasoning_summaries of feature-conversation is a fixed value/,
    apply: appendSource("apps/desktop/src/application/mod.rs", "fn preview(session: &Session) -> feature_conversation::ViewProps {\n    crate::bindings::conversation::props(session, true)\n}"),
  },
  {
    name: "settings the check cannot read",
    expected: "the switches of CodePuppySettings cannot be read",
    apply: edit("crates/codepuppy-contracts/src/settings.rs", "pub struct CodePuppySettings", "pub struct Preferences"),
  },
  // The application reacts to a verdict and makes none.
  {
    name: "verdict made in the application",
    expected: /G5 apps\/desktop\/src\/application\/mod\.rs:\d+: the application makes the verdict PreflightBlockReason::ByokNotRegistered itself; codepuppy-models decides it/,
    apply: appendSource("apps/desktop/src/application/mod.rs", "use codepuppy_contracts::models::PreflightBlockReason as Reason;\nfn check(models: &[Model], model: &Model) -> Option<Reason> {\n    (!models.contains(model)).then_some(Reason::ByokNotRegistered)\n}"),
  },
  {
    name: "verdict made under a type alias",
    expected: /G5 apps\/desktop\/src\/application\/mod\.rs:\d+: the application makes the verdict PreflightBlockReason::NotReady itself; codepuppy-models decides it/,
    apply: appendSource("apps/desktop/src/application/mod.rs", "use codepuppy_contracts::models::PreflightBlockReason;\ntype Why = PreflightBlockReason;\nfn check(ready: bool) -> Option<Why> {\n    (!ready).then_some(Why::NotReady)\n}"),
  },
  {
    name: "verdict made under an alias of another module's alias",
    expected: /G5 apps\/desktop\/src\/application\/conversation\.rs:\d+: the application makes the verdict PreflightBlockReason::NotReady itself/,
    apply: tree => appendSource("apps/desktop/src/application/conversation.rs", "fn check(ready: bool) -> Option<PreflightBlockReason> {\n    type Short = super::Why;\n    (!ready).then_some(Short::NotReady)\n}")(
      appendSource("apps/desktop/src/application/mod.rs", "pub(super) type Why = codepuppy_contracts::models::PreflightBlockReason;")(tree)),
  },
  {
    name: "recovery table under a type alias",
    expected: /G5 apps\/desktop\/src\/application\/mod\.rs:\d+: the application decides what follows from PreflightBlockReason; that is codepuppy-models's recovery/,
    apply: appendSource("apps/desktop/src/application/mod.rs", "type Why = codepuppy_contracts::models::PreflightBlockReason;\nfn recover(reason: Why) -> u8 {\n    match reason {\n        Why::NotReady => 0,\n        Why::ByokNotRegistered => 1,\n    }\n}"),
  },
  {
    name: "recovery table in the application",
    expected: /G5 apps\/desktop\/src\/application\/mod\.rs:\d+: the application decides what follows from PreflightBlockReason; that is codepuppy-models's recovery/,
    apply: appendSource("apps/desktop/src/application/mod.rs", "use codepuppy_contracts::models::PreflightBlockReason;\nfn recover(reason: PreflightBlockReason) -> u8 {\n    match reason {\n        PreflightBlockReason::NotReady => 0,\n        PreflightBlockReason::ByokNotRegistered => 1,\n    }\n}"),
  },
  {
    name: "settings conflict decided in the application",
    expected: /the application makes the verdict SettingsWriteError::RevisionConflict itself; codepuppy-settings decides it/,
    apply: appendSource("apps/desktop/src/application/mod.rs", "use codepuppy_contracts::settings::SettingsWriteError;\nfn save(base: u8, current: u8) -> Result<(), SettingsWriteError> {\n    if base != current {\n        return Err(SettingsWriteError::RevisionConflict);\n    }\n    Ok(())\n}"),
  },
  // Neither does a binding, which only translates.
  {
    name: "verdict made in a binding",
    expected: /G5 apps\/desktop\/src\/bindings\/account\.rs:\d+: the binding makes the verdict PreflightBlockReason::NotReady itself; codepuppy-models decides it/,
    apply: appendSource("apps/desktop/src/bindings/account.rs", "use codepuppy_contracts::models::PreflightBlockReason;\npub fn blocked(known: Option<PreflightBlockReason>) -> PreflightBlockReason {\n    known.unwrap_or(PreflightBlockReason::NotReady)\n}"),
  },
  {
    name: "settings conflict decided in a binding",
    expected: /G5 apps\/desktop\/src\/bindings\/account\.rs:\d+: the binding makes the verdict SettingsWriteError::RevisionConflict itself; codepuppy-settings decides it/,
    apply: appendSource("apps/desktop/src/bindings/account.rs", "use codepuppy_contracts::settings::SettingsWriteError;\npub fn save(base: u8, current: u8) -> Result<(), SettingsWriteError> {\n    if base == current { Ok(()) } else { Err(SettingsWriteError::RevisionConflict) }\n}"),
  },
  {
    name: "recovery table in a binding",
    expected: /G5 apps\/desktop\/src\/bindings\/account\.rs:\d+: the binding decides what follows from PreflightBlockReason; that is codepuppy-models's recovery/,
    apply: appendSource("apps/desktop/src/bindings/account.rs", "use codepuppy_contracts::models::PreflightBlockReason;\npub fn page(reason: PreflightBlockReason) -> Option<u8> {\n    match reason {\n        PreflightBlockReason::NotReady => None,\n        PreflightBlockReason::ByokNotRegistered => Some(1),\n    }\n}"),
  },
  {
    name: "verdict made in a binding under the application's alias",
    expected: /G5 apps\/desktop\/src\/bindings\/account\.rs:\d+: the binding makes the verdict PreflightBlockReason::NotReady itself/,
    apply: tree => appendSource("apps/desktop/src/bindings/account.rs", "pub fn blocked() -> crate::application::Why {\n    crate::application::Why::NotReady\n}")(
      appendSource("apps/desktop/src/application/mod.rs", "pub type Why = codepuppy_contracts::models::PreflightBlockReason;")(tree)),
  },
]

/** Other ways to write the same, none of which is a violation. */
const g5Accepted: Array<{ name: string; from: string; to: string }> = [
  { name: "the snapshot in a local called settings", from: "ui = ui_value(&self.settings.shared_snapshot())", to: "settings = self.settings.shared_snapshot();\n        let ui = ui_value(&settings)" },
  { name: "the queue in a local", from: "&self.settings.shared_snapshot()", to: "&{\n            let queue = &self.settings;\n            queue.shared_snapshot()\n        }" },
  { name: "the snapshot the host gives out", from: "&self.settings.shared_snapshot()", to: "&self.settings_snapshot()" },
  {
    name: "both ways read the settings", from: "show_reasoning = ui.general.show_reasoning_summaries",
    to: "show_reasoning = if self.wide() { ui.general.show_reasoning_summaries } else { ui_value(&self.settings.shared_snapshot()).general.show_reasoning_summaries }",
  },
  { name: "a value given later, from the settings", from: "let show_reasoning = ui.", to: "let show_reasoning;\n        show_reasoning = ui." },
  { name: "another member of the copy is changed", from: "        let show_reasoning = ui.", to: "        ui.general.open_files_with = String::new();\n        let show_reasoning = ui." },
  { name: "another local of the same name", from: "        let show_reasoning = ui.general.show_reasoning_summaries;\n", to: "        {\n            let mut show_reasoning = true;\n            show_reasoning = false;\n        }\n        let show_reasoning = ui.general.show_reasoning_summaries;\n" },
  { name: "a reaction under a type alias", from: "        matches!(stopped, Some(PreflightBlockReason::NotReady))", to: "        type Why = PreflightBlockReason;\n        stopped == Some(Why::NotReady) || matches!(stopped, Some(Why::ByokNotRegistered))" },
]

test("G5: a workspace following module-standards.json passes and every violation category fails at its location", () => {
  const tree = g5Workspace()
  expect(() => checkManifests(tree, rules, { requireCompleteWorkspace: true })).not.toThrow()
  expect(checkG5(tree, rules, moduleStandards)).toEqual({ crates: 23 })
  for (const mutation of g5Mutations) {
    expect(() => checkG5(mutation.apply(tree), rules, moduleStandards), mutation.name).toThrow(mutation.expected)
  }
  for (const { name, from, to } of g5Accepted) {
    expect(() => checkG5(edit("apps/desktop/src/application/conversation.rs", from, to)(tree), rules, moduleStandards), name).not.toThrow()
  }
})

test("G5: application coordinates ports and cannot write files or open transports directly", () => {
  const unit = (code: string) => appendSource("apps/desktop/src/application/send.rs", code)(g5Workspace())
  for (const snippet of [
    'fn send() { std::fs::write("file", b"x"); }',
    'use std::fs as disk; fn send() { disk::write("file", b"x"); }',
    'use std::net::TcpStream; fn send() { TcpStream::connect("localhost"); }',
    'fn send() { reqwest::Client::new(); }',
    'fn send() { hyper::Client::new(); }',
    'fn send() { rusqlite::Connection::open("file"); }',
  ]) expect(() => checkG5(unit(snippet), rules, moduleStandards), snippet).toThrow("application bypasses an adapter")
  const ok = unit("fn send() { let windows = port.ids(); port.submit(windows); }\n#[cfg(test)] mod tests { fn seed() { std::fs::write(path, value); } }")
  expect(() => checkG5(ok, rules, moduleStandards)).not.toThrow()
})

test("G5: re-exported ports, private helpers, storage records, implementations and test-only wave names are not violations", () => {
  const tree = [
    edit("crates/codepuppy-account/src/lib.rs", "pub trait AccountGateway: Send + Sync {}",
      "mod gateway {\n    pub trait AccountGateway: Send + Sync {}\n}\npub use gateway::AccountGateway;"),
    appendSource("apps/desktop/src/bindings/account.rs",
      "use codepuppy_storage::packages_db::{self, LedgerComponentKind, LedgerPackage};\npub fn title(package: &LedgerPackage) -> &str {\n" +
        "    let _ = package.kinds.values().any(|kind| matches!(kind, LedgerComponentKind::Skill));\n    &package.name\n}\n" +
        "pub fn first(rows: &[packages_db::LedgerPackage]) -> Option<&packages_db::LedgerPackage> {\n    rows.first()\n}"),
    appendSource("features/workspace/src/lib.rs", "pub struct Anchor;\nimpl Anchor {\n    pub fn viewport_start(&self) -> usize {\n        0\n    }\n}\nfn view_row() -> u8 {\n    1\n}\npub(crate) fn view_cell() -> u8 {\n    view_row()\n}"),
    appendSource("apps/desktop/src/bindings/account.rs",
      "pub struct Store;\nimpl codepuppy_settings::Ports for Store {\n    fn commit_document(&self) {}\n}\n// Wave1 lives only in the delivery notes.\n" +
        "#[cfg(test)]\nmod tests {\n    struct Wave1;\n}"),
  ].reduce((current, apply) => apply(current), g5Workspace())
  tree.set("tests/scenarios/wave1_journey.rs", "struct Wave1;\n")
  // A write that failed on the way is the application's to report; so are verdicts its tests expect.
  const reported = appendSource("apps/desktop/src/application/mod.rs",
    "use codepuppy_contracts::settings::SettingsWriteError;\nfn lost() -> SettingsWriteError {\n    SettingsWriteError::WriteFailed\n}\n" +
      "#[cfg(test)]\nmod tests {\n    fn conflict() -> super::SettingsWriteError {\n        super::SettingsWriteError::RevisionConflict\n    }\n}")(tree)
  expect(collectG5Violations(reported, rules, moduleStandards)).toEqual([])
  // A binding may ask for a verdict, report a failed write and expect verdicts in its tests just the same.
  const asked = appendSource("apps/desktop/src/bindings/account.rs",
    "use codepuppy_contracts::models::PreflightBlockReason;\nuse codepuppy_contracts::settings::SettingsWriteError;\n" +
      "pub fn waits(stopped: Option<PreflightBlockReason>) -> bool {\n    stopped == Some(PreflightBlockReason::NotReady) || matches!(stopped, Some(PreflightBlockReason::ByokNotRegistered))\n}\n" +
      "pub fn lost() -> SettingsWriteError {\n    SettingsWriteError::WriteFailed\n}\n" +
      "#[cfg(test)]\nmod verdicts {\n    fn conflict() -> super::SettingsWriteError {\n        super::SettingsWriteError::RevisionConflict\n    }\n}")(tree)
  expect(collectG5Violations(asked, rules, moduleStandards)).toEqual([])
})

test.if(existsSync(join(realWorkspaceRoot, "Cargo.toml")))("G5: the real conversation page shows reasoning by the committed preference, and a literal in its place fails", () => {
  const tree = realSources()
  expect(collectG5Violations(tree, rules, moduleStandards)).toEqual([])
  const fixed = edit("apps/desktop/src/application/conversation.rs", "state.preedit.clone(), show_reasoning)", "state.preedit.clone(), false)")(tree)
  expect(collectG5Violations(fixed, rules, moduleStandards).map(item => item.rule)).toEqual(["preference-bypass"])
  const decided = edit("apps/desktop/src/application/models.rs", "(SendCheck::Ready { .. }, None) => Some(SendNotice::EngineOffline)",
    "(SendCheck::Ready { .. }, None) => Some(SendNotice::Blocked(SendBlockReason::Preflight(PreflightBlockReason::NotReady)))")(tree)
  expect(collectG5Violations(decided, rules, moduleStandards).map(item => item.rule)).toEqual(["application-policy"])
})

test.if(existsSync(join(realWorkspaceRoot, "Cargo.toml")))("G5: the real bindings only pass verdicts on, and one made in either of them fails", () => {
  const tree = realSources()
  for (const [file, code, line] of [
    ["models.rs", "fn unknown() -> SendBlockReason {\n    SendBlockReason::Preflight(codepuppy_contracts::models::PreflightBlockReason::NotReady)\n}", "makes the verdict PreflightBlockReason::NotReady"],
    ["settings.rs", "fn refused() -> SettingsEffect {\n    SettingsEffect::Refused(SettingsWriteError::InvalidInput)\n}", "makes the verdict SettingsWriteError::InvalidInput"],
  ] as const) {
    const path = "apps/desktop/src/bindings/" + file
    const found = collectG5Violations(appendSource(path, code)(tree), rules, moduleStandards)
    expect(found.map(item => item.rule), file).toEqual(["application-policy"])
    expect(found[0]!.message, file).toContain("the binding " + line)
  }
})

// ---------------------------------------------------------------------------------------------------------------
// AC-15/20/22: automatic impact analysis on the settings write port (codepuppy_settings::Ports::commit_document).

const impactInputs: ImpactInputs = {
  policy: architecture,
  contracts: catalog.contracts,
  moduleStandards,
  capabilityWiring,
  snapshot: lock.commit,
}
const SETTINGS_PORT = "codepuppy-settings::Ports::commit_document"
const hasRealWorkspace = existsSync(join(realWorkspaceRoot, "Cargo.toml"))
// One read of the real tree shared by the impact tests; each mutation works on its own copy.
let realTree: Tree | undefined
const realSources = () => (realTree ??= readWorkspaceSources(realWorkspaceRoot))

test.if(hasRealWorkspace)("impact: a public signature change of the settings write port derives its full reach from source and Cargo", () => {
  const model = buildWorkspaceModel(realSources(), impactInputs)
  expect(["verified", "unavailable"]).toContain(verifyWithCargoMetadata(model, realWorkspaceRoot))
  const impact = analyzePort(model, SETTINGS_PORT)
  expect(impact.definition).toMatchObject({ package: "codepuppy-settings", kind: "trait", definesMember: true })
  expect(impact.definition!.at.file).toBe("crates/codepuppy-settings/src/lib.rs")
  expect(impact.consumer.target).toBe("codepuppy-settings")
  expect(impact.consumer.observed.map(item => item.package)).toContain("codepuppy-settings")
  expect(impact.provider.target).toBe("codepuppy-storage")
  expect(impact.provider.observed.map(item => item.package)).toEqual(["codepuppy-storage"])
  expect(impact.implementers).toContainEqual(expect.objectContaining({ package: "codepuppy-desktop", role: "composition" }))
  expect(impact.allowed.dependencies).toEqual(["codepuppy-contracts"])
  expect([...impact.allowed.dependents].sort()).toEqual(["codepuppy-desktop", "codepuppy-engine", "codepuppy-storage"])
  expect(impact.contracts.map(item => item.name).sort()).toEqual(["SettingsWriteResult", "UserSettingsV1"])
  expect(impact.basis.capabilities).toEqual([
    { id: "settings.save", feature: "feature-settings", adapters: ["codepuppy-storage"], criteria: ["AC-04", "AC-05"] },
  ])
  expect(impact.basis.portTarget).toEqual({ symbol: "Ports::commit_document", consumer: "codepuppy-settings", provider: "codepuppy-storage" })
  const targets = impact.tests.map(item => item.target)
  for (const expected of ["codepuppy-settings", "codepuppy-storage", "settings_golden", "storage_durability", "multi_window_settings", "port_swap"]) {
    expect(targets).toContain(expected)
  }
  for (const unrelated of ["t00_baseline", "channel_isolation", "codepuppy-session"]) expect(targets).not.toContain(unrelated)
  expect(impact.tests.find(item => item.target === "settings_golden")?.reasons).toEqual(["names contract UserSettingsV1"])
  expect(impact.fallback).toContain("cargo test -p codepuppy-settings")
  expect(impact.difference).toEqual([])
  expect(Object.keys(impact.views["port-ownership"])).toEqual(moduleStandards.derivedViews["port-ownership"])
  expect(Object.keys(impact.views["test-impact"])).toEqual(moduleStandards.derivedViews["test-impact"])
})

test.if(hasRealWorkspace)("impact: a consumer added in source appears at once; the stale registry target cannot mask it", () => {
  const files = realSources()
  const before = analyzePort(buildWorkspaceModel(files, impactInputs), SETTINGS_PORT)
  expect(before.consumer.observed.map(item => item.package)).not.toContain("codepuppy-engine")
  const added = appendSource("crates/codepuppy-engine/src/lib.rs", "mod settings_probe;")(files)
  added.set("crates/codepuppy-engine/src/settings_probe.rs",
    "use codepuppy_settings::Ports;\n\npub fn probe(ports: &dyn Ports) -> bool {\n    ports.commit_document(b\"{}\").is_ok()\n}\n")
  const after = analyzePort(buildWorkspaceModel(added, impactInputs), SETTINGS_PORT)
  expect(after.consumer.observed).toContainEqual(expect.objectContaining({
    package: "codepuppy-engine",
    at: expect.arrayContaining([{ file: "crates/codepuppy-engine/src/settings_probe.rs", line: 4 }]),
  }))
  expect(moduleStandards.portTargets.find(item => item.symbol === "Ports::commit_document")?.consumer).toBe("codepuppy-settings")
  expect(after.difference).toContainEqual({
    kind: "consumer-not-targeted",
    detail: "codepuppy-engine consumes Ports::commit_document but module-standards.json names only codepuppy-settings; the registry cannot mask it",
  })
  expect(after.views["test-impact"].consumers).toContain("codepuppy-engine")
})

test.if(hasRealWorkspace)("impact: a port re-imported through crate modules or another crate still names its consumer", () => {
  const imports: Record<string, string> = {
    parent_import: "use super::Ports;",
    crate_alias: "use crate::SettingsPorts as Ports;",
    parent_glob: "use super::*;",
    module_chain: "use super::seam::settings::Ports;",
    other_crate: "use codepuppy_storage::SettingsPort as Ports;",
  }
  const probe = (name: string) => "crates/codepuppy-engine/src/" + name + ".rs"
  const files = [
    appendSource("crates/codepuppy-engine/src/lib.rs", [
      "use codepuppy_settings::Ports;",
      "pub(crate) use codepuppy_settings::Ports as SettingsPorts;",
      "mod seam {\n    pub use codepuppy_settings::{self as settings, Snapshot};\n}",
      ...Object.keys(imports).map(name => "mod " + name + ";"),
    ].join("\n")),
    appendSource("crates/codepuppy-storage/src/lib.rs", "pub use codepuppy_settings::Ports as SettingsPort;"),
  ].reduce((current, apply) => apply(current), realSources())
  for (const [name, line] of Object.entries(imports)) {
    files.set(probe(name), line + "\n\npub fn probe(ports: &dyn Ports) -> bool {\n    ports.commit_document(b\"{}\").is_ok()\n}\n")
  }
  const impact = analyzePort(buildWorkspaceModel(files, impactInputs), SETTINGS_PORT)
  const calls = impact.consumer.observed.find(item => item.package === "codepuppy-engine")?.at.filter(at => at.line === 4).map(at => at.file)
  expect(calls?.sort()).toEqual(Object.keys(imports).map(probe).sort())
  expect(impact.consumer.unresolved).toEqual([])
  expect(impact.difference.map(item => item.kind)).toEqual(["consumer-not-targeted"])
})

test.if(hasRealWorkspace)("impact: a port call whose receiver cannot be bound is reported for review, not dropped", () => {
  const files = [
    appendSource("crates/codepuppy-engine/src/lib.rs",
      "mod held {\n    pub struct Held {\n        pub ports: Box<dyn codepuppy_settings::Ports>,\n    }\n}\nmod held_probe;"),
    // The same method name in a crate that cannot reach the port's definer is not a candidate.
    appendSource("features/models/src/lib.rs", "fn unrelated(sink: &Sink) {\n    sink.commit_document();\n}"),
  ].reduce((current, apply) => apply(current), realSources())
  files.set("crates/codepuppy-engine/src/held_probe.rs", "pub fn probe(held: &super::held::Held) -> bool {\n    held.ports.commit_document(b\"{}\").is_ok()\n}\n")
  const impact = analyzePort(buildWorkspaceModel(files, impactInputs), SETTINGS_PORT)
  expect(impact.consumer.unresolved).toEqual([
    { package: "codepuppy-engine", layer: "adapter", at: [{ file: "crates/codepuppy-engine/src/held_probe.rs", line: 2 }] },
  ])
  expect(impact.difference).toContainEqual({
    kind: "consumer-unresolved",
    detail: "codepuppy-engine calls commit_document at crates/codepuppy-engine/src/held_probe.rs:2 without naming Ports::commit_document; review it as a possible consumer",
  })
  expect(impact.views["test-impact"].consumers).toContain("codepuppy-engine")
  expect(impact.tests.find(item => item.target === "codepuppy-engine")?.reasons).toContain("may call commit_document")
})

// Merges the private `sha256` helper module into `document`: no public item, manifest edge or contract changes.
function mergePrivateHelper(tree: Tree) {
  return [
    edit("crates/codepuppy-settings/src/lib.rs", "mod sha256;\n", ""),
    edit("crates/codepuppy-settings/src/document.rs", "use crate::sha256::revision_of;\n",
      "/// Opaque `s1:` revision token over `bytes`.\npub fn revision_of(bytes: &[u8]) -> codepuppy_contracts::primitives::RevisionToken {\n" +
        "    codepuppy_contracts::primitives::RevisionToken::of_bytes(bytes)\n}\n"),
    edit("crates/codepuppy-settings/src/capability.rs", "use crate::sha256::revision_of;", "use crate::document::revision_of;"),
    edit("crates/codepuppy-settings/src/service.rs", "use crate::sha256::revision_of;", "use crate::document::revision_of;"),
    edit("crates/codepuppy-settings/src/service/tests.rs", "crate::sha256::revision_of", "crate::document::revision_of"),
    (current: Tree) => {
      const next = new Map(current)
      expect(next.delete("crates/codepuppy-settings/src/sha256.rs")).toBe(true)
      return next
    },
  ].reduce((current, apply) => apply(current), tree)
}

test.if(hasRealWorkspace)("impact: a private reorganization needs only local crate tests and no architecture decision", () => {
  const before = realSources()
  const change = classifyChange(before, mergePrivateHelper(before), impactInputs)
  expect(change).toMatchObject({
    kind: "private-reorganization",
    architectureDecisionRequired: false,
    decisions: [],
    registryUpdates: [],
    review: [],
    crates: ["codepuppy-settings"],
    publicChanges: [],
    graphChanges: [],
    fallback: ["cargo test -p codepuppy-settings"],
  })
  expect(change.tests.map(item => item.command)).toEqual(["cargo test -p codepuppy-settings --lib"])
})

test.if(hasRealWorkspace)("impact: a re-export, a signature change, a new edge or a removed port is never classified as private", () => {
  const before = realSources()
  const leaked = classifyChange(before,
    edit("crates/codepuppy-settings/src/lib.rs", "pub use merge::rebase;", "pub use merge::rebase;\npub use document::revision_of;")(mergePrivateHelper(before)),
    impactInputs)
  expect(leaked.kind).toBe("public-api-change")
  expect(leaked.publicChanges).toContainEqual(expect.objectContaining({ crate: "codepuppy-settings", key: "revision_of", change: "added" }))

  const signature = classifyChange(before, edit("crates/codepuppy-settings/src/lib.rs",
    "fn commit_document(&self, bytes: &[u8]) -> Result<(), MutationFailure<StorageFailure>>;",
    "fn commit_document(&self, bytes: &[u8], expected: RevisionToken) -> Result<(), MutationFailure<StorageFailure>>;")(before), impactInputs)
  expect(signature).toMatchObject({ kind: "public-api-change", architectureDecisionRequired: false, review: ["consumers", "error-branches", "golden-samples"] })
  expect(signature.publicChanges).toContainEqual(expect.objectContaining({ crate: "codepuppy-settings", key: "Ports", change: "changed" }))
  expect(signature.portImpacts.map(item => item.symbol)).toEqual([SETTINGS_PORT])
  expect(signature.tests.map(item => item.target)).toEqual(expect.arrayContaining(["codepuppy-storage", "settings_golden", "port_swap"]))

  const edge = classifyChange(before, addDependency("crates/codepuppy-settings/Cargo.toml", "codepuppy-models = { workspace = true }")(before), impactInputs)
  expect(edge).toMatchObject({ kind: "dependency-change", architectureDecisionRequired: true, publicChanges: [], review: ["dependency-graph"] })
  expect(edge.graphChanges).toEqual(["codepuppy-settings added dependency normal:codepuppy-models"])

  const both = classifyChange(before, [
    addDependency("crates/codepuppy-settings/Cargo.toml", "codepuppy-models = { workspace = true }"),
    edit("crates/codepuppy-settings/src/lib.rs", "fn commit_document(&self, bytes: &[u8]) ->", "fn commit_document(&self, bytes: &[u8], expected: RevisionToken) ->"),
  ].reduce((current, apply) => apply(current), before), impactInputs)
  expect(both).toMatchObject({
    kind: "dependency-change",
    architectureDecisionRequired: true,
    review: ["consumers", "error-branches", "golden-samples", "dependency-graph"],
  })
  expect(both.publicChanges).toContainEqual(expect.objectContaining({ crate: "codepuppy-settings", key: "Ports", change: "changed" }))
  expect(both.portImpacts.map(item => item.symbol)).toEqual([SETTINGS_PORT])

  const removed = classifyChange(before, edit("crates/codepuppy-settings/src/lib.rs", "pub trait Ports: Send + Sync {", "pub trait SettingsPorts: Send + Sync {")(before), impactInputs)
  expect(removed.architectureDecisionRequired).toBe(true)
  expect(removed.registryUpdates).toContain("module-standards.json portTargets Ports::commit_document")
})

test.if(hasRealWorkspace)("impact: the module index for codepuppy-settings is derived from policy, Cargo and source", () => {
  const index = analyzeModule(buildWorkspaceModel(realSources(), impactInputs), "codepuppy-settings")
  expect(Object.keys(index)).toEqual(moduleStandards.derivedViews["module-index"])
  expect(index).toMatchObject({ module: "codepuppy-settings", layer: "domain" })
  expect(index.owns).toEqual(["writer:settings-merge", "writer:capability-edits"])
  expect(index.dependencies.allowedInternal).toEqual(["codepuppy-contracts"])
  expect(index.ports.defines).toEqual([{ symbol: "Ports::commit_document", consumer: "codepuppy-settings", provider: "codepuppy-storage", exported: true }])
  expect(index.forbidden).toContain("crate:opencode-ai")
  expect(index.tests.map(item => item.target)).toContain("codepuppy-settings")
})

test.if(hasRealWorkspace)("impact: the CLI answers the minimal settings port query with derived, non-empty output", () => {
  const run = spawnSync(process.execPath, [join(repoRoot, "scripts/native-architecture/impact.ts"), "--port", SETTINGS_PORT], { encoding: "utf8" })
  expect(run.status).toBe(0)
  const output = JSON.parse(run.stdout)
  expect(output.symbol).toBe(SETTINGS_PORT)
  expect(output.revision.snapshot).toBe(lock.commit)
  expect(output.tests.length).toBeGreaterThan(0)
  const short = spawnSync(process.execPath, [join(repoRoot, "scripts/native-architecture/impact.ts"), "--port", SETTINGS_PORT, "--compact", "--workspace", join(repoRoot, "codepuppy-desktop")], { encoding: "utf8" })
  expect(short.status).toBe(0)
  const summary = JSON.parse(short.stdout)
  expect(summary.revision).toEqual(output.revision)
  expect(summary.consumer).toEqual(output.consumer)
  expect(summary.implementers).toEqual(output.implementers)
  expect(summary.composition).toEqual(output.composition)
  expect(summary.fullQuery.slice(-2)).toEqual(["--workspace", join(repoRoot, "codepuppy-desktop")])
  expect(summary.definition.at).toEqual(output.definition.at)
  expect(summary.difference).toEqual(output.difference)
  expect(summary.tests).toEqual([...new Set(output.tests.map((t: { command: string }) => t.command))])
  expect(short.stdout.length).toBeLessThan(run.stdout.length)
})

const decisionRegistry = readDecisionRegistry(repoRoot)
const CITING_FILES = [
  "codepuppy-desktop/crates/codepuppy-cloud/src/tools.rs",
  "codepuppy-desktop/Cargo.toml",
  "scripts/native-architecture/rules.ts",
  "scripts/native-architecture/README.md",
  "docs/verification/2026-12-22-t06-t07-opencode-267-probe/README.md",
  "docs/verification/2026-12-22-t06-t07-opencode-267-probe/probe-manifest.json",
  "docs/verification/2026-12-22-t09-t23-candidate-g10/README.md",
  "docs/verification/2026-12-22-t12-rust-ai-sdk-g9/README.md",
  "docs/verification/2026-12-23-t08-shared-package-parity/README.md",
  "docs/verification/2026-12-23-t09-clean-root-coexistence/t09-evidence.json",
  "scripts/native-package/verify-candidate.ts",
  "scripts/native-sdk-probe/verify-t12.ts",
]

test.if(hasRealWorkspace)("G11: native sources, gate scripts and probe evidence cite only decisions in force", () => {
  const files = readG11Files(repoRoot, decisionRegistry)
  for (const file of CITING_FILES) expect(files.has(file), file).toBe(true)
  // No record of the native upgrade is left out, whichever task wrote it and on whatever day.
  const records = readdirSync(join(repoRoot, "docs/verification")).filter(name => /^2026-12-2[2-9]-/.test(name))
  expect(records.length).toBeGreaterThanOrEqual(8)
  for (const record of records) expect(files.has("docs/verification/" + record + "/README.md"), record).toBe(true)
  expect(checkG11Native(files, decisionRegistry).cited).toBeGreaterThan(0)

  for (const [citation, problem] of [
    ["ADR-003", "ADR-003: superseded"],
    ["ADR-020", "ADR-020: superseded"],
    ["ADR-031", "ADR-031: proposed"],
    ["ADR-004", "ADR-004: trial"],
    ["ADR-048", "ADR-048: partially_superseded"],
    ["ADR-025", "ADR-025: partially_superseded"],
    ["ADR-040#all-host-code", "ADR-040#all-host-code: retired, check SPEC-opencode-js-runtime-plugins"],
    ["ADR-019#global-root", "ADR-019#global-root: retired, check ADR-052"],
    ["ADR-012#channels", "ADR-012#channels: no active clause for native"],
    ["ADR-045#memory", "ADR-045#memory: no active clause for native"],
    ["ADR-045", "ADR-045: no active clause for native"],
    ["engine:ADR-045#memory", "ADR-045#memory: no active clause for engine"],
    ["ADR-059#boundaries", "ADR-059#boundaries: no active clause for native"],
    ["ADR-999", "ADR-999: unknown decision"],
    ["alpha-work:ADR-005", "unverified external reference alpha-work:ADR-005"],
    // Numbers after the first one are citations too, and so is everything between the ends of a range.
    ["ADR-059/031", "ADR-031: proposed"],
    ["ADR-056、020", "ADR-020: superseded"],
    ["ADR-033～035", "ADR-034: superseded"],
    ["ADR-058-056", "invalid ADR range ending in 056"],
    // A link counts once only when its label and target agree.
    ["[ADR-048#sovereignty](adrs/ADR-020-frontend-freeze.md)", "ADR-020: superseded"],
  ] as const) {
    for (const file of CITING_FILES) {
      const cited = new Map([[file, files.get(file) + "\nRequired by " + citation + ".\n"]])
      const line = files.get(file)!.split("\n").length + 1
      expect(() => checkG11Native(cited, decisionRegistry), citation).toThrow(`${file}:${line}: ${problem}`)
    }
  }
})

/** A checkout with nothing in it but `files`, for the discovery of what G11 reads. */
function checkoutOf(files: Record<string, string>) {
  const root = mkdtempSync(join(tmpdir(), "g11-"))
  expect(spawnSync("git", ["init", "-q", root]).status).toBe(0)
  for (const [file, text] of Object.entries(files)) {
    mkdirSync(dirname(join(root, file)), { recursive: true })
    writeFileSync(join(root, file), text)
  }
  return root
}
const g11Of = (files: Record<string, string>) => {
  const root = checkoutOf(files)
  try {
    return checkG11Native(readG11Files(root, decisionRegistry), decisionRegistry)
  } finally {
    rmSync(root, { recursive: true })
  }
}
const record = (scope: string, text: string) => `---\nkind: verification\nstatus: active\n${scope}---\n\n${text}\n`

// By whose it is, on whatever day it was written: no day is named in the gate.
const NATIVE_PLACES: Record<string, (citation: string) => Record<string, string>> = {
  "docs/verification/2026-12-22-native-a/README.md": text => ({ "docs/verification/2026-12-22-native-a/README.md": record("scope: native\n", text) }),
  "docs/verification/2026-12-23-native-b/README.md": text => ({ "docs/verification/2026-12-23-native-b/README.md": record("", "Run `codepuppy-desktop/tests/scenarios/x.rs`.\n" + text) }),
  "docs/verification/2027-03-04-windows/evidence.json": text => ({
    "docs/verification/2027-03-04-windows/README.md": record("scope: native\n", "On a device."),
    "docs/verification/2027-03-04-windows/evidence.json": JSON.stringify({ rule: text }),
  }),
  "docs/verification/2027-05-06-without-a-readme/facts.json": text => ({
    "docs/verification/2027-05-06-without-a-readme/facts.json": JSON.stringify({ by: "scripts/native-package/verify-candidate.ts", rule: text }),
  }),
  "docs/verification/native-without-a-date.md": text => ({ "docs/verification/native-without-a-date.md": record("scope: shared\n", text) }),
  // Beside what was there before the native desktop, a new file is its own.
  "docs/verification/assets/native-proof.md": text => ({ "docs/verification/assets/native-proof.md": record("scope: native\n", text) }),
  "docs/verification/2026-07-17-req103-l2/facts.json": text => ({
    "docs/verification/2026-07-17-req103-l2/facts.json": JSON.stringify({ by: "scripts/native-package/verify-candidate.ts", rule: text }),
  }),
  // What the engine loads is of the desktop, in whatever language: `managed.rs` embeds this one.
  "codepuppy-desktop/crates/codepuppy-engine/assets/pipe-parent-port.mjs": text => ({
    "codepuppy-desktop/crates/codepuppy-engine/assets/pipe-parent-port.mjs": "// " + text,
  }),
  "codepuppy-desktop/crates/x/testdata/generate.ts": text => ({ "codepuppy-desktop/crates/x/testdata/generate.ts": "// " + text }),
  "codepuppy-desktop/Info.plist": text => ({ "codepuppy-desktop/Info.plist": `<!-- ${text} -->` }),
  "scripts/native-package/sbom.ts": text => ({ "scripts/native-package/sbom.ts": "// " + text }),
  "scripts/native-sdk-probe/t12-client.rs": text => ({ "scripts/native-sdk-probe/t12-client.rs": "// " + text }),
  "scripts/native-tomorrow/run.ts": text => ({ "scripts/native-tomorrow/run.ts": "// " + text }),
  "scripts/native-prepare.sh": text => ({ "scripts/native-prepare.sh": "# " + text }),
}
const REFUSED_CITATIONS = {
  unknown: ["ADR-999#runtime", "ADR-999#runtime: unknown decision"],
  retired: ["ADR-040#all-host-code", "ADR-040#all-host-code: retired"],
  "out of scope": ["ADR-045#memory", "ADR-045#memory: no active clause for native"],
  "without its clause": ["ADR-048", "ADR-048: partially_superseded, use an active clause"],
} as const

test.each(Object.keys(NATIVE_PLACES))("G11: %s is read, whatever its date", file => {
  const place = NATIVE_PLACES[file]!
  for (const [why, [citation, problem]] of Object.entries(REFUSED_CITATIONS))
    expect(() => g11Of(place("Required by " + citation)), why).toThrow(new RegExp(file.replaceAll(".", "\\.") + ":\\d+: " + problem))
  for (const citation of ["ADR-059#runtime", "ADR-060", "legacy:ADR-012#channels"])
    expect(g11Of(place("Required by " + citation)).cited, citation).toBe(1)
})

test("G11: a record that does not say whose it is fails by its name, and another line's history stays as it was written", () => {
  const named = /docs\/verification\/2027-07-08-somebody does not say whose it is/
  for (const header of ["", "scope:\n", "scope: nativ\n"])
    expect(() => g11Of({ "docs/verification/2027-07-08-somebody/README.md": record(header, "It works.") }), header).toThrow(named)
  expect(() => g11Of({ "docs/verification/2027-07-08-somebody/shot.txt": "It works." })).toThrow("2027-07-08-somebody/shot.txt does not say whose it is")

  // Another line's record, a record from before the native desktop, and a native record that another one replaced.
  const retired = "Required by ADR-040#all-host-code"
  expect(g11Of({ "docs/verification/2027-07-08-engine/README.md": record("scope: engine\n", retired) })).toEqual({ files: 0, cited: 0 })
  expect(g11Of({ "docs/verification/2026-08-20-721-cloud-mcp-capability/README.md": retired })).toEqual({ files: 0, cited: 0 })
  const replaced = record("scope: native\n", retired).replace("status: active", "status: superseded")
  expect(g11Of({ "docs/verification/2027-07-08-native/README.md": replaced })).toEqual({ files: 0, cited: 0 })
  // What another line says of itself does not hide what is native in it.
  const both = record("scope: engine\n", "codepuppy-desktop/Cargo.toml\n" + retired)
  expect(() => g11Of({ "docs/verification/2027-07-08-engine/README.md": both })).toThrow("retired")
})

test("G11: the closed list of older files holds only what is there and says nothing of the native desktop", () => {
  expect(older.files.filter(file => !existsSync(join(repoRoot, "docs/verification", file)))).toEqual([])
  const read = readG11Files(repoRoot, decisionRegistry)
  expect(older.files.filter(file => read.has("docs/verification/" + file))).toEqual([])
  // A file on it is excused from saying whose it is, not from being read once it says that it is native.
  const listed = "docs/verification/2026-07-06-realmachine-vnext3-plan.md"
  expect(() => g11Of({ [listed]: record("scope: native\n", "ADR-999#runtime") })).toThrow(listed + ":7: ADR-999#runtime: unknown decision")
  // Whatever is put beside them says it, or fails by its name. A picture has no text to cite anything in.
  for (const file of ["docs/verification/assets/later.md", "docs/verification/2026-07-17-req103-l2/later.txt"])
    expect(() => g11Of({ [file]: "It works. ADR-999#runtime" }), file).toThrow(`${file} does not say whose it is`)
  expect(g11Of({ "docs/verification/assets/later.png": "\x89PNG\0ADR-999#runtime" })).toEqual({ files: 0, cited: 0 })
})

test("G11: citations of clauses in force pass, whatever scope they name", () => {
  for (const citation of [
    "ADR-059#runtime",
    "ADR-059",
    "ADR-048#sovereignty",
    "ADR-055#cloud",
    "engine:ADR-045#injection",
    "v1:ADR-045#memory",
    "legacy:ADR-012#channels",
    "alpha-code:ADR-060",
    "alpha-work:ADR-003",
    "ADR-056～058",
    "ADR-059/060、061",
    "[ADR-019#project](../docs/decisions/ADR-019-alpha-workdir.md)",
    "no decision at all",
  ]) {
    expect(collectG11Violations(new Map([["probe.rs", "//! " + citation]]), decisionRegistry).violations, citation).toEqual([])
  }
})

test("G11: the native check and scripts/adr.py give one verdict for every clause of the registry", () => {
  const refs = Object.entries(decisionRegistry.decisions).flatMap(([ident, decision]) =>
    [ident, ...[...Object.keys(decision.active_clauses), ...Object.keys(decision.retired_clauses), "absent"].map(key => ident + "#" + key)])
  const lines = [
    ...refs.flatMap(ref => ["", "alpha-code:", "alpha-work:", ...decisionRegistry.scopes.map(name => name + ":")].map(owner => owner + ref)),
    ...Object.keys(decisionRegistry.external),
    ...["～", "~", "–", "—", "-", "、", "/", ",", "，", " / ", ";", " "].flatMap(separator =>
      ["ADR-056" + separator + "058", "ADR-033" + separator + "035", "ADR-058" + separator + "056", "ADR-059" + separator + "20261222"]),
    "ADR-059, 060、020", "ADR-5", "ADR-010", "adr-059", "ADR-059#Runtime", "ADR-0590", "Engine:ADR-045#injection", "xADR-003",
    "ADR-040#host-code/031", "[ADR-019#project](ADR-019-alpha-workdir.md#x)", "[ADR-019#project](ADR-020-frontend-freeze.md)",
    "[ADR-019](ADR-019-alpha-workdir.md)",
  ]
  const verdicts = spawnSync("python3", ["-B", "-c", `import json, sys
sys.path.insert(0, "scripts")
import adr
items = json.loads(adr.REGISTRY.read_text(encoding="utf-8"))["decisions"]
def accepts(line):
    try:
        adr.check_refs(items, line, "probe", "native")
        return True
    except ValueError:
        return False
print(json.dumps([accepts(line) for line in json.load(sys.stdin)]))`],
    { cwd: repoRoot, encoding: "utf8", input: JSON.stringify(lines) })
  expect(verdicts.status, verdicts.stderr).toBe(0)
  const native = lines.map(line => collectG11Violations(new Map([["probe", line]]), decisionRegistry).violations.length === 0)
  const python = JSON.parse(verdicts.stdout) as boolean[]
  expect(lines.filter((_, index) => native[index] !== python[index])).toEqual([])
  expect(new Set(native).size).toBe(2)
})

// ---------------------------------------------------------------------------------------------------------------
// G6 to G8 judge the real composition, runtime and page sources: every case below mutates a copy of the real tree.

const PRODUCTION = "apps/desktop/src/composition/production.rs"
const PROFILES = "apps/desktop/src/composition/profiles.rs"
const COMPOSITION = "apps/desktop/src/composition/mod.rs"
const BOOTSTRAP = "apps/desktop/src/bootstrap.rs"
const DESKTOP_MANIFEST = "apps/desktop/Cargo.toml"
const G6_TESTS = "tests/integration/production_composition_g6.rs"
const G7_TESTS = "tests/integration/runtime_lifecycle_g7.rs"
type Mutation = (tree: Tree) => Tree
const chain = (...steps: Mutation[]): Mutation => tree => steps.reduce((current, apply) => apply(current), tree)
const g6Of = (tree: Tree) => collectG6Violations(tree, rules, capabilityWiring, moduleStandards).violations
const builtPorts = "    let environment = HostEnvironment::production(ports)?;"

test.if(hasRealWorkspace)("G6: the real Production profile stands on real adapters", () => {
  expect(checkG6(realSources(), rules, capabilityWiring, moduleStandards)).toEqual({ capabilities: 10, ports: 15 })
})

test.if(hasRealWorkspace)("G6: a second assembly of the host fails wherever it is written", () => {
  const cases: Array<[name: string, file: string, code: string]> = [
    ["a direct call", "apps/desktop/src/shell.rs", "fn other(parts: P, config: C) -> DesktopHost {\n    DesktopHost::assemble(parts, config)\n}"],
    ["a renamed import passed on as a function", "apps/desktop/src/shell.rs", "use crate::application::DesktopHost as Kept;\nfn other(parts: P, config: C) -> Kept {\n    let build = Kept::assemble;\n    build(parts, config)\n}"],
    ["through Self in the application", "apps/desktop/src/application/links.rs", "impl DesktopHost {\n    fn other(parts: P, config: C) -> Self {\n        Self::assemble(parts, config)\n    }\n}"],
    ["in the tests of a module", "apps/desktop/src/shell.rs", "#[cfg(test)]\nmod second {\n    fn other(parts: P, config: C) {\n        super::DesktopHost::assemble(parts, config);\n    }\n}"],
  ]
  for (const [name, file, code] of cases) {
    const found = g6Of(appendSource(file, code)(realSources()))
    expect(found.map(item => item.rule), name).toEqual(["assembly-site"])
    expect(found[0]!.message, name).toMatch(new RegExp("G6 " + file.replaceAll(".", "\\.") + ":\\d+: DesktopHost::assemble is used outside composition/"))
  }
  const twice = g6Of(appendSource(COMPOSITION, "fn second(parts: HostParts, config: HostConfig) -> DesktopHost {\n    DesktopHost::assemble(parts, config)\n}")(realSources()))
  expect(twice.map(item => item.message)).toEqual([expect.stringMatching(/mod\.rs:\d+: a second DesktopHost::assemble; the first is at apps\/desktop\/src\/composition\/mod\.rs:\d+/)])
}, 20_000)

/** Production on another activator, and what that activator is made of. */
const activatedBy = (activator: string, ...items: string[]) =>
  chain(edit(BOOTSTRAP, "Arc::new(ManagedEngineActivator::bundled(layout, roots, process_variable)?)", "Arc::new(" + activator + ")"), appendSource(BOOTSTRAP, items.join("\n")))
const byCommand = (launcher: string) => "crate::composition::engine::CommandEngineActivator::command(Arc::new(" + launcher + "))"
const launcher = (type: string, connects: string) => `impl crate::composition::engine::EngineLauncher for ${type} {
    fn engine_command(&self, _start: &EngineStart) -> Result<ProcessSpec, StartFailure> {
        Err(StartFailure::clean("engine-client-missing"))
    }
    fn connect_engine(&self, start: &EngineStart, _instance: EngineInstanceId, _child: Option<EngineChild<'_>>) -> Result<EngineRuntimePorts, StartFailure> {
        ${connects}
    }
}`
const activator = (type: string, activates: string) => `impl EngineActivatorPort for ${type} {
    fn engine_owner(&self) -> ServerOwner {
        ServerOwner::Managed
    }
    fn activate_engine(&self, start: &EngineStart) -> Result<EngineRuntimePorts, StartFailure> {
        ${activates}
    }
}`
const refusal = 'Err(StartFailure::clean("engine-client-missing"))'

const g6Mutations: Array<{ name: string; capability: string; file: string; expected: string; apply: Mutation }> = [
  // The ports are lazy, so what may never start an engine has to be found behind them.
  ...["the required port PromptTransportPort starts its engine through EngineClientMissing, which only refuses", "EngineClientMissing only refuses what codepuppy_desktop::composition::engine::EngineLauncher asks"].map(expected => ({
    name: "a launcher that only says there is no engine", capability: "conversation.send", file: BOOTSTRAP, expected,
    apply: activatedBy(byCommand("EngineClientMissing"), "struct EngineClientMissing;", launcher("EngineClientMissing", refusal)),
  })),
  {
    name: "an activator that owns engines and never starts one",
    capability: "conversation.send", file: BOOTSTRAP, expected: "starts its engine through NoEngine, which only refuses",
    apply: activatedBy("NoEngine", "struct NoEngine;", activator("NoEngine", refusal)),
  },
  {
    name: "a refusing launcher that carries the real supervisor along",
    capability: "automation.run", file: BOOTSTRAP, expected: "starts its engine through Carrier, which only refuses",
    apply: activatedBy(byCommand("Carrier { connections: codepuppy_engine::EngineConnections::new() }"), "struct Carrier {\n    connections: codepuppy_engine::EngineConnections,\n}", launcher("Carrier", refusal)),
  },
  {
    name: "an activator of processes that are not the engine adapter's",
    capability: "conversation.approval", file: BOOTSTRAP, expected: "starts its engine through AnyProcess, which reaches no type of codepuppy-engine",
    apply: activatedBy("AnyProcess { supervisor: codepuppy_platform::ProcessSupervisor::new() }", "struct AnyProcess {\n    supervisor: codepuppy_platform::ProcessSupervisor,\n}", activator("AnyProcess", "self.supervisor.start(start)")),
  },
  {
    name: "the account gateway of a build without a network",
    capability: "account.sign-in", file: PRODUCTION, expected: "stands on UnavailableAccountGateway, which only refuses",
    apply: edit(PRODUCTION, "Wired::<dyn AccountGateway>::of(Arc::new(gateway))", "Wired::<dyn AccountGateway>::of(Arc::new(crate::bindings::account::UnavailableAccountGateway))"),
  },
  {
    name: "the sealer of a build without a key store, behind the helper that builds it",
    capability: "account.sign-in", file: PRODUCTION, expected: "stands on UnavailableSealer, which only refuses",
    apply: edit(PRODUCTION, "Ok(Arc::new(PlatformCredentialSealer::new(Arc::new(keys), label, Arc::clone(&seams.secrets))))", "Ok(Arc::new(codepuppy_storage::UnavailableSealer))"),
  },
  {
    name: "a sealer that only the credential files receive",
    capability: "account.sign-in", file: COMPOSITION, expected: "stands on UnavailableSealer, which only refuses",
    apply: edit(PRODUCTION, "compose_with_sealer(layout, engine_roots, sealer.clone())?", "super::compose(layout, engine_roots)?"),
  },
  {
    name: "workspaces named by their spelling, under another name",
    capability: "workspace.files", file: PRODUCTION, expected: "stands on LexicalWorkspaces (codepuppy-desktop), which reaches no adapter of codepuppy-platform",
    apply: chain(
      edit(PRODUCTION, "use super::local::{", "use super::local::LexicalWorkspaces as RealWorkspaces;\nuse super::local::{"),
      edit(PRODUCTION, "of(Arc::new(PlatformWorkspaceFs))", "of(Arc::new(RealWorkspaces))")),
  },
  {
    name: "a transport of our own that answers without an adapter",
    capability: "automation.cloud", file: PRODUCTION, expected: "stands on NoCloud (codepuppy-desktop), which reaches no adapter of codepuppy-platform, codepuppy-storage",
    apply: chain(
      edit(PRODUCTION, "of(Arc::new(cloud))", "of(Arc::new(NoCloud))"),
      appendSource(PRODUCTION, "struct NoCloud;\nimpl CloudTransportPort for NoCloud {\n    fn exchange(&self) -> CloudAnswer {\n        CloudAnswer::Unreachable\n    }\n}")),
  },
  {
    name: "previews nobody may open",
    capability: "workspace.preview", file: PRODUCTION, expected: "DenyPreviews only refuses what codepuppy_preview::Ports asks",
    apply: edit(PRODUCTION, "preview_authority: None,", "preview_authority: Some(Arc::new(super::DenyPreviews)),"),
  },
  {
    name: "a port that is missing where the ports are built",
    capability: "workspace.files", file: PRODUCTION, expected: "the required port WorkspaceFsPorts is None",
    apply: edit(PRODUCTION, "workspace_fs: Some(Wired::<dyn WorkspaceFsPorts>::of(Arc::new(PlatformWorkspaceFs)))", "workspace_fs: None"),
  },
  {
    name: "a port the host would quietly replace by its default",
    capability: "models.custom", file: PRODUCTION, expected: "the required port RegistrationSource is None",
    apply: edit(PRODUCTION, "        registration,\n        prompts", "        registration: None,\n        prompts"),
  },
  {
    name: "a port lost between the ports and the environment",
    capability: "automation.cloud", file: PRODUCTION, expected: "the required port CloudTransportPort is None",
    apply: edit(PRODUCTION, "cloud_transport: ports.cloud_transport.map(Wired::into_port)", "cloud_transport: None"),
  },
  {
    name: "a port lost on the way into the host",
    capability: "automation.run", file: COMPOSITION, expected: "the required port AutomationEnginePort is None",
    apply: edit(COMPOSITION, "            automation_engine,\n            cloud_transport,\n            preview_authority: preview", "            automation_engine: None,\n            cloud_transport,\n            preview_authority: preview"),
  },
  {
    name: "a port taken away after it was wired",
    capability: "conversation.approval", file: PRODUCTION, expected: "the required port ApprovalReplyPort is None",
    apply: edit(PRODUCTION, builtPorts, "    let mut ports = ports;\n    ports.approvals = None;\n" + builtPorts),
  },
  {
    name: "a port that only some channels have",
    capability: "workspace.preview", file: PRODUCTION, expected: "the required port PreviewReadPort is None",
    apply: edit(PRODUCTION, builtPorts, "    let mut ports = ports;\n    if layout.channel == BuildChannel::Dev {\n        ports.preview_reader.take();\n    }\n" + builtPorts),
  },
  {
    name: "no activator for the engine",
    capability: "conversation.send", file: PRODUCTION, expected: "the required port PromptTransportPort is None",
    apply: edit(PRODUCTION, "engine: Some(engine),", "engine: None,"),
  },
  {
    name: "a store the gate cannot follow",
    capability: "settings.save", file: PRODUCTION, expected: "the required port Ports::commit_document cannot be followed to an adapter",
    apply: edit(PRODUCTION, "settings: composition.settings.clone(),", "settings: choose_settings!(composition),"),
  },
]

test.if(hasRealWorkspace)("G6: a stand-in or a missing port in Production fails with its place and capability", () => {
  for (const { name, capability, file, expected, apply } of g6Mutations) {
    const found = g6Of(apply(realSources()))
    const named = found.find(item => item.capability === capability && item.message.includes(expected))
    expect(named?.message ?? found.map(item => item.message).join("\n"), name).toMatch(new RegExp("^G6 " + file.replaceAll(".", "\\.") + ":\\d+: \\[" + capability.replace(".", "\\.") + "\\] "))
    // One defect names one place; only the engine serves several capabilities at once.
    expect(new Set(found.map(item => item.location)).size, name).toBe(1)
  }
}, 20_000)

test.if(hasRealWorkspace)("G6: the window of the application runs Production and nothing else", () => {
  const production = "CompositionProfile::Production => production::compose_production(layout, engine_roots, seams)"
  for (const apply of [
    edit(BOOTSTRAP, "compose_for_profile(CompositionProfile::Production,", "compose_for_profile(CompositionProfile::Development,"),
    edit(PROFILES, production, "CompositionProfile::Production => compose_development(layout, engine_roots, seams)"),
    edit(PROFILES, production, "CompositionProfile::Production => compose_test(layout, engine_roots, seams)"),
  ]) {
    expect(g6Of(apply(realSources())).map(item => item.message)).toContainEqual(expect.stringContaining("production_host composes a profile other than Production"))
  }
  const headless = edit(BOOTSTRAP, "let host = production_host(options.data_root.as_deref(), options.workspace.as_deref())?;", "let host = desktop_host(&run()?, None)?;")
  expect(g6Of(headless(realSources())).map(item => item.message)).toEqual([expect.stringContaining("the window of the application is not opened on production_host")])
}, 20_000)

test.if(hasRealWorkspace)("G6: building the Production host is not enough, the window has to run on it", () => {
  const built = "let host = production_host(options.data_root.as_deref(), options.workspace.as_deref())?;"
  const shown = "host.open_window(Surface::Models).app(WINDOW_TITLE).run();"
  const other = "desktop_host(&run()?, None)?"
  const cases: Array<[string, Mutation]> = [
    ["built and dropped", edit(BOOTSTRAP, built, `let _ = ${built.slice("let host = ".length)}\n            let host = ${other};`)],
    ["built under another name", edit(BOOTSTRAP, built, `${built.replace("host", "_production")}\n            let host = ${other};`)],
    ["shadowed by a second host", edit(BOOTSTRAP, built, `${built}\n            let host = ${other};`)],
    ["replaced after it was built", edit(BOOTSTRAP, built, `${built.replace("let host", "let mut host")}\n            host = ${other};`)],
    ["only one of two answers", edit(BOOTSTRAP, built, `let host = if options.deep_links.is_empty() { ${built.slice("let host = ".length, -1)} } else { ${other} };`)],
    ["another window beside it", edit(BOOTSTRAP, shown, `${other}.open_window(Surface::Models);\n            ${shown}`)],
    ["another host beside it", edit(BOOTSTRAP, shown, `${shown}\n            let _second = ${other};`)],
    ["a host of the composition beside it", edit(BOOTSTRAP, shown, `${shown}\n            let _second = run()?.desktop_host(launch_config(None)?, HostEnvironment::default());`)],
    ["opened and never run", edit(BOOTSTRAP, shown, "host.open_window(Surface::Models).app(WINDOW_TITLE);")],
    ["run on a window of another host", edit(BOOTSTRAP, shown, `host.open_window(Surface::Models);\n            ${other}.open_window(Surface::Models).app(WINDOW_TITLE).run();`)],
    ["a host the gate cannot follow", edit(BOOTSTRAP, built, "let host = choose_host!(options);")],
    ["a window beside it the gate cannot follow", edit(BOOTSTRAP, shown, `${shown}\n            choose_host!(options).open_window(Surface::Models);`)],
    ["no window at all", edit(BOOTSTRAP, "        LaunchMode::Window => {", "        LaunchMode::Window => headless_smoke(options).map(|_| ()),\n        _ if false => {")],
  ]
  for (const [name, apply] of cases) {
    const found = g6Of(apply(realSources()))
    expect(found.map(item => item.rule), name).toEqual(["production-entry"])
    expect(found[0]!.message, name).toMatch(/^G6 apps\/desktop\/src\/bootstrap\.rs:\d+: the window of the application is not opened on production_host/)
  }
  const renamed = chain(
    edit(BOOTSTRAP, built, `use self::production_host as build;\n            let app = build(options.data_root.as_deref(), options.workspace.as_deref())?;\n            let kept = app;`),
    edit(BOOTSTRAP, "hand_over_links(&host, &options.deep_links);\n            " + shown, "hand_over_links(&kept, &options.deep_links);\n            let window = kept.open_window(Surface::Models);\n            window.app(WINDOW_TITLE).run();"))
  expect(g6Of(renamed(realSources())).map(item => item.message), "the same host under other names").toEqual([])
}, 20_000)

test.if(hasRealWorkspace)("G6: other profiles, test doubles and an engine that starts on demand pass", () => {
  const cases: Array<[string, Mutation]> = [
    ["names in a comment", edit(PRODUCTION, "// ── construction", "// UnavailableAccountGateway, UnavailableSealer, LexicalWorkspaces, None\n// ── construction")],
    ["a stand-in in the Test profile", edit(PROFILES, "HostEnvironment { clock, ids, secrets, process_endpoints, ..", "HostEnvironment { clock, ids, secrets, process_endpoints, workspace_fs: Some(Arc::new(super::local::LexicalWorkspaces)), ..")],
    ["a missing port in the Development profile", edit(PROFILES, "let ports = production_ports(&composition, layout.channel, sealer, seams, diagnostics);", "let mut ports = production_ports(&composition, layout.channel, sealer, seams, diagnostics);\n    ports.cloud_transport = None;")],
    ["a stand-in in a unit test", appendSource(PRODUCTION, "#[cfg(test)]\nmod doubles {\n    fn sealer() -> codepuppy_storage::UnavailableSealer {\n        codepuppy_storage::UnavailableSealer\n    }\n}")],
    ["an adapter built in other steps", edit(PRODUCTION, "    let gateway = PlatformAccountGateway::new(", "    let gateway = {\n        use codepuppy_platform::PlatformAccountGateway as Gateway;\n        Some(Gateway::new(Arc::clone(&http), Arc::clone(&browser), Arc::clone(&sign_in), sign_in_client()))\n    };\n    let gateway = if let Some(gateway) = gateway { gateway } else { return refused() };\n    let _unused = PlatformAccountGateway::new(")],
    ["another activator on the engine adapter", activatedBy(
      "Engines { connections: codepuppy_engine::EngineConnections::new() }",
      "struct Engines {\n    connections: codepuppy_engine::EngineConnections,\n}", activator("Engines", "self.connections.start(start)"))],
    ["a launcher on the engine adapter", activatedBy(
      byCommand("Launcher { connections: codepuppy_engine::EngineConnections::new() }"),
      "struct Launcher {\n    connections: codepuppy_engine::EngineConnections,\n}", launcher("Launcher", "self.connections.start(start)"))],
  ]
  for (const [name, apply] of cases) expect(g6Of(apply(realSources())).map(item => item.message), name).toEqual([])
}, 20_000)

test.if(hasRealWorkspace)("G6: its behaviour tests stay registered, unskipped and complete", () => {
  const registered = '[[test]]\nname = "production_composition_g6"\n'
  const cases: Array<[string, Mutation, string]> = [
    ["unregistered", edit(DESKTOP_MANIFEST, registered, '[[test]]\nname = "production_composition"\n'), "the test target production_composition_g6 is not registered"],
    ["switched off", edit(DESKTOP_MANIFEST, registered, registered + "test = false\n"), "the test target production_composition_g6 is not run by default"],
    ["ignored", edit(G6_TESTS, "#[test]\nfn every_capability", "#[test]\n#[ignore]\nfn every_capability"), "a gate test may not be #[ignore]d"],
    ["without the listed capabilities", edit(G6_TESTS, "/baseline/capability-wiring.json", "/baseline/capabilities.json"), "no test compares the capabilities it takes through Production"],
    ["deleted", tree => { const copy = new Map(tree); copy.delete(G6_TESTS); return copy }, "the test file is missing"],
  ]
  for (const [name, apply, expected] of cases) {
    expect(() => checkG6(apply(realSources()), rules, capabilityWiring, moduleStandards), name).toThrow(expected)
  }
}, 20_000)

const runtimeInputs: RuntimeInputs = { transitions: runtimeTransitions, resources: runtimeResources, components: runtimeComponents, benchmarks: runtimeBenchmarks }
const RUNTIME_CONTRACT = "crates/codepuppy-contracts/src/runtime.rs"
const REGISTRY = "apps/desktop/src/runtime/resource_registry.rs"
const CACHE = "apps/desktop/src/runtime/capability_cache.rs"
const DIAGNOSTICS = "apps/desktop/src/runtime/diagnostics.rs"
// The lifecycle lives in the contract crate and the application; the mutations below need no other part of the tree.
let lifecycleTree: Tree | undefined
const lifecycleSources = () => (lifecycleTree ??= new Map([...realSources()].filter(([file]) =>
  file.startsWith("crates/codepuppy-contracts/") || file.startsWith("apps/desktop/") || file === G7_TESTS)))
const g7Of = (tree: Tree) => collectG7Violations(tree, rules, runtimeInputs).violations.map(item => item.message)
const pascal = (name: string) => name[0]!.toUpperCase() + name.slice(1).replace(/IO$/, "Io")
/** Replaces every match of `from`, which must be there. */
function rewrite(file: string, from: RegExp, to: string): Mutation {
  return tree => {
    const raw = tree.get(file) ?? ""
    const changed = raw.replace(from, to)
    expect(changed !== raw, file + " matches " + from).toBe(true)
    return new Map(tree).set(file, changed)
  }
}

test.if(hasRealWorkspace)("G7: the real runtime lifecycle is the listed one and its tests prove it", () => {
  expect(checkG7(realSources(), rules, runtimeInputs)).toMatchObject({ transitions: 24, kinds: 15, axes: 10, invariants: 13, races: 9 })
})

test.if(hasRealWorkspace)("G7: every one of the 24 transitions is missed when step_runtime_state no longer takes it", () => {
  for (const { from, event, to, guard } of runtimeTransitions.transitions) {
    const stopping = /^Stop(?:Failed|Timeout)$/.test(event)
    const apply = stopping
      ? edit(RUNTIME_CONTRACT, "E::StopFailed | E::StopTimeout", event === "StopFailed" ? "E::StopTimeout" : "E::StopFailed")
      : rewrite(RUNTIME_CONTRACT, new RegExp(`^        \\(S::${from}, E::${event}\\b[^\\n]*=> (?:\\{\\n[\\s\\S]*?^        \\}|[^\\n]*,)\\n`, "gm"), "")
    const row = `${from} --${event}--> ${to} [${guard}]`
    expect(g7Of(apply(lifecycleSources())), row).toEqual([
      expect.stringMatching(new RegExp(`^G7 ${RUNTIME_CONTRACT.replaceAll(".", "\\.")}:\\d+: the listed transition ${row.replace(/[[\]]/g, "\\$&")} is not taken`)),
    ])
  }
}, 20_000)

test.if(hasRealWorkspace)("G7: a transition with another end, another guard or no place in the list fails", () => {
  const start = "(S::Dormant, E::Acquire) => Ok((S::Starting, G::AdmittedAndUnoccupied))"
  const cases: Array<[Mutation, string]> = [
    [edit(RUNTIME_CONTRACT, start, "(S::Dormant, E::Acquire) => Ok((S::Ready, G::AdmittedAndUnoccupied))"), "takes Dormant --Acquire--> Ready [AdmittedAndUnoccupied], which runtime-transitions.json does not list"],
    [edit(RUNTIME_CONTRACT, start, "(S::Dormant, E::Acquire) => Ok((S::Starting, G::SameShareableKey))"), "takes Dormant --Acquire--> Starting [SameShareableKey], which"],
    [edit(RUNTIME_CONTRACT, "        _ => Err(illegal),", "        (S::Dormant, E::Fault) => Ok((S::Degraded, G::IsolateAndNotify)),\n        _ => Err(illegal),"), "takes Dormant --Fault--> Degraded [IsolateAndNotify], which"],
    [edit(RUNTIME_CONTRACT, "        _ => Err(illegal),", "        _ => Ok((S::Dormant, G::ReleaseConfirmed)),"), "which runtime-transitions.json does not list"],
    [edit(RUNTIME_CONTRACT, "if confirmed { Ok((to, G::ReleaseConfirmed)) } else { Err(TransitionError::UnconfirmedRelease) }", "decide(confirmed, to)"), "cannot be followed"],
  ]
  for (const [apply, expected] of cases) expect(() => checkG7(apply(lifecycleSources()), rules, runtimeInputs), expected).toThrow(expected)
}, 20_000)

test.if(hasRealWorkspace)("G7: a resource kind that is renamed, unlisted, unscoped or shared otherwise fails by its name", () => {
  const cases: Array<[Mutation, string]> = [
    ...Object.keys(runtimeResources.resources).map((kind): [Mutation, string] =>
      [edit(REGISTRY, `Self::${pascal(kind)} => "${kind}"`, `Self::${pascal(kind)} => "other"`), kind + " of runtime-resources.json is missing in ResourceKind"]),
    [edit(REGISTRY, "        ResourceKind::Plugin,\n", ""), "ResourceKind::ALL does not hold Plugin"],
    [edit(REGISTRY, "Self::Engine => &[F::ServerId, F::Projection],", "Self::Engine => &[F::ServerId],"), "the scope of engine must be [serverId, projection], found [serverId]"],
    [edit(REGISTRY, "Self::Terminal | Self::Document", "Self::Document"), "is_shared of terminal must be false"],
  ]
  for (const [apply, expected] of cases) expect(() => checkG7(apply(lifecycleSources()), rules, runtimeInputs), expected).toThrow(expected)
}, 20_000)

test.if(hasRealWorkspace)("G7: each of the 10 invalidation axes must be named, acted on and proven", () => {
  for (const axis of runtimeComponents.invalidateOn) {
    const variant = pascal(axis)
    const unnamed = rewrite(CACHE, new RegExp(`(Self::${variant}(?:\\(_\\))? => )"${axis}"`), '$1"other"')
    expect(g7Of(unnamed(lifecycleSources())), axis).toContainEqual(expect.stringContaining(axis + " of runtime-components.json invalidateOn is missing in InvalidateReason"))
    const unhandled = rewrite(CACHE, new RegExp(`(pub fn invalidate[\\s\\S]*?)InvalidateReason::${variant}\\b`), "$1InvalidateReason::Other")
    expect(g7Of(unhandled(lifecycleSources())), axis).toEqual([expect.stringContaining("CapabilityCache::invalidate has no arm that acts on " + axis)])
    const unproven = rewrite(G7_TESTS, new RegExp(`InvalidateReason::${variant}\\b`, "g"), "InvalidateReason::Other")
    expect(g7Of(unproven(lifecycleSources())), axis).toEqual([expect.stringContaining("no test sends after a change of " + axis)])
  }
  const swallowed = edit(CACHE, "InvalidateReason::PolicyRevision | InvalidateReason::CredentialEpoch => self.snapshots.clear(),", "InvalidateReason::PolicyRevision | InvalidateReason::CredentialEpoch => {}")
  expect(g7Of(swallowed(lifecycleSources()))).toEqual(["policyRevision", "credentialEpoch"].map(axis => expect.stringContaining("no arm that acts on " + axis)))
}, 20_000)

test.if(hasRealWorkspace)("G7: each of the 13 per-run invariants must be named, counted and refused", () => {
  for (const invariant of runtimeBenchmarks.zeroPerRun) {
    const variant = pascal(invariant)
    const uncounted = rewrite(G7_TESTS, new RegExp(`^            \\.count\\(ZeroPerRun::${variant}, [^\\n]*\\n`, "m"), "")
    expect(g7Of(uncounted(lifecycleSources())), invariant).toEqual([expect.stringContaining("no test counts " + invariant + " in a run")])
    const unproven = edit(G7_TESTS, `    (ZeroPerRun::${variant}, "${invariant}"),\n`, "")
    expect(g7Of(unproven(lifecycleSources())), invariant).toEqual([expect.stringContaining("a run breaking " + invariant + " is refused by that name")])
    const renamed = edit(DIAGNOSTICS, `"${invariant}"`, '"other"')
    expect(g7Of(renamed(lifecycleSources())), invariant).toContainEqual(expect.stringContaining(invariant + " of runtime-benchmarks.json zeroPerRun is missing in ZeroPerRun"))
  }
}, 20_000)

test.if(hasRealWorkspace)("G7: a skipped, conditional or unregistered lifecycle test fails", () => {
  const source = lifecycleSources().get(G7_TESTS)!
  const tests = [...source.matchAll(/^#\[test\]\nfn (\w+)/gm)].map(match => match[1]!)
  expect(tests.length).toBeGreaterThanOrEqual(15)
  for (const name of tests) {
    const ignored = edit(G7_TESTS, "#[test]\nfn " + name, "#[test]\n#[ignore]\nfn " + name)
    expect(g7Of(ignored(lifecycleSources())), name).toEqual([expect.stringMatching(/runtime_lifecycle_g7\.rs:\d+: a gate test may not be #\[ignore\]d/)])
  }
  const first = "#[test]\nfn " + tests[0]
  const entry = '[[test]]\nname = "runtime_lifecycle_g7"\n'
  const cases: Array<[Mutation, string]> = [
    [edit(G7_TESTS, first, '#[test]\n#[ignore = "slow"]\nfn ' + tests[0]), "a gate test may not be #[ignore]d"],
    [edit(G7_TESTS, first, '#[test]\n#[cfg_attr(target_os = "macos", ignore)]\nfn ' + tests[0]), "a gate test may not be #[ignore]d"],
    [edit(G7_TESTS, first, "#[cfg(windows)]\n#[test]\nfn " + tests[0]), "a gate test may not be compiled conditionally (cfg windows)"],
    [tree => new Map(tree).set(G7_TESTS, "#![cfg(windows)]\n" + source), "a gate test may not be compiled conditionally (cfg windows)"],
    [edit(DESKTOP_MANIFEST, entry, '[[test]]\nname = "runtime_lifecycle"\n'), "the test target runtime_lifecycle_g7 is not registered"],
    [edit(DESKTOP_MANIFEST, entry, entry + "test = false\n"), "the test target runtime_lifecycle_g7 is not run by default"],
    [edit(DESKTOP_MANIFEST, entry, entry + "harness = false\n"), "the test target runtime_lifecycle_g7 is not run by default"],
    [edit(DESKTOP_MANIFEST, entry, entry + 'required-features = ["slow"]\n'), "the test target runtime_lifecycle_g7 is not run by default"],
    [rewrite(G7_TESTS, /^#\[test\]\n/gm, ""), "the file has no test"],
  ]
  for (const [apply, expected] of cases) expect(() => checkG7(apply(lifecycleSources()), rules, runtimeInputs), expected).toThrow(expected)
  // Not named anywhere, but a proof in a step only some builds compile is none.
  const partly = rewrite(G7_TESTS, /^(    let listed = baseline\(TRANSITIONS\);)/m, "    #[cfg(windows)]\n$1")
  expect(g7Of(partly(lifecycleSources()))).toEqual([expect.stringContaining("no test compares the transitions a run took with runtime-transitions.json")])
}, 20_000)

const REGISTRY_TESTS = "apps/desktop/src/runtime/resource_registry/tests.rs"
/** Each race the runtime has to settle, the test that proves it, and an assertion that proof cannot do without. */
const races: Array<[race: string, file: string, test: string, assertion: string]> = [
  ["single-flight-shared-acquire", REGISTRY_TESTS, "real_threads_share_one_start_and_shutdown_leaves_nothing_behind", "assert_eq!(handles, [1; 8]);"],
  ["waiter-cancel-partial", G7_TESTS, "two_windows_share_one_start_and_either_may_leave", 'assert_eq!(bench.steps.waiting(), 1, "however many ask, one start runs");'],
  ["waiter-cancel-last", G7_TESTS, "a_start_its_only_waiter_gave_up_ends_dormant_and_its_late_instance_is_disposed_of", 'assert_eq!(bench.leases(&key), 0, "nobody gets it");'],
  ["idle-expiry-atomic-recheck", REGISTRY_TESTS, "an_idle_timer_of_an_older_generation_changes_nothing", "assert_eq!(bench.registry.expire_idle(&key, again.lease.generation), Err(TransitionError::StaleGeneration));"],
  ["stop-timeout-quarantine-no-dual-start", G7_TESTS, "a_stop_that_runs_out_of_time_is_quarantined_and_never_replaced_until_its_end_is_known", "assert_eq!(bench.ask(&key, window(id)).unwrap_err(), AcquireError::Quarantined);"],
  ["account-fence-revokes-late-and-unclaimed", G7_TESTS, "a_late_result_of_the_earlier_account_changes_nothing_of_the_new_one", "assert_eq!(bench.registry.poll(waited), WaiterPoll::Failed(AcquireError::Fenced));"],
  ["window-close-scoped-lease-release", REGISTRY_TESTS, "closing_one_window_releases_its_leases_and_requests_only", "assert_eq!((view.state(), view.occupancy.leases), (RuntimeState::Ready, 1));"],
  ["external-server-disconnect-only", G7_TESTS, "quitting_stops_everything_of_ours_and_only_leaves_what_someone_else_runs", "assert_eq!(bench.adapter.disconnects(), 1);"],
  ["warm-cache-invalidation-scan-bound", G7_TESTS, "one_changed_axis_costs_its_own_partition_and_nothing_else", 'assert_eq!(cache.counters().full_scans_in_sends, 0, "{axis}: no send reads every manifest");'],
]
const missingRace = (race: string, file: string) => expect.stringMatching(new RegExp(`^G7 ${file.replaceAll(".", "\\.")}: no test of its own proves ${race}\\b`))

test.if(hasRealWorkspace)("G7: each race the runtime settles is missed by its name without the test that proves it", () => {
  for (const [race, file, name, assertion] of races) {
    const deleted = rewrite(file, new RegExp(`^#\\[test\\]\\nfn ${name}\\(\\) \\{\\n[\\s\\S]*?^\\}\\n`, "m"), "")
    const named = g7Of(deleted(lifecycleSources())).filter(message => message.includes("no test of its own proves"))
    expect(named, race).toEqual([missingRace(race, file)])
    // The name of a test proves nothing, nor does doing it without looking at the outcome.
    const hollow = edit(file, assertion, assertion.replace(/^assert_eq!(.*);$/, "drop($1);"))
    expect(g7Of(hollow(lifecycleSources())), race).toEqual([missingRace(race, file)])
  }
}, 20_000)

test.if(hasRealWorkspace)("G7: a proof counts for one race, in the test that makes it, and only where it runs", () => {
  const [last, stop, close] = ["waiter-cancel-last", "stop-timeout-quarantine-no-dual-start", "window-close-scoped-lease-release"].map(race => races.find(row => row[0] === race)!)
  // Two proofs in one function are one test: when it stops early, both are gone.
  const merged = rewrite(G7_TESTS, new RegExp(`^\\}\\n\\n// [^\\n]*\\n\\n#\\[test\\]\\nfn ${stop[2]}\\(\\) \\{\\n`, "m"), "")
  expect(g7Of(merged(lifecycleSources()))).toEqual([missingRace(stop[0], G7_TESTS)])
  // An assertion of a helper is not one of the tests that call it.
  const helped = chain(
    edit(G7_TESTS, last[3], "nobody_holds(&bench, &key);"),
    appendSource(G7_TESTS, `fn nobody_holds(bench: &Bench, key: &ResourceKey) {\n    ${last[3].replace("&key", "key")}\n}`))
  expect(g7Of(helped(lifecycleSources()))).toEqual([missingRace(last[0], G7_TESTS)])
  const fn = "#[test]\nfn " + close[2]
  for (const attribute of ["#[ignore]", "#[cfg(windows)]"]) {
    expect(g7Of(edit(REGISTRY_TESTS, fn, attribute + "\n" + fn)(lifecycleSources())), attribute).toEqual([missingRace(close[0], REGISTRY_TESTS)])
  }
  const partly = edit(G7_TESTS, last[3], "#[cfg(windows)]\n    " + last[3])
  expect(g7Of(partly(lifecycleSources()))).toEqual([missingRace(last[0], G7_TESTS)])
  // Tests of a module nobody declares are never compiled.
  const undeclared = rewrite(REGISTRY, /^#\[cfg\(test\)\]\n#\[allow[^\n]*\nmod tests;\n/m, "")
  const ofRegistry = races.filter(row => row[1] === REGISTRY_TESTS)
  expect(g7Of(undeclared(lifecycleSources()))).toEqual(ofRegistry.map(row => missingRace(row[0], REGISTRY_TESTS)))
  const silent = edit(DESKTOP_MANIFEST, "[dependencies]\n", "[lib]\ntest = false\n\n[dependencies]\n")
  expect(g7Of(silent(lifecycleSources()))).toEqual(ofRegistry.map(row => missingRace(row[0], REGISTRY_TESTS)))
}, 20_000)

const HOST_USE_CASES = "apps/desktop/src/application"
const g8Of = (tree: Tree) => collectG8Violations(tree, rules).violations.map(item => item.message)
const lineOf = (tree: Tree, file: string, text: string) => tree.get(file)!.slice(0, tree.get(file)!.indexOf(text)).split("\n").length

test.if(hasRealWorkspace)("G8: every action of the seven real pages is acted on and each proof has a test of its own", () => {
  const { actions, tests, ...fixed } = checkG8(realSources(), rules)
  expect(fixed).toEqual({ entries: 7, proofs: 12 })
  expect(actions).toBeGreaterThanOrEqual(99)
  expect(tests).toBeGreaterThanOrEqual(12)
})

test.if(hasRealWorkspace)("G8: a real action that is not connected or not handled fails at its line", () => {
  const conversation = HOST_USE_CASES + "/conversation.rs"
  const refused = "ConversationAction::Attach => return Err(HostError::NotConnected(window)),"
  const disconnected = edit(conversation, "ConversationAction::Attach => return self.core.borrow_mut().attach_typed_file(window),", refused)(realSources())
  const at = `${conversation}:${lineOf(disconnected, conversation, refused)}`
  expect(g8Of(disconnected)).toEqual([`G8 ${at}: feature-action: FeatureAction::Attach of feature-conversation is answered with NotConnected`])
  expect(() => checkG8(disconnected, rules)).toThrow(`${at}: feature-action`)

  const unhandled = edit("features/account/src/lib.rs", "pub enum FeatureAction {", "pub enum FeatureAction {\n    Renew,")(realSources())
  expect(() => checkG8(unhandled, rules)).toThrow(/application\/account\.rs:\d+: feature-action: no arm acts on FeatureAction::Renew of feature-account/)
})

/** What the gate throws for `tree`, one message each; nothing when it passes. */
const g8Failures = (tree: Tree) => {
  try {
    checkG8(tree, rules)
    return []
  } catch (error) {
    return (error as Error).message.split("\n").slice(1).map(line => line.trim())
  }
}
/** One test of a gate file by the start of its name, up to its closing brace. */
const journeyOf = (name: string) => new RegExp(`^#\\[test\\]\\nfn ${name}\\w*\\(\\) \\{\\n[\\s\\S]*?^\\}\\n`, "m")
const G8_AREAS = ["account", "models", "conversation", "workspace", "customization", "automation", "settings"]
/** HC-05 is a scenario of its own, or the journey at the end of the entries. */
const HC05_SCENARIO = "tests/scenarios/hc05_full_journey.rs"
const hc05Of = (tree: Tree) => tree.has(HC05_SCENARIO) ? { file: HC05_SCENARIO, name: "" } : { file: G8_GATE.file, name: "one_user_goes_" }

test.if(hasRealWorkspace)("G8: each real entry and HC-05 is missed without its own test, whatever else visits the page", () => {
  for (const area of G8_AREAS) {
    const deleted = rewrite(G8_GATE.file, journeyOf(`the_${area}_entry_`), "")(realSources())
    expect(g8Failures(deleted), area).toEqual([expect.stringContaining(`proof: no test of its own proves that the ${area} page is opened in a real window and used from it`)])
  }
  const { file, name } = hc05Of(realSources())
  const deleted = rewrite(file, journeyOf(name), "")(realSources())
  expect(g8Failures(deleted)).toContainEqual(expect.stringMatching(/^G8 .*proof: no test of its own proves that one user goes from an own model/))
}, 20_000)

test.if(hasRealWorkspace)("G8: a real entry or HC-05 that returns before it asserts proves nothing", () => {
  const { file, name } = hc05Of(realSources())
  const journeys = [...G8_AREAS.map(area => [G8_GATE.file, `the_${area}_entry_`, `the ${area} page is opened`]), [file, name, "one user goes from an own model"]]
  for (const [file, name, settles] of journeys as Array<[string, string, string]>) {
    const early = rewrite(file, new RegExp(`^#\\[test\\]\\nfn ${name}\\w*\\(\\) \\{\\n`, "m"), "$&    return;\n")(realSources())
    expect(g8Failures(early), settles).toEqual([expect.stringMatching(/gate-test: \w+ may return early, and what follows proves nothing then$/), expect.stringContaining("proof: no test of its own proves that " + settles)])
  }
}, 20_000)

test.if(hasRealWorkspace)("G8: a real press, key or text box that is cut off on its way fails", () => {
  const accountPage = "features/account/src/lib.rs", input = HOST_USE_CASES + "/input.rs"
  const cases: Array<[string, Mutation, RegExp]> = [
    ["the wallet button is mapped to nothing", rewrite(accountPage, /^ *OPEN_WALLET_COMMAND => Some\(.*\n/m, ""), /no control and no key asks for FeatureAction::OpenWallet of feature-account/],
    ["the wallet is opened by doing nothing", rewrite(HOST_USE_CASES + "/account.rs", /AccountAction::OpenWallet \{ \.\. \} => return [^,]*,/, "AccountAction::OpenWallet { .. } => return Ok(()),"),
      /application\/account\.rs:\d+: feature-action: FeatureAction::OpenWallet of feature-account is answered with Ok and nothing is done/],
    ["the models surface draws another page", rewrite(HOST_USE_CASES + "/frame.rs", /Surface::Models => feature_models::view/, "Surface::Models => feature_account::view"), /surface-route: Surface::Models is answered with view of feature-account/],
    ["the models surface is pressed into another page", rewrite("apps/desktop/src/shell.rs", /shell\.host\.models_intent\(/, "shell.host.settings_intent("), /surface-route: Surface::Models is answered with settings_intent of feature-settings/],
    ["the composer drops what was chosen", rewrite(input, /if let Ime::Commit\(text\) = event \{(?=[^}]*ModelsAction::AppendDraft)/, "if let Ime::Disabled = event {"), /handle_ime does nothing with Ime::Commit in the text draft_focused finds/],
    ["the composer shows no composition", rewrite(input, /Ime::Preedit\(text, \.\.\) => Some\(\(!text\.is_empty\(\)\)\.then\(\|\| text\.clone\(\)\)\),/, "Ime::Preedit(..) => None,"), /handle_ime does nothing with Ime::Preedit in the text draft_focused finds/],
    ["the composer takes no characters", rewrite(input, /Key::Text\(text\) => Some\(ModelsAction::AppendDraft\(text\.clone\(\)\)\),/, "Key::Text(_) => None,"), /handle_key does nothing with Key::Text in the text draft_focused finds/],
    ["a text box is drawn as a group", rewrite("crates/codepuppy-ui/src/widgets.rs", /text_input\(&TextEdit::new\(content\), [^\n]*\)\n/, 'col().role("group")\n'), /Node::Textbox is drawn without a keyed text_input of Rune/],
  ]
  for (const [name, apply, expected] of cases) {
    expect(g8Failures(apply(realSources())), name).toContainEqual(expect.stringMatching(expected))
  }
  // Turning away what is no press of the page is not an action without effect.
  const foreign = rewrite(HOST_USE_CASES + "/account.rs", /(Some\(action\) => self\.account_action\(window, action\),\s*None => )Ok\(\(\)\)/, "$1Err(HostError::NotConnected(window))")
  expect(g8Failures(foreign(realSources()))).toEqual([])
}, 20_000)

test.if(hasRealWorkspace)("G8: the real journeys count only while their target runs, no test is skipped and each one asserts", () => {
  const automation = "#[test]\nfn the_automation_entry_"
  const cases: Array<[Mutation, RegExp | string]> = [
    [edit(G8_GATE.file, automation, "#[test]\n#[ignore]\nfn the_automation_entry_"), /c5_product_entrypoints_g8\.rs:\d+: gate-test: a gate test may not be #\[ignore\]d/],
    [edit(G8_GATE.file, automation, "#[cfg(unix)]\n#[test]\nfn the_automation_entry_"), "a gate test may not be compiled conditionally"],
    [edit(G8_GATE.file, "#[test]\nfn every_page_is_operated_by_keyboard", "fn every_page_is_operated_by_keyboard"), "proof: no test of its own proves that the keyboard reaches the controls"],
    [edit(DESKTOP_MANIFEST, `name = "${G8_GATE.target}"`, 'name = "elsewhere"'), `the test target ${G8_GATE.target} is not registered`],
    [tree => new Map([...tree].filter(([file]) => file !== G8_GATE.file)), "gate-test: the test file is missing"],
  ]
  for (const [apply, expected] of cases) expect(() => checkG8(apply(realSources()), rules), String(expected)).toThrow(expected)
})
