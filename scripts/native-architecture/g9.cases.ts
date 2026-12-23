// The G9 gate over this repository, and over this repository with one defect at a time. The one place that runs it is
// `packages/ui-mac/src/main/native-architecture.fast.test.ts`.
import { expect, test } from "bun:test"
import { AC03_PENDING, checkG9, collectG9Violations, type G9Check, type G9Options, readG9Options, SWITCH_AXES } from "./g9"

const real = readG9Options()
/** The same without the Rust sources, which only the checks that read them need. */
const light: G9Options = { ...real, files: new Map([...real.files].filter(([file]) => /Cargo\.(?:toml|lock)$/.test(file))) }
const pinned = real.inventory.source + "@" + real.policy.pins.opencode
const members = Object.values(real.policy.layers).flat()

type Mutation = (options: G9Options) => G9Options
const found = (mutate: Mutation, from = light) => collectG9Violations(mutate(from)).violations

/** The defect is reported by its own check, in these words, and by nothing that has no business with it. */
function expectOnly(mutate: Mutation, check: G9Check, message: string, name = message) {
  const violations = found(mutate)
  expect(violations.map(item => item.message).join("\n"), name).toContain("G9 " + check + ": " + message)
  expect(new Set(violations.map(item => item.check)), name).toEqual(new Set([check]))
  expect(() => checkG9(mutate(light)), name).toThrow("G9 " + check + ": " + message)
}

const manifest = (file: string, name?: string): Mutation => options => ({
  ...options, manifests: [...options.manifests, { file, raw: name ? `[package]\nname = "${name}"\nversion = "0.0.0"\n` : "[workspace]\nmembers = []\n" }],
})
/** Rewrites a file of the workspace, in the sources and among the manifests. */
const rewrite = (file: string, change: (raw: string) => string): Mutation => options => {
  const raw = options.files.get(file)
  const changed = change(raw ?? "")
  expect(changed, file).not.toBe(raw)
  const path = options.policy.workspace + "/" + file
  return {
    ...options, files: new Map(options.files).set(file, changed),
    manifests: options.manifests.map(item => item.file === path ? { file: path, raw: changed } : item),
  }
}
const source = (file: string, raw: string): Mutation => options => ({ ...options, files: new Map(options.files).set(file, raw) })
const native = (change: Record<string, unknown>): Mutation => options => {
  const rustWorkspaces = structuredClone(options.rustWorkspaces)
  Object.assign(rustWorkspaces.classes.engineNative, change)
  return { ...options, rustWorkspaces }
}
const both = (...mutations: Mutation[]): Mutation => options => mutations.reduce((current, mutate) => mutate(current), options)
/** Makes a locked package depend on another one. */
const locks = (name: string, dependency: string) => rewrite("Cargo.lock", raw =>
  raw.replace(new RegExp(`(name = "${name}"\\nversion = "[^"]+"\\n(?:source = "[^"]+"\\n)?(?:checksum = "[^"]+"\\n)?)dependencies = \\[`), `$1dependencies = [\n "${dependency}",`))
const locked = (name: string, dependencies: string[] = []) => rewrite("Cargo.lock", raw =>
  raw + `\n[[package]]\nname = "${name}"\nversion = "0.1.0"\ndependencies = [${dependencies.map(item => `"${item}"`).join(", ")}]\n`)

test("G9 holds for this repository", () => {
  const result = checkG9(real)
  expect(result).toMatchObject({ desktop: 23, classes: { desktop: 24, engineNative: 0 } })
  expect(result.sources).toBeGreaterThan(300)
  // What the tests below mutate is itself without a defect.
  expect(found(options => options)).toEqual([])
})

// ── the negative cases of rust-workspaces.json ──────────────────────────────────────────────

