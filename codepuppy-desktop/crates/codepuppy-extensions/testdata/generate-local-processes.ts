// Writes local-processes.json: what the published host tells the engine to start for a local connector, for `process.rs` to be held
// against. Run from the repository root after a deliberate change of that host, never to make a failing Rust test pass:
//   bun codepuppy-desktop/crates/codepuppy-extensions/testdata/generate-local-processes.ts
// The connectors are those of local-imports.json, a recorded configuration among them; the others are written here for what no
// imported file can say.
import { basename, join } from "node:path"
import { bindPluginMcp } from "../../../../packages/ext/host/shared/plugin-mcp-config"
import { LIMITS } from "../../../../packages/codepuppy-contracts-consumer/src/index"
import { projectServerConfig } from "../../../../packages/ext/src/engine-transforms"

type Case = {
  entry: Record<string, unknown>
  provider?: string
  executables?: Record<string, string>
  optionDefs?: Record<string, unknown>
  options?: Record<string, unknown>
  secrets?: unknown[]
  version?: string
  credentials?: Record<string, string>
  variables?: Record<string, string>
  /** What this app has itself: its Node, its resources, and where the connector keeps what it caches. */
  app?: { node: string; resources: string; cacheRoot: string }
}
const PACKAGE = { id: "local:0123", root: "/packages/one", dataHome: "/data", project: "/work/site" }
const cases: Record<string, unknown> = {}
// What the host adds to a server a package runner starts: its first start downloads the package
// (`withRunnerStartup` in packages/ui-mac/src/main/engine-explicit-config.ts at cd1f46d9b6).
const RUNNERS = ["bunx", "pnpx"]
const FIRST_START_MS = LIMITS.timeouts.runner_first_fetch_startup_ms
const launchedByRunner = (config: Record<string, unknown>) =>
  config.type === "local" && Array.isArray(config.command) && RUNNERS.includes(basename(String(config.command[0])))

function record(name: string, given: Case) {
  const { entry, provider = "claude-code", executables, optionDefs, options = {}, secrets = [], version, credentials = {}, variables = {}, app } = given
  const ids = secrets.map(need => (need as { id: string }).id)
  let told: Record<string, unknown>
  try {
    const bound = bindPluginMcp({
      description: { options: optionDefs, secrets, provider } as never, provider: provider as never, entry: entry as never,
      settings: { packageId: PACKAGE.id, dataHome: PACKAGE.dataHome, values: options as never, secretRefs: Object.fromEntries(ids.filter(id => id in credentials).map(id => [id, "{file:" + id + "}"])), versions: {}, mcpVersions: version ? { [entry.id as string]: version } : {} },
      sourceName: entry.sourceName as string,
      ...(app && { bootstrap: { paths: { officeMcpManifest: join(app.resources, "office-mcp/tools.json") }, launchers: { node: app.node, firstPartyCacheRoots: { video: app.cacheRoot } } } as never }),
      pluginRoot: PACKAGE.root, executables, projectDir: PACKAGE.project,
      resolveEnvironment: name => variables[name], resolveOptionSecret: reference => credentials[reference.slice(6, -1)], resolveSecret: id => credentials[id],
    })
    const config = projectServerConfig(bound) as Record<string, unknown>
    told = { config: { ...config, ...(launchedByRunner(config) && !config.timeout ? { timeout: { startup: FIRST_START_MS } } : {}) } }
  } catch (error) { told = { refused: (error as Error).message } }
  cases[name] = { ...given, ...told }
}

const imports = await Bun.file(join(import.meta.dir, "local-imports.json")).json()
for (const [sample, credentials] of [["recorded opencode configuration", true], ["every form of a server", true], ["every form of a server", false], ["servers without a name around them", false], ["two ways to nest servers", true]] as const) {
  const { entries, secrets } = imports.samples[sample].definition as { entries: Record<string, unknown>[]; secrets: { id: string }[] }
  for (const entry of entries.filter(entry => entry.transport === "stdio"))
    record(`${sample}: ${entry.sourceName}${credentials ? "" : ", nothing entered"}`, { entry, secrets, variables: { HOME: "/home/me" }, credentials: credentials ? Object.fromEntries(secrets.map(need => [need.id, "FAKE-" + need.id])) : {} })
}

const stdio = (fields: Record<string, unknown>) => ({ kind: "mcp", id: "mcp:one", sourcePath: "mcp.json", sourceName: "one", transport: "stdio", environment: {}, ...fields })
const option = (type: string, fields: Record<string, unknown> = {}) => ({ type, title: "T", description: "D", required: false, sensitive: false, ...fields })
const need = (id: string, fields: Record<string, unknown> = {}) => ({ id, componentId: "mcp:one", label: id, targets: [], ...fields })

