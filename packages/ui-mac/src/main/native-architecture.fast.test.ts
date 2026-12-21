import { expect, test } from "bun:test"
import { existsSync } from "node:fs"
import { join } from "node:path"
import architecture from "../../../../scripts/native-architecture/baseline/architecture.json"
import catalog from "../../../../scripts/native-architecture/baseline/contracts.json"
import {
  checkManifests,
  checkPolicy,
  checkRepoManifestLocations,
  readWorkspaceSources,
} from "../../../../scripts/native-architecture/rules"
import { layoutPaths } from "./user-data-layout"

const rules = checkPolicy(architecture, catalog.contracts)
const repoRoot = join(import.meta.dir, "../../../..")
const realWorkspaceRoot = join(repoRoot, architecture.workspace)
const crates = [...rules.layers.keys()]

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
]

function proveGate(tree: Tree) {
  expect(() => checkManifests(tree, rules, { requireCompleteWorkspace: true })).not.toThrow()
  expect(mutations.length).toBe(12)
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