const NATIVE = ["packages/codepuppy-engine-native/Cargo.toml", "codepuppy-engine-native"] as const
const negatives: Record<string, Array<[Mutation, G9Check, string]>> = {
  "unknown-manifest": [
    [manifest("rogue-rust/Cargo.toml", "innocent-helper"), "manifest-classification",
      "unregistered Cargo manifest outside codepuppy-desktop: rogue-rust/Cargo.toml (package innocent-helper) is not in the pinned upstream inventory " + pinned],
    [manifest("packages/ai-rs/crates/opencode-ai-extra/Cargo.toml", "opencode-ai-extra"), "manifest-classification",
      "unregistered Cargo manifest outside codepuppy-desktop: packages/ai-rs/crates/opencode-ai-extra/Cargo.toml"],
    [manifest("codepuppy-desktop/crates/helper/Cargo.toml", "helper"), "manifest-classification",
      "unknown manifest codepuppy-desktop/crates/helper/Cargo.toml (package helper) is no registered member of codepuppy-desktop"],
  ],
  "upstream-impersonation": [
    [manifest("packages/sneaky/Cargo.toml", "opencode-ai"), "manifest-classification",
      "upstream impersonation: packages/sneaky/Cargo.toml (package opencode-ai) reuses an upstream package name that pinned " + pinned],
    [manifest("packages/desktop/Cargo.toml", "opencode-desktop"), "manifest-classification",
      "upstream impersonation: packages/desktop/Cargo.toml (package opencode-desktop) but pinned " + pinned + " declares a virtual workspace there"],
  ],
  "escaped-desktop-member": [
    [manifest("tools/settings/Cargo.toml", "feature-settings"), "manifest-classification",
      "native package outside codepuppy-desktop: tools/settings/Cargo.toml (package feature-settings) is an escaped desktop member"],
    [options => ({ ...options, manifests: options.manifests.filter(item => !item.file.endsWith("codepuppy-storage/Cargo.toml")) }), "manifest-classification",
      "desktop member codepuppy-storage has no manifest in codepuppy-desktop"],
    [manifest("codepuppy-desktop/crates/second-storage/Cargo.toml", "codepuppy-storage"), "manifest-classification",
      "codepuppy-desktop/crates/second-storage/Cargo.toml (package codepuppy-storage) repeats the member at codepuppy-desktop/crates/codepuppy-storage/Cargo.toml"],
  ],
  "native-name-wrong-path": [
    [manifest("crates/codepuppy-engine-native/Cargo.toml", NATIVE[1]), "manifest-classification",
      "crates/codepuppy-engine-native/Cargo.toml (package codepuppy-engine-native) exists while engineNative.registered=false"],
    [manifest(NATIVE[0], "engine-loader"), "manifest-classification",
      NATIVE[0] + " (package engine-loader) exists while engineNative.registered=false"],
    [manifest(...NATIVE), "manifest-classification", NATIVE[0] + " (package codepuppy-engine-native) exists while engineNative.registered=false"],
  ],
  "unregistered-loader": [
    [source("crates/codepuppy-engine/src/native.rs", 'pub fn load() {\n    let _ = unsafe { libloading::Library::new("sdk.node") };\n}\n'), "actual-loader",
      "codepuppy-desktop/crates/codepuppy-engine/src/native.rs:2 uses libloading"],
    [source("apps/desktop/src/native.rs", 'const MODULE: &str = "engine/codepuppy_engine_native.node";\n'), "actual-loader",
      'codepuppy-desktop/apps/desktop/src/native.rs:1 uses "engine/codepuppy_engine_native.node"'],
    // Behind #[cfg(test)] as well: no test may need what production must not have.
    [source("crates/codepuppy-platform/src/native.rs", "#[cfg(test)]\nfn load() {\n    dlopen();\n}\n"), "actual-loader",
      "codepuppy-desktop/crates/codepuppy-platform/src/native.rs:3 uses dlopen"],
    [rewrite("crates/codepuppy-platform/Cargo.toml", raw => raw.replace("[dependencies]", '[dependencies]\nlibloading = "0.8"')), "actual-loader",
      "crates/codepuppy-platform/Cargo.toml declares libloading"],
    [options => ({ ...options, nativeReferences: ["packages/ui-mac/engine/engine-embed.ts"] }), "actual-loader",
      "packages/ui-mac/engine/engine-embed.ts names codepuppy-engine-native while engineNative.registered=false: no loader is registered"],
    [native({ loader: "desktop" }), "manifest-classification", "rust-workspaces.json engineNative.loader is desktop, not managed-engine"],
  ],
  "transitive-engine-only-link": [
    [both(locks("codepuppy-settings", "engine-bridge"), locked("engine-bridge", ["opencode-ai"]), locked("opencode-ai")), "resolved-dependency-closure",
      "codepuppy-settings links engine-only opencode-ai via codepuppy-settings -> engine-bridge -> opencode-ai"],
    [both(locks("codepuppy-engine", "codepuppy-engine-native"), locked("codepuppy-engine-native")), "resolved-dependency-closure",
      "codepuppy-engine links engine-only codepuppy-engine-native via codepuppy-engine -> codepuppy-engine-native"],
    // Declared under another name and not locked yet.
    [rewrite("crates/codepuppy-models/Cargo.toml", raw => raw + '\n[target."cfg(unix)".dependencies]\nsdk = { package = "opencode-ai", version = "*" }\n'), "resolved-dependency-closure",
      "crates/codepuppy-models/Cargo.toml declares engine-only opencode-ai as sdk"],
    [rewrite("Cargo.lock", raw => raw.replace('name = "feature-models"', 'name = "feature-renamed"')), "resolved-dependency-closure",
      "Cargo.lock has no feature-models, so what it links is unknown"],
    [native({ desktopLink: true }), "manifest-classification", "rust-workspaces.json engineNative.desktopLink is true, not false"],
  ],
  "desktop-model-dispatch": ([
    ['const PATH: &str = "/v1/chat/completions";', "/chat/completions"],
    ['fn url(base: &str) -> String {\n    format!("{base}/chat/completions")\n}', "/chat/completions"],
    ['const PATH: &str = "/v1/messages?beta=true";', "/v1/messages"],
    ['const PATH: &str = "https://gateway.test/v1/responses";', "/v1/responses"],
    ['fn url(model: &str) -> String {\n    format!("/v1beta/models/{model}:streamGenerateContent?alt=sse")\n}', ":streamGenerateContent"],
    ['const PATH: &str = concat!("/v1/chat", "/completions");', "/chat/completions"],
  ] as const).map(([raw, path]) => [source("features/conversation/src/direct.rs", raw + "\n"), "desktop-model-dispatch",
    `codepuppy-desktop/features/conversation/src/direct.rs:${raw.includes("\n") ? 2 : 1} calls a model at ${path}`]),
}

