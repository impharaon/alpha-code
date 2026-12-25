// Which build a candidate is: chosen once, and then said alike by its manifest, by the engine that runs and by what the model gets.
// The one place that runs it is `scripts/native-architecture/gates.fast.test.ts`.
import { expect, test } from "bun:test"
import { BUILDS, ENGINE_VERSION, chooseBuild, manifestProblems, runningProblems, smokeProblems, turnProblems, type BuildId, type RunningEngine, type SeenRequest } from "./builds"
import { ENGINE_DIRECTORY, RUST_SDK_MODULE, WATCHER_MODULE, forbiddenContents, versionProblems } from "./candidate"
import { NODE_VERSION } from "./node-runtime"
import type { RuntimeManifest } from "./sbom"

const NATIVE = RUST_SDK_MODULE
const SYSTEM = "/usr/lib/libSystem.B.dylib"

/** A build that holds, in the form of what `driveEngine` saw of one: its manifest, its process and its requests. */
function built(buildId: BuildId) {
  const rust = BUILDS[buildId] === "rust"
  const files = ["node/bin/node", "sidecar.js", "engine.mjs", "codepuppy-fence/codepuppy_fence.node", WATCHER_MODULE, ...(rust ? [NATIVE] : [])]
  const manifest: RuntimeManifest = {
    schemaVersion: 2, version: "0.4.0", buildId, sdkMode: BUILDS[buildId], sourceCommit: "0".repeat(40), node: NODE_VERSION, engine: ENGINE_VERSION,
    files: files.map((path) => ({ path, bytes: 1, sha256: "0".repeat(64) })),
    repaired: [{ path: WATCHER_MODULE, from: "@parcel/watcher@2.5.1", patch: "1".repeat(64), sha256: "0".repeat(64) }],
    components: [{ type: "application", "bom-ref": "service:uv", name: "uv", version: "0.13.10" }],
  }
  const running: RunningEngine = {
    program: "node/bin/node", node: NODE_VERSION, electron: null, entry: "sidecar.js",
    mark: { buildId, sdkMode: BUILDS[buildId], engine: ENGINE_VERSION, module: "engine.mjs" },
    libraries: [SYSTEM, "codepuppy-fence/codepuppy_fence.node", ...(rust ? [NATIVE] : [])],
    asked: rust ? 1 : null,
  }
  const request: SeenRequest = { request: "POST /v1/chat/completions", userAgent: `opencode/latest/${ENGINE_VERSION}/desktop` }
  return { manifest, running, requests: [request] }
}
const [ts, rust] = [built("native267"), built("native267RustAi")]

test("only the build that is asked for by its name uses the Rust SDK, whatever the environment says", () => {
  const tree = { engine: ENGINE_VERSION, rustSdk: true }
  const before = { ...process.env }
  Object.assign(process.env, { CODEPUPPY_SDK_MODE: "rust", CODEPUPPY_BUILD: "native267RustAi", SDK_MODE: "rust" })
  try {
    expect([undefined, "native267", "native267RustAi"].map((asked) => BUILDS[chooseBuild(asked, tree)])).toEqual(["ts", "ts", "rust"])
  } finally {
    process.env = before
  }
  for (const asked of ["", "rust", "legacy267", "optimizedLegacy", "toString"]) expect(() => chooseBuild(asked, tree), asked).toThrow("--build is one of native267, native267RustAi")
})

test("nothing is built on another engine, or with a Rust SDK that is not there", () => {
  for (const asked of [undefined, "native267RustAi"]) expect(() => chooseBuild(asked, { engine: "2.2.5", rustSdk: true })).toThrow("made of OpenCode 2.6.7, and this tree has 2.2.5")
  expect(() => chooseBuild("native267RustAi", { engine: ENGINE_VERSION, rustSdk: false })).toThrow("needs the Rust AI SDK")
})