const options = { folder: option("string", { required: true }), Rows: option("number", { default: 20 }), part: option("number"), quiet: option("boolean"), key: option("string", { sensitive: true, default: { secret: "key" } }), limit: option("number", { sensitive: true, default: { secret: "limit" } }), a: option("string"), A: option("string") }
const everything = stdio({
  command: [[{ executable: "serve" }], ["--data=", { binding: "pluginData" }], [{ binding: "pluginRoot" }, "/x"], [{ option: "folder" }], [{ option: "Rows" }], [{ option: "key" }]],
  environment: { PROJECT: [{ binding: "projectDir" }], QUIET: [{ option: "quiet" }], CLAUDE_PLUGIN_ROOT: ["its own"] }, cwd: [{ binding: "pluginRoot" }, "/run"], timeoutMs: 1500, timeouts: { startupMs: 90000 },
})
const all: Case = { entry: everything, executables: { serve: "bin/darwin/serve" }, optionDefs: options, options: { folder: "/tmp/a", Rows: 50, part: 1.5, quiet: true, a: "1", A: "2" }, secrets: [need("key"), need("limit")], credentials: { key: "FAKE-key", limit: "7" } }
record("everything a definition can name", all)
record("what the package brings itself", { ...all, options: { folder: "/tmp/a", quiet: false } })
record("an option that must be set", { ...all, options: { quiet: true } })
record("an option that is not set", { ...all, options: { folder: "/tmp/a" } })
record("an option of another kind", { ...all, options: { folder: "/tmp/a", quiet: "yes" } })
record("a credential that is no number", { ...all, credentials: { key: "FAKE-key", limit: "many" } })
record("no executable for this computer", { ...all, executables: {} })
record("a package of the app", { ...all, provider: "bundled" })
// A folder every computer has, since the host looks where it really is.
const app = { node: "/app/node/bin/node", resources: "/usr/lib", cacheRoot: "/data/caches/video" }
const of_the_app = stdio({ sourceName: "codepuppy-video", command: [[{ binding: "bundledNode" }], [{ binding: "appResources" }, "/video/server.js"], [{ binding: "projectDir" }], ["--cache-root"], [{ binding: "firstPartyCacheRoot" }]] })
record("a connector of the app", { entry: of_the_app, provider: "bundled", app })
record("what the app has, for a package of its own", { entry: stdio({ command: [[{ binding: "bundledOfficePython" }], [{ binding: "bundledNode" }]] }), app })
for (const binding of ["appResources", "firstPartyCacheRoot"]) record("what only a package of the app is told: " + binding, { entry: stdio({ sourceName: "codepuppy-video", command: [[{ binding }]] }), app })
for (const binding of ["bundledNode", "bundledOfficePython", "appResources", "firstPartyCacheRoot", "skillDir"]) record("what only the app has: " + binding, { entry: stdio({ command: [[{ binding }]] }), provider: "bundled" })

const optional = [need("maybe", { optional: true }), need("must")]
record("a variable that can be done without", { entry: stdio({ command: [["one"]], environment: { MAYBE: [{ secret: "maybe" }], BEARER: ["Bearer ", { environment: { name: "TOKEN", default: [{ secret: "maybe" }] } }] } }), secrets: optional })
record("a variable that cannot", { entry: stdio({ command: [["one"]], environment: { MUST: [{ secret: "must" }] } }), secrets: optional })
record("a replaced variable nobody entered", { entry: stdio({ command: [["one"]], environment: { MUST: [{ environment: { name: "TOKEN", default: [{ secret: "must" }] } }] } }), secrets: optional })
record("a replaced variable this computer has", { entry: stdio({ command: [["one"]], environment: { MUST: [{ environment: { name: "TOKEN", default: [{ secret: "must" }] } }] } }), secrets: optional, variables: { TOKEN: "FAKE-own" } })
record("an argument that can never be left out", { entry: stdio({ command: [["one"], [{ secret: "maybe" }]] }), secrets: optional })
record("a variable without a default", { entry: stdio({ command: [["one"], [{ environment: { name: "NOWHERE" } }]] }) })
record("variables that are passed on", { entry: stdio({ command: [["one"]], forwardEnvironment: [{ name: "HOME", source: "local" }, { name: "NOWHERE", source: "local" }], environment: { HOME: ["/its/own"] } }), variables: { HOME: "/home/me" } })
record("variables of another computer", { entry: stdio({ command: [["one"]], forwardEnvironment: [{ name: "HOME", source: "remote" }] }), variables: { HOME: "/home/me" } })

// The host runs the image itself, and tells the engine of it as of any other command.
const image = "docker.io/notes/mcp@sha256:" + "a".repeat(64)
const container = stdio({ container: { image }, command: [["docker"], [image], ["--project"], [{ binding: "projectDir" }]], environment: { NOTES_KEY: [{ secret: "key" }] } })
record("an image", { entry: container, secrets: [need("key")], credentials: { key: "FAKE-key" } })
record("an image whose credential nobody entered", { entry: container, secrets: [need("key")] })
record("an application of this computer", { entry: stdio({ command: [["uvx"], ["blender-mcp==1.2.0"]], appEndpoints: { bundleId: "org.blenderfoundation.blender" } }) })

const floating = (runner: string, token: string) => stdio({ command: [[runner], ["-y"], [token]], floatingVersion: { commandIndex: 2, token } })
for (const [runner, token] of [["npx", "@notes/server"], ["npx", "@notes/server@latest"], ["npx", "server@1.x"], ["npx", "server"], ["uvx", "server==1"], ["uvx", "server"]] as const)
  record(`a chosen version: ${runner} ${token}`, { entry: floating(runner, token), version: "2.0.1" })
record("no version chosen", { entry: floating("npx", "server@latest") })
record("a runner that fetches first", { entry: stdio({ command: [["/opt/bin/bunx"], ["server"]] }) })
record("a runner with a limit of its own", { entry: stdio({ command: [["pnpx"], ["server"]], timeouts: { executionMs: 5 } }) })

await Bun.write(join(import.meta.dir, "local-processes.json"), JSON.stringify({ source: "generate-local-processes.ts", package: PACKAGE, cases }, null, 2) + "\n")