for (const [name, fixtures] of Object.entries(negatives)) {
  test("G9 refuses " + name, () => {
    for (const [mutate, check, message] of fixtures) expectOnly(mutate, check, message)
  })
}

test("every negative case of rust-workspaces.json has a fixture here", () => {
  expect(Object.keys(negatives).sort()).toEqual([...real.rustWorkspaces.negativeCases].sort())
})

test("every desktop crate is a root of the closure", () => {
  for (const member of members) {
    const declares = both(locks(member, "opencode-ai"), locked("opencode-ai"))
    expect(found(declares).map(item => item.message), member).toContainEqual(expect.stringContaining(member + " links engine-only opencode-ai via " + member + " -> opencode-ai"))
  }
})

test("what the desktop may do is not refused", () => {
  const allowed = [
    'const PATHS: [&str; 4] = ["/v1/models", "/v1/cloud/jobs", "/v1/tools/web_search", "/v1/byok-catalog"];',
    'fn history(session: &str) -> String {\n    format!("/api/session/{session}/messages")\n}',
    "// The engine asks /v1/chat/completions, and codepuppy-engine-native does not exist.",
    // A test may play the model.
    '#[cfg(test)]\nmod tests {\n    const MODEL: &str = "/v1/chat/completions";\n}',
    // The path of the fence addon is handed to the engine, which loads it.
    'const FENCE: &str = "codepuppy_fence.node";',
  ]
  for (const raw of allowed) expect(found(source("crates/codepuppy-platform/src/allowed.rs", raw + "\n")), raw).toEqual([])
})

