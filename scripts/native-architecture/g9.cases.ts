// The G9 gate over this repository, and over this repository with one defect at a time. The one place that runs it is
// `packages/ui-mac/src/main/native-architecture.fast.test.ts`.
import { expect, test } from "bun:test"
import { LOADER, type NativeModule } from "./engine-native"
import { AC03_PENDING, AXIS_BROKEN, checkG9, collectG9Violations, type G9Check, type G9Options, readG9Options, SWITCH_AXES, T12_ASKED, T12_EVIDENCE } from "./g9"

const real = readG9Options()
/** The same without the Rust sources, which only the checks that read them need, and with the module registered as the design has it. */
const light: G9Options = { ...real, rustWorkspaces: { ...real.rustWorkspaces, classes: { ...real.rustWorkspaces.classes, engineNative: { ...real.rustWorkspaces.classes.engineNative, registered: true } } }, files: new Map([...real.files].filter(([file]) => /Cargo\.(?:toml|lock)$/.test(file))) }
const pinned = real.inventory.source + "@" + real.policy.pins.opencode
const members = Object.values(real.policy.layers).flat()

type Mutation = (options: G9Options) => G9Options
const found = (mutate: Mutation, from = light) => collectG9Violations(mutate(from)).violations
const messages = (mutate: Mutation) => found(mutate).map(item => item.message).join("\n")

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
function both(...mutations: Mutation[]): Mutation {
  return options => mutations.reduce((current, mutate) => mutate(current), options)
}
/** Makes a locked package depend on another one. */
const locks = (name: string, dependency: string) => rewrite("Cargo.lock", raw =>
  raw.replace(new RegExp(`(name = "${name}"\\nversion = "[^"]+"\\n(?:source = "[^"]+"\\n)?(?:checksum = "[^"]+"\\n)?)dependencies = \\[`), `$1dependencies = [\n "${dependency}",`))
const locked = (name: string, dependencies: string[] = []) => rewrite("Cargo.lock", raw =>
  raw + `\n[[package]]\nname = "${name}"\nversion = "0.1.0"\ndependencies = [${dependencies.map(item => `"${item}"`).join(", ")}]\n`)

test("G9 holds for this repository", () => {
  const result = checkG9(real)
  expect(result).toMatchObject({ desktop: 23, classes: { desktop: 24, engineNative: 1 } })
  expect(result.sources).toBeGreaterThan(300)
  // What the tests below mutate is itself without a defect.
  expect(found(options => options)).toEqual([])
})

// ── the negative cases of rust-workspaces.json ──────────────────────────────────────────────