test("a manifest names its build, and one that does not is refused", () => {
  for (const { manifest } of [ts, rust]) expect(manifestProblems(manifest)).toEqual([])
  const refused: [string, object | null | undefined, string][] = [
    ["none", undefined, "version undefined"],
    ["an older one", { ...ts.manifest, schemaVersion: 1 }, "version 1"],
    ["no build", { ...ts.manifest, buildId: undefined }, "names the build undefined"],
    ["another build", { ...ts.manifest, buildId: "legacy267" }, "names the build legacy267"],
    ["no word of the services", { ...ts.manifest, components: [] }, "does not say what the services"],
    ["no mode", { ...ts.manifest, sdkMode: undefined }, "asks models through undefined"],
    ["the other mode", { ...ts.manifest, sdkMode: "rust" }, "asks models through rust"],
    ["the other mode of the other build", { ...rust.manifest, sdkMode: "ts" }, "asks models through ts"],
    ["another engine", { ...ts.manifest, engine: "2.2.5" }, "made of OpenCode 2.2.5"],
    ["another Node", { ...ts.manifest, node: "22.22.3" }, `runs on Node 22.22.3, and Node ${NODE_VERSION} is the one`],
    ["no Node", { ...ts.manifest, node: undefined }, "runs on Node undefined"],
    ["no version", { ...ts.manifest, version: "" }, "names no version"],
    ["the ready-made file watcher", { ...ts.manifest, repaired: [] }, "the file watcher of native267 is not the one we built"],
    ["another file watcher than the one we built", { ...ts.manifest, repaired: [{ ...ts.manifest.repaired[0], sha256: "2".repeat(64) }] }, "the file watcher of native267 is not the one we built"],
    ["a Rust build without its module", { ...rust.manifest, files: ts.manifest.files }, "the files of native267RustAi lack the module"],
    ["the module in the other build", { ...ts.manifest, files: rust.manifest.files }, "the files of native267 hold the module"],
    ["the module at another place", { ...rust.manifest, files: [...ts.manifest.files, { path: "codepuppy-engine-native/codepuppy_engine_native.node", bytes: 1, sha256: "0".repeat(64) }] }, "the files of native267RustAi lack the module"],
  ]
  for (const [name, manifest, said] of refused) expect(manifestProblems(manifest as Partial<RuntimeManifest>), name).toEqual([expect.stringContaining(said)])
})

test("what runs and what the model gets are of the build the manifest names", () => {
  for (const { manifest, running, requests } of [ts, rust]) expect(runningProblems(manifest, running, requests)).toEqual([])
  const with_ = (change: Partial<RunningEngine>) => runningProblems(ts.manifest, { ...ts.running, ...change }, ts.requests)
  const refused: [string, string[], RegExp][] = [
    ["an engine that says nothing", with_({ mark: null }), /does not say which build/],
    ["nothing that ran", runningProblems(ts.manifest, undefined, ts.requests), /does not say which build/],
    ["the engine of the other build", with_({ mark: rust.running.mark }), /native267RustAi \(rust\) was loaded/],
    ["the other mode under the same name", with_({ mark: { ...ts.running.mark!, sdkMode: "rust" } }), /native267 \(rust\) was loaded/],
    ["an older engine", with_({ mark: { ...ts.running.mark!, engine: "2.2.5" } }), /2\.2\.5 was loaded/],
    ["an engine from elsewhere", with_({ mark: { ...ts.running.mark!, module: "/elsewhere/engine.mjs" } }), /\/elsewhere\/engine\.mjs was loaded/],
    ["another entry", with_({ entry: "main.js" }), /main\.js was loaded/],
    ["the Node of a developer", with_({ program: "/opt/homebrew/bin/node" }), /\/opt\/homebrew\/bin\/node was loaded/],
    ["another Node", with_({ node: "22.22.3" }), /on Node 22\.22\.3/],
    ["Electron", with_({ electron: "42.3.3" }), /Electron 42\.3\.3/],
    ["a library from elsewhere", with_({ libraries: ["/opt/homebrew/lib/libuv.dylib"] }), /libuv\.dylib was loaded/],
    ["the other SDK", with_({ libraries: rust.running.libraries, asked: 1 }), /codepuppy-engine-native\.node was loaded, and the manifest names no such file[\s\S]*was loaded into a build that asks models through ts/],
    ["requests of an older engine", runningProblems(ts.manifest, ts.running, [{ ...ts.requests[0]!, userAgent: "opencode/latest/2.2.5/desktop" }]), /not from OpenCode 2\.6\.7/],
    ["no request", runningProblems(ts.manifest, ts.running, []), /no request reached the model/],
    // The Rust part taken away: neither the module nor its requests are there, and TypeScript does not stand in for it.
    ["a Rust build without its module", runningProblems(rust.manifest, { ...rust.running, libraries: [SYSTEM], asked: null }, rust.requests), /the Rust AI SDK was not loaded/],
    ["a Rust build that asks through TypeScript", runningProblems(rust.manifest, { ...rust.running, asked: 0 }, rust.requests), /the Rust AI SDK was asked for 0 requests, and the model got 1/],
    ["a request past the module", runningProblems(rust.manifest, rust.running, [...rust.requests, ...ts.requests]), /asked for 1 requests, and the model got 2/],
  ]
  for (const [name, problems, said] of refused) expect(problems.join("\n"), name).toMatch(said)
  for (const [name, problems] of refused) expect(problems, name).toHaveLength(name === "the other SDK" ? 2 : 1)
})