test("what is a test is told by #[cfg(test)], not by the name of a file", () => {
  const calls = 'const MODEL: &str = "/v1/chat/completions";\n'
  const root = "crates/codepuppy-cloud/src"
  const crate = (declaration: string, file: string) => both(
    source(root + "/lib.rs", "mod cloud;\n"), source(root + "/cloud.rs", declaration + "\n"), source(file, calls))
  const shipped: Array<[declaration: string, file: string]> = [
    ["mod route_test;", root + "/cloud/route_test.rs"],
    ["mod tests;", root + "/cloud/tests.rs"],
    ["pub(crate) mod tests { pub mod route; }", root + "/cloud/tests/route.rs"],
    ['#[path = "elsewhere_test.rs"]\nmod route;', root + "/elsewhere_test.rs"],
    // Compiled with a feature as well, so it may ship.
    ['#[cfg(any(test, feature = "fakes"))]\nmod route_test;', root + "/cloud/route_test.rs"],
    // Declared twice, once of them for good.
    ['#[cfg(test)]\nmod tests {\n    #[path = "../route_test.rs"]\n    mod again;\n}\n#[path = "cloud/route_test.rs"]\nmod route_test;', root + "/cloud/route_test.rs"],
    // Nothing says what it is.
    ["", root + "/cloud/route_test.rs"],
    ["", "crates/codepuppy-cloud/tests/route.rs"],
  ]
  for (const [declaration, file] of shipped) {
    expect(found(crate(declaration, file)).map(item => item.message), declaration + " " + file).toEqual(
      [`G9 desktop-model-dispatch: codepuppy-desktop/${file}:1 calls a model at /chat/completions: model requests leave through the managed engine only`])
  }
  const tests: Array<[declaration: string, file: string]> = [
    ["#[cfg(test)]\nmod route_test;", root + "/cloud/route_test.rs"],
    ["#[cfg(test)]\nmod played;", root + "/cloud/played.rs"],
    ["#[cfg(test)]\nmod tests {\n    mod route;\n}", root + "/cloud/tests/route.rs"],
    ["", "tests/support/candidate.rs"],
  ]
  for (const [declaration, file] of tests) expect(found(crate(declaration, file)), declaration + " " + file).toEqual([])
})

test("a registration must match in package, path, loader and link", () => {
  const registered = native({ registered: true })
  const classification = (mutate: Mutation) => found(mutate).filter(item => item.check !== "t12-evidence").map(item => item.message)
  expect(classification(both(registered, manifest(...NATIVE)))).toEqual([])
  expect(classification(registered)).toEqual(["G9 manifest-classification: engineNative.registered=true but there is no " + NATIVE[0]])
  for (const [file, name] of [["crates/codepuppy-engine-native/Cargo.toml", NATIVE[1]], [NATIVE[0], "engine-loader"]] as const) {
    expect(classification(both(registered, manifest(file, name)))).toContain(
      `G9 manifest-classification: ${file} (package ${name}) is not the registered pair ${NATIVE[1]} @ ${NATIVE[0]}`)
  }
  for (const [key, value] of Object.entries({ candidatePackage: "engine-native", candidateManifest: "packages/x/Cargo.toml", loader: "desktop", desktopLink: true })) {
    expect(classification(both(native({ registered: true, [key]: value }), manifest(...NATIVE))).join("\n")).toContain("engineNative." + key + " is " + value)
  }
  // The receipt of the time before does not speak for a registered module.
  expect(found(both(registered, manifest(...NATIVE))).map(item => item.message)).toEqual(
    ["G9 t12-evidence: the receipt was written with engineNative.registered=false and it is true"])
})

test("the pins of OpenCode and Rune are one each", () => {
  const { opencode, rune, runeGit } = real.policy.pins
  const other = "0".repeat(40)
  const pin = (change: Partial<G9Options["policy"]["pins"]>): Mutation => options => ({ ...options, policy: { ...options.policy, pins: { ...options.policy.pins, ...change } } })
  const messages = (mutate: Mutation) => found(mutate).map(item => item.message).join("\n")
  expect(messages(pin({ opencode: "v2.6.7" }))).toContain("G9 source-ownership: pins.opencode is no full commit id: v2.6.7")
  expect(messages(pin({ opencode: other }))).toContain(`G9 source-ownership: upstream-rust-inventory.json is of ${pinned} but architecture.json pins anomalyco/opencode@${other}`)
  expect(messages(pin({ opencode: other }))).toContain(`G9 t12-evidence: upstream.revision is "${opencode}", not "${other}"`)
  expectOnly(rewrite("Cargo.toml", raw => raw.replace(rune, other)), "source-ownership", `Cargo.toml takes rune from ${runeGit}@${other}`)
  expectOnly(rewrite("crates/codepuppy-ui/Cargo.toml", raw => raw + `\n[dev-dependencies.look]\npackage = "rune-kit-core"\ngit = "${runeGit}"\nbranch = "main"\n`),
    "source-ownership", `crates/codepuppy-ui/Cargo.toml takes look from ${runeGit}@main`)
  // One of the two revisions a lockfile writes is not enough, for any crate of that repository, whatever its name.
  expectOnly(rewrite("Cargo.lock", raw => raw.replace("#" + rune, "#" + other)), "source-ownership", "Cargo.lock resolves procwatch to git+" + runeGit)
  expectOnly(rewrite("Cargo.lock", raw => raw + '\n[[package]]\nname = "rune-local"\nversion = "0.1.0"\n'), "source-ownership", "Cargo.lock resolves rune-local to a local path")
})