const NATIVE = ["packages/codepuppy-engine-native/Cargo.toml", "codepuppy-engine-native"] as const
/** The manifest of the module as another package or as nothing. */
const nativeManifest = (raw?: string): Mutation => options => ({
  ...options, manifests: options.manifests.flatMap(item => item.file !== NATIVE[0] ? [item] : raw === undefined ? [] : [{ ...item, raw }]),
})
const module = (change: (native: NativeModule) => Partial<NativeModule>): Mutation => options => ({ ...options, native: { ...options.native, ...change(options.native) } })
/** One more file that ships, or another text of one that does. */
const names = (file: string, text: string): Mutation => module(({ sources }) => ({ sources: new Map(sources).set(file, text) }))
/** The time before the registration, with nothing of the module but what a case adds. */
const unregistered = both(native({ registered: false }), nativeManifest(), module(() => ({ sources: new Map() })))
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
      `crates/codepuppy-engine-native/Cargo.toml (package codepuppy-engine-native) is not the registered pair ${NATIVE[1]} @ ${NATIVE[0]}`],
    [nativeManifest('[package]\nname = "engine-loader"\nversion = "0.0.0"\n'), "manifest-classification",
      `${NATIVE[0]} (package engine-loader) is not the registered pair ${NATIVE[1]} @ ${NATIVE[0]}`],
    [nativeManifest(), "manifest-classification", "engineNative.registered=true but there is no " + NATIVE[0]],
    [both(unregistered, manifest(...NATIVE)), "manifest-classification", NATIVE[0] + " (package codepuppy-engine-native) exists while engineNative.registered=false"],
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
    [both(unregistered, names("packages/ui-mac/engine/engine-embed.ts", 'import "codepuppy-engine-native"')), "actual-loader",
      "packages/ui-mac/engine/engine-embed.ts names codepuppy-engine-native while engineNative.registered=false: no loader is registered"],
    // Registered, it still has one loader, and one way into an engine.
    [names("packages/ui-mac/engine/engine-embed.ts", 'import "codepuppy-engine-native"'), "actual-loader",
      "packages/ui-mac/engine/engine-embed.ts names codepuppy-engine-native: only the build of the managed engine takes it in"],
    [names("codepuppy-desktop/apps/desktop/build.rs", 'const MODULE: &str = "codepuppy_engine_native";'), "actual-loader",
      "codepuppy-desktop/apps/desktop/build.rs names codepuppy-engine-native: only the build of the managed engine takes it in"],
    [names("packages/codepuppy-engine-native/engine/second.ts", 'process.dlopen(module, "codepuppy-engine-native.node")'), "actual-loader",
      "packages/codepuppy-engine-native/engine/second.ts loads modules by itself: only " + LOADER + " does"],
    [names("packages/ext/scripts/build-engine.ts", 'import { rustAiSdk } from "../../codepuppy-engine-native/engine/vite"\ncopy("codepuppy-engine-native.node")'), "actual-loader",
      "packages/ext/scripts/build-engine.ts takes in more of codepuppy-engine-native than its plugin codepuppy-engine-native/engine/vite"],
    [names(LOADER, 'export const native = require("codepuppy-engine-native-from-elsewhere")'), "actual-loader",
      LOADER + " does not open codepuppy-engine-native.node exactly once, so the managed engine has no loader for it"],
    [module(({ sources }) => ({ sources: new Map([...sources].filter(([file]) => file !== LOADER)) })), "actual-loader",
      LOADER + " does not open codepuppy-engine-native.node exactly once"],
    [module(({ owned }) => ({ owned: owned.filter(name => name !== NATIVE[1]) })), "source-ownership",
      "scripts/north-star-guard.sh does not list codepuppy-engine-native as a package of ours"],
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
  for (const [key, value] of Object.entries({ candidatePackage: "engine-native", candidateManifest: "packages/x/Cargo.toml", loader: "desktop", desktopLink: true })) {
    expect(found(native({ [key]: value })).map(item => item.message).join("\n")).toContain("engineNative." + key + " is " + value)
  }
  // Nothing of the module, and no registration, is no defect.
  expect(found(unregistered)).toEqual([])
  // The build of an engine takes the module in through its plugin.
  expect(found(names("packages/ext/scripts/build-engine.ts", 'import { rustAiSdk } from "../../codepuppy-engine-native/engine/vite"'))).toEqual([])
})