test("the program of an application runs the Node and the engine of that application", () => {
  const folder = "/tmp/app/Code Puppy.app/Contents/Resources/runtimes/engine"
  // As the program prints it (`EngineSummary` in `bootstrap.rs`).
  const printed = `engine-smoke version=2.6.7 build=native267 sdk=ts node=24.24.0 pid=4711 stopped=true program=${folder}/node/bin/node entry=${folder}/sidecar.js`
  expect(smokeProblems(ts.manifest, folder, printed)).toEqual([])
  const elsewhere = "/tmp/home/Library/Application Support/com.tide.codepuppy.native/runtimes/engine"
  const refused: [string, string, string[]][] = [
    ["an engine in the data root", printed.replaceAll(folder, elsewhere), ["program", "entry"]],
    ["the Node of a developer", printed.replace(`${folder}/node/bin/node`, "/opt/homebrew/bin/node"), ["program"]],
    ["another Node", printed.replace("24.24.0", "22.22.3"), ["node"]],
    ["another engine", printed.replace("2.6.7", "2.2.5"), ["version"]],
    ["the other build", printed.replace("native267 sdk=ts", "native267RustAi sdk=rust"), ["build", "sdk"]],
    ["an engine that says no build", printed.replace("native267 sdk=ts", "- sdk=-"), ["build", "sdk"]],
  ]
  for (const [name, said, wrong] of refused) expect(smokeProblems(ts.manifest, folder, said).map((problem) => problem.match(/with the (\w+)/)?.[1]), name).toEqual(wrong)
  for (const said of ["", printed.replace("stopped=true", "stopped=false"), "engine-smoke version=2.6.7 pid=1 stopped=true entry=/a/sidecar.js"]) expect(smokeProblems(ts.manifest, folder, said)).toEqual([expect.stringContaining("did not start")])
})

test("a manifest and a process that agree on another Node than the pinned one are both wrong", () => {
  const older = { ...ts.manifest, node: "22.22.3" }
  expect(runningProblems(older, { ...ts.running, node: "22.22.3" }, ts.requests)).toEqual([`the runtime manifest says that native267 runs on Node 22.22.3, and Node ${NODE_VERSION} is the one of the product`])
})

test("the module of the Rust AI SDK has one place, and the manifest and the contents know the same one", () => {
  const at = (path: string) => forbiddenContents([{ path: `${ENGINE_DIRECTORY}/${path}`, bytes: Buffer.from("") }], [])
  expect(at(NATIVE)).toEqual([])
  for (const path of ["codepuppy-engine-native/codepuppy_engine_native.node", "assets/other/codepuppy-engine-native.darwin-arm64.node", "codepuppy-engine-native.node"]) expect(at(path), path).toEqual([expect.stringContaining(`has its place at ${NATIVE}`)])
})