// ── the T12 receipt ─────────────────────────────────────────────────────────────────────────

/** Sets one value of the receipt, `undefined` takes it away. */
const receipt = (path: string, value: unknown): Mutation => options => {
  const document = JSON.parse(options.evidence.raw!)
  const keys = path.split(".")
  const last = keys.pop()!
  const holder = keys.reduce((current, key) => current[key], document)
  expect(Object.hasOwn(holder, last), path).toBe(true)
  if (value === undefined) delete holder[last]
  else holder[last] = value
  return { ...options, evidence: { ...options.evidence, raw: JSON.stringify(document) } }
}

test("a missing, broken or outdated receipt is refused", () => {
  const raw = (raw: string | undefined): Mutation => options => ({ ...options, evidence: { ...options.evidence, raw } })
  expectOnly(raw(undefined), "t12-evidence", "there is no docs/verification/2026-12-22-t12-rust-ai-sdk-g9/t12-evidence.json; run bun scripts/native-sdk-probe/verify-t12.ts")
  expectOnly(raw("{"), "t12-evidence", "docs/verification/2026-12-22-t12-rust-ai-sdk-g9/t12-evidence.json is no JSON")
  for (const empty of ["{}", "[]", "null"]) expectOnly(raw(empty), "t12-evidence", "ac03Status claims undefined")
  const client = "scripts/native-sdk-probe/t12-client.rs"
  expect(Object.keys(real.evidence.harness)).toContain(client)
  expectOnly(options => ({ ...options, evidence: { ...options.evidence, harness: { ...options.evidence.harness, [client]: "0" } } }),
    "t12-evidence", client + " changed after the receipt was written")
  expectOnly(receipt("harness", {}), "t12-evidence", client + " changed after the receipt was written")
})

test("every route, refusal and cancellation left exactly once", () => {
  const calls = ["platformGateway", "customEndpoint", "cancellation.midStream", "cancellation.beforeHeaders",
    ...["anthropic", "google"].flatMap(provider => ["explicitKey", "authNone", "status429", "status503"].map(call => `byok.${provider}.${call}`))]
  for (const call of calls) {
    const path = "scenarios." + call
    for (const count of [0, 2, "1"]) {
      expectOnly(receipt(path + ".outboundRequests", count), "t12-evidence", `${path}.outboundRequests is ${JSON.stringify(count)}, not 1`)
    }
    expectOnly(receipt(path, undefined), "t12-evidence", `${path}.outboundRequests is undefined, not 1`)
  }
})