test("the pins of OpenCode and Rune are one each", () => {
  const { opencode, rune, runeGit } = real.policy.pins
  const other = "0".repeat(40)
  const pin = (change: Partial<G9Options["policy"]["pins"]>): Mutation => options => ({ ...options, policy: { ...options.policy, pins: { ...options.policy.pins, ...change } } })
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
const receipt = (path: readonly string[], value: unknown): Mutation => options => {
  const document = JSON.parse(options.evidence.raw!)
  const last = path.at(-1)!
  const holder = path.slice(0, -1).reduce((current, key) => current[key], document)
  expect(Object.hasOwn(holder, last), path.join(".")).toBe(true)
  if (value === undefined) delete holder[last]
  else holder[last] = value
  return { ...options, evidence: { ...options.evidence, raw: JSON.stringify(document) } }
}
const refused = (path: string[], value: unknown, message: string) => expectOnly(receipt(path, value), "t12-evidence", message)

test("a missing, broken or outdated receipt is refused", () => {
  const raw = (raw: string | undefined): Mutation => options => ({ ...options, evidence: { ...options.evidence, raw } })
  expectOnly(raw(undefined), "t12-evidence", `there is no ${T12_EVIDENCE}; run bun scripts/native-sdk-probe/verify-t12.ts`)
  expectOnly(raw("{"), "t12-evidence", T12_EVIDENCE + " is no JSON")
  for (const empty of ["{}", "[]", "null"]) expectOnly(raw(empty), "t12-evidence", "ac03Status claims undefined")
  // The adapter, the crate and the harness each make it another receipt; the command for real providers and the tests do not.
  const inputs = Object.keys(real.evidence.inputs)
  for (const file of ["packages/codepuppy-engine-native/engine/text-operations.ts", "packages/codepuppy-engine-native/src/node_api.rs", "packages/codepuppy-engine-native/Cargo.lock", "scripts/native-sdk-probe/verify-t12.ts"]) {
    expect(inputs).toContain(file)
    expectOnly(options => ({ ...options, evidence: { ...options.evidence, inputs: { ...options.evidence.inputs, [file]: "0" } } }),
      "t12-evidence", file + " changed after the receipt was written")
  }
  expect(inputs.filter(file => /\/(live|test)\//.test(file))).toEqual([])
  refused(["inputs"], {}, "scripts/native-sdk-probe/verify-t12.ts changed after the receipt was written")
})

test("every turn of every route asked the model exactly as often as it should, in both engines", () => {
  const turns = Object.entries(T12_ASKED).map(([turn, answers]): [string[], readonly (number | null)[]] => [["turns", turn], answers])
  /** One defect in every turn at once: each has to be named, and nothing else. */
  const inEach = (key: string[], change: (answers: readonly (number | null)[]) => unknown, only: (turn: string) => boolean = () => true) => {
    const wrong = turns.filter(([place]) => only(place[1]!)).map(([place, answers]) => [[...place, ...key], change(answers), key.at(-1) === "answeredWith" ? answers : key.at(-1) === "hungUp" ? [true] : true] as const)
      .filter(([, value, wanted]) => JSON.stringify(value) !== JSON.stringify(wanted))
    expect(wrong.length).toBeGreaterThan(0)
    expect(found(both(...wrong.map(([place, value]) => receipt(place, value)))).map(item => item.message).sort()).toEqual(
      wrong.map(([place, value, wanted]) => `G9 t12-evidence: ${place.join(".")} is ${JSON.stringify(value)}, not ${JSON.stringify(wanted)}`).sort())
  }
  for (const build of ["native267", "native267RustAi"]) {
    inEach([build, "answeredWith"], answers => [...answers, 200])
    inEach([build, "answeredWith"], answers => answers.slice(1))
    inEach([build, "answeredWith"], answers => answers.map(() => 500))
    inEach([build, "keyed"], () => false)
    inEach([build, "hungUp"], () => [false], turn => turn.includes(": cancelled "))
  }
  inEach(["same"], () => false)
  refused(["turns", "custom: text"], undefined, "turns.custom: text.native267.answeredWith is undefined, not [200]")
})

test("a receipt with a wrong observation is refused", () => {
  const wrong: Array<[string[], unknown]> = [
    [["upstream", "revision"], "0".repeat(40)],
    [["upstream", "packagesOutsideUpstreamLock"], 1],
    [["transport", "kind"], "memory"],
    [["transport", "sendsToOtherHosts"], 1],
    [["builds", "native267", "sdkMode"], "rust"],
    [["builds", "native267", "module"], "assets/codepuppy-engine-native.node"],
    [["builds", "native267RustAi", "sdkMode"], "ts"],
    [["builds", "native267RustAi", "module"], null],
    // A step that went another way than through the module, and one that was asked twice.
    [["builds", "native267RustAi", "stepsAsked"], 107],
    [["builds", "native267RustAi", "stepsAsked"], 109],
    [["builds", "native267RustAi", "stepsNotClosed"], 1],
    [["builds", "native267RustAi", "requests"], 103],
    [["builds", "native267RustAi", "requestsElsewhere"], 1],
    [["builds", "native267RustAi", "withoutKey", "requests"], 1],
    // Run on another engine or another Node than the one that ships, or blind to what goes elsewhere.
    [["builds", "native267RustAi", "runtime", "engineVersion"], "2.2.5"],
    [["builds", "native267RustAi", "runtime", "modules"], "127"],
    [["builds", "native267RustAi", "runtime", "electron"], "42.7.0"],
    [["builds", "native267RustAi", "seenElsewhere"], []],
    [["builds", "native267RustAi", "withoutKey", "error"], null],
    // It did not start, but nobody knows why.
    [["withoutTheModule", "noModule", "says"], null],
    [["withoutTheModule", "noCargo", "says"], null],
    [["steps", "proof"], "failed"],
    [["steps", "reversal", "sumIsRight"], false],
    [["crossing", "native267RustAi", "givesBackTheAnswers"], []],
    [["withoutTheModule", "noModule", "started"], true],
    [["withoutTheModule", "noModule", "requests"], 1],
    [["withoutTheModule", "noCargo", "built"], true],
    [["crossing", "native267", "sameNextRequest"], ["platform", "byok"]],
    [["sideBySide", "stepsNotClosed"], 2],
  ]
  for (const [path, value] of wrong) refused(path, value, `${path.join(".")} is ${JSON.stringify(value)}, not `)
  refused(["builds", "native267RustAi", "runtime", "node"], "22.17.0", `builds.native267RustAi.runtime.node is "22.17.0", not the standalone Node 24`)
  refused(["clientCertificate", "native267"], undefined, "clientCertificate.native267 says nothing of a request with a client certificate")
  expect(messages(receipt(["sideBySide", "comparisons"], 0))).toContain("G9 t12-evidence: sideBySide.comparisons compares nothing")
  refused(["sideBySide", "equal"], 0, "sideBySide.equal is 0 of ")
  refused(["codepuppyRevision"], "HEAD", "codepuppyRevision is no full commit id")
  refused(["host"], "Bearer something", "the receipt contains a credential")
})

test("a receipt without the results of a turn, or with those of another one, is refused", () => {
  const tool = ["turns", "platform: tool and next step", "native267RustAi"]
  for (const tokens of [undefined, [], [[243, 14]], [[243, 14], [0, 5]]])
    expect(messages(receipt([...tool, "tokens"], tokens))).toContain(`G9 t12-evidence: turns.platform: tool and next step.native267RustAi.tokens is ${JSON.stringify(tokens)}, not what 2 answers used`)
  refused([...tool, "tokens"], [[243, 14], [276, 6]], "turns.platform: tool and next step used other tokens in one engine than in the other")
  refused([...tool, "hooks"], 3, "turns.platform: tool and next step.native267RustAi.hooks is 3, not 4")
  refused(["turns", "byok: a tool that has to be approved", "native267", "asked"], [], `turns.byok: a tool that has to be approved.native267.asked is [], not ["shell"]`)
  refused(["turns", "custom: 401", "native267RustAi", "error"], "provider.unknown", `turns.custom: 401.native267RustAi.error is "provider.unknown", not "provider.auth"`)
  refused(["turns", "custom: cancelled in the answer", "native267RustAi", "outcome"], "succeeded", `turns.custom: cancelled in the answer.native267RustAi.outcome is "succeeded", not "interrupted"`)
})

test("AC-03 stays pending until production is switched", () => {
  for (const claim of ["production-switched", "passed", "", null]) {
    refused(["ac03Status"], claim, `ac03Status claims ${JSON.stringify(claim)}, but production still calls models through TypeScript, so it is ${AC03_PENDING}`)
  }
  refused(["capabilityInventory", "switchAllowed"], true, "the inventory allows a switch with open gaps")
})

test("each of the six axes is proven, was seen to fail and cites its source", () => {
  for (const axis of SWITCH_AXES) {
    refused(["switchAxes", axis], undefined, "the receipt proves ")
    refused(["switchAxes", axis, "isolatedProof"], "failed", `switchAxes.${axis}.isolatedProof is "failed", not "passed"`)
    const broken = ["switchAxes", axis, "reversal", "fails"]
    refused(broken, [], `no check of its own failed on platform, byok, custom when switch axis ${axis} was broken on purpose`)
    // The check has to fail on each route, and what another check says is no proof.
    refused(broken, [`platform: ${AXIS_BROKEN[axis]}`, `custom: ${AXIS_BROKEN[axis]}`], `no check of its own failed on byok when switch axis ${axis} was broken on purpose`)
    const other = SWITCH_AXES[(SWITCH_AXES.indexOf(axis) + 1) % SWITCH_AXES.length]!
    refused(broken, JSON.parse(real.evidence.raw!).switchAxes[other].reversal.fails, `no check of its own failed on `)
    refused(["capabilityInventory", "axes", axis], undefined, "the capability inventory answers ")
    for (const cited of [[], ["it should support this"], ["packages/core/src/session/runner/step.ts"]]) {
      refused(["capabilityInventory", "axes", axis, "target"], cited, `capability axis ${axis} cites no file:line for target`)
    }
  }
  refused(["steps", "reversal", "fails"], ["byok: text: the module was asked 1 times more"], "no check of its own failed on platform when the way of a step through the module was broken on purpose")
})