test("the model is asked once for each step, in their order", () => {
  const told = { plain: "hello", read: "read the note", note: "a file of the project" }
  const body = (...messages: [string, unknown][]) => JSON.stringify({ messages: messages.map(([role, content]) => ({ role, content })) })
  const [plain, asked, brought] = [
    body(["system", "…"], ["user", "hello"]),
    body(["system", "…"], ["user", [{ type: "text", text: "read the note" }]]),
    body(["system", "…"], ["user", "read the note"], ["assistant", null], ["tool", "1: a file of the project"]),
  ] as const
  expect(turnProblems([plain, asked, brought], told)).toEqual([])
  const wrong: [string, string[], string][] = [
    ["a plain question sent twice", [plain, plain, asked, brought], "with the plain question, the plain question, the question that needs a file, the file"],
    ["a question sent twice", [plain, asked, asked, brought], "the question that needs a file, the question that needs a file, the file"],
    ["a file brought twice", [plain, asked, brought, brought], "the file, the file"],
    ["no file", [plain, asked], "with the plain question, the question that needs a file, and not"],
    ["the file of somebody else", [plain, asked, body(["tool", "no such file"])], "another result"],
    ["another order", [plain, brought, asked], "the file, the question that needs a file"],
    ["a question of nobody", [plain, body(["user", "Generate a title"]), asked, brought], "the plain question, another question"],
    ["none", [], "with nothing"],
  ]
  for (const [name, bodies, said] of wrong) expect(turnProblems(bodies, told), name).toEqual([expect.stringContaining(said)])
})

test("two builds with their engines swapped are both refused", () => {
  for (const [one, other] of [[ts, rust], [rust, ts]] as const) {
    const said = runningProblems(one.manifest, other.running, other.requests).join("\n")
    expect(said).toContain(`the manifest is of ${one.manifest.buildId} (${one.manifest.sdkMode}), and ${other.manifest.buildId} (${other.manifest.sdkMode}) was loaded`)
    expect(said).toContain(one === rust ? "the Rust AI SDK was not loaded" : "was loaded into a build that asks models through ts")
  }
})

test("every part of a candidate says the version of the client", () => {
  const plist = (short: string, build = short) => `<key>CFBundleShortVersionString</key><string>${short}</string>\n  <key>CFBundleVersion</key><string>${build}</string>`
  const said = {
    program: "headless-smoke surface=Models section=- refused-links=0 version=0.4.0 elements=42\n", plist: plist("0.4.0"),
    runtimeManifest: "0.4.0", bill: "0.4.0", releaseManifest: "0.4.0", candidate: "0.4.0",
  }
  expect(versionProblems("0.4.0", said)).toEqual([])
  const cases: [Partial<typeof said>, string][] = [
    [{ program: said.program.replace("0.4.0", "0.1.0") }, "the program says version 0.1.0"],
    [{ program: "headless-smoke surface=Models elements=42" }, "the program says version undefined"],
    [{ plist: plist("0.3.10", "0.4.0") }, "CFBundleShortVersionString says version 0.3.10"],
    [{ plist: plist("0.4.0", "1") }, "CFBundleVersion says version 1"],
    [{ runtimeManifest: "0.1.0" }, "runtimeManifest says version 0.1.0"],
    [{ bill: "0.1.0" }, "bill says version 0.1.0"],
    [{ releaseManifest: "0.1.0" }, "releaseManifest says version 0.1.0"],
    [{ candidate: "0.1.0" }, "candidate says version 0.1.0"],
  ]
  for (const [change, problem] of cases) expect(versionProblems("0.4.0", { ...said, ...change })).toEqual([`${problem}, and the client is 0.4.0`])
})