test("a receipt of another route, another refusal or no tool input is refused", () => {
  const custom = "POST /lab/v1/chat/completions"
  const routes: Array<[path: string, route: string, other: string]> = [
    ["platformGateway", "POST /v1/chat/completions", "POST /v1/responses"],
    ["byok.anthropic.explicitKey", "POST /v1/messages?beta=true", "POST /v1/messages"],
    ["byok.google.explicitKey", "POST /v1beta/models/gemini-2.5-flash:streamGenerateContent?alt=sse", "POST /v1beta/models/gemini-2.5-flash:generateContent"],
    // The prefix of the user's own server is part of its address.
    ["customEndpoint", custom, "POST /v1/chat/completions"],
  ]
  for (const [call, route, other] of routes) {
    expectOnly(receipt(`scenarios.${call}.request`, other), "t12-evidence", `scenarios.${call}.request is "${other}", not "${route}"`)
    expectOnly(receipt(`scenarios.${call}.sdkSends`, 2), "t12-evidence", `scenarios.${call}.sdkSends is 2, not 1`)
  }
  for (const count of [0, -1, "1", null, undefined]) {
    expectOnly(receipt("scenarios.platformGateway.toolInputDeltas", count), "t12-evidence", "scenarios.platformGateway.toolInputDeltas counts no part of a tool's input")
  }
  for (const provider of ["anthropic", "google"]) {
    for (const [refusal, other] of [[429, 503], [503, 429]] as const) {
      const at = `scenarios.byok.${provider}.status${refusal}.status`
      for (const status of [other, 200, String(refusal)]) expectOnly(receipt(at, status), "t12-evidence", `${at} is ${JSON.stringify(status)}, not ${refusal}`)
    }
  }
})

test("a receipt with a wrong observation is refused", () => {
  const wrong: Array<[string, unknown]> = [
    ["upstream.revision", "0".repeat(40)],
    ["upstream.packagesOutsideUpstreamLock", 1],
    ["transport.kind", "memory"],
    ["transport.sendsToOtherHosts", 1],
    ["scenarios.platformGateway.correlationIdOnTheWire", false],
    ["scenarios.platformGateway.credentialOnTheWire", false],
    ["scenarios.byok.anthropic.explicitKey.ambientKeyOnTheWire", true],
    ["scenarios.byok.google.authNone.credentialOnTheWire", true],
    ["scenarios.cancellation.midStream.serverObservedDisconnectBeforeChunk2", false],
    ["scenarios.cancellation.midStream.leakedSockets", 1],
    ["scenarios.cancellation.beforeHeaders.leakedTasks", 1],
    ["scenarios.reversal.outboundRequestsPerTurn", 2],
    ["scenarios.reversal.duplicateTurnRequests", 3],
    ["scenarios.customEndpoint.answeredWith", 404],
    ["scenarios.byok.google.status503.answeredWith", 429],
    ["scenarios.cancellation.midStream.request", "POST /v1/chat/completions"],
    ["controls.wrongRoute.answeredWith", 200],
    ["controls.twoCalls.outboundRequests", 1],
    ["controls.keyFromEnvironment.ambientKeyOnTheWire", false],
    ["controls.heldWithoutCancel.serverObservedDisconnect", true],
  ]
  for (const [path, value] of wrong) expectOnly(receipt(path, value), "t12-evidence", `${path} is ${JSON.stringify(value)}, not `)
  expectOnly(receipt("scenarios.customEndpoint.usage", { input: 25, output: 3 }), "t12-evidence", "scenarios.customEndpoint.usage lacks input, output or total tokens")
  expectOnly(receipt("codepuppyRevision", "HEAD"), "t12-evidence", "codepuppyRevision is no full commit id")
  expectOnly(receipt("scenarios.customEndpoint.authorization", "Bearer something"), "t12-evidence", "the receipt contains a credential instead of <redacted>")
})

test("AC-03 stays pending until production is switched", () => {
  for (const claim of ["production-switched", "passed", "", null]) {
    expectOnly(receipt("ac03Status", claim), "t12-evidence",
      `ac03Status claims ${JSON.stringify(claim)} while engineNative.registered=false: production still calls models through TypeScript, so it is ${AC03_PENDING}`)
  }
  expectOnly(receipt("scenarios.reversal.engineNativeRegistered", true), "t12-evidence", "the receipt was written with engineNative.registered=true and it is false")
  expectOnly(receipt("capabilityInventory.switchAllowed", true), "t12-evidence", "the inventory allows a switch with open gaps")
})

test("the capability inventory answers all six axes with a source line", () => {
  for (const axis of SWITCH_AXES) {
    expectOnly(receipt("capabilityInventory.axes." + axis, undefined), "t12-evidence", "the capability inventory answers ")
    for (const cited of [[], ["it should support this"], ["packages/core/src/session/runner/step.ts"]]) {
      expectOnly(receipt(`capabilityInventory.axes.${axis}.target`, cited), "t12-evidence", `capability axis ${axis} cites no file:line for target`)
    }
  }
})
