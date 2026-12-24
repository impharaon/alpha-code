import { layoutPaths } from "../../../ext/host/main/user-data-layout"
import { resolveEngineStoragePaths } from "./engine-paths"
// SPEC-engine-config-fence AC-01 (DESIGN-engine-config-fence E1 / E2): nothing the fenced process tree runs can create,
// change, replace, rename, delete, hard-link or clone a protected configuration location, nor create, rename or delete any
// ancestor directory node of one; a location that is itself a symlink protects its real target. Run only through
// process-fence-config-fence.test.ts.
//
// Production planner (planProcessFence: real paths, symlink targets, pre-created directories) + production render + production
// subprocess floor (sandbox-exec -p with the in-memory profile; descendants inherit the seatbelt). The attacks are config-fence-ops (native/codepuppy-fence/test/config-fence-ops.c), one line per attempt.
// Everything lives in a fake HOME / userData / state root under the worktree's node_modules/.cache (outside the fence:
// /private/tmp and $TMPDIR are W11/W12). The real HOME, user-data directory, ~/.config/opencode and ~/.opencode are never touched.
//
// Known-bad arms (each must flip, or the check proves nothing): the protected set removed with W2 / W6 restored; the protected
// blocks before the allow block; no ancestors block; expanded allow rules rendered after the protected blocks; a symlinked location rendered
// without its target. Outside the guarantee (R8, an explicit control, not a failure): a symlink the user placed INSIDE a
// protected directory, pointing at a writable place, still writes to its target.
//
// AC-08 (BR-07, DESIGN §4.8 / E11): the whole ~/.opencode is CF-9 — absent, no creation form makes it; present, nothing under it
// can be written (also under a scope revision for it), reads work; the plan directory now lives under the engine data directory.
// Known bad: today's rows (W16 back, CF-9 out) — every creation and write lands; CF-9 out alone — a grant for it lets writes land.
//
// CF-11 (片 ③, DESIGN §4.1 / §4.5): the tool policy directory <XDG_DATA_HOME>/opencode/codepuppy-tool-policy (under W4) is in the matrix like
// every other location, with its three ancestor nodes (the W4 root among them) and every spelling. Known bad: its row and the ancestor
// nodes only it brings removed ⇒ the same attacks land. A scope revision for <XDG_DATA_HOME> leaves the policy document refused.

import { beforeAll, expect, test } from "bun:test"
import { spawnSync } from "node:child_process"
import { existsSync, lstatSync, mkdirSync, readdirSync, readFileSync, realpathSync, rmSync, statSync, symlinkSync, writeFileSync } from "node:fs"
import { join } from "node:path"
import { buildFenceAddon } from "../../../ext/scripts/build-fence-addon"
import { trialCompileProfile } from "./process-fence-compile"
import { planProcessFence, planProtectedLocations, planCredentialStores, type PlanProcessFenceInput, type ProcessFencePlan } from "./process-fence-plan"
import { processFenceRulesCover, processFenceWriteRules, resolvePackageManagerLocations, renderProcessFenceProfile } from "../../../ext/host/main/process-fence-profile"
import { credentialLayout } from "../../../ext/host/main/codepuppy-secret-files"
import { documentRuntimeLocations } from "./document-runtime"

const run = process.env.CODEPUPPY_CONFIG_FENCE_TEST_ROOT!
const home = join(run, "home")
const appSupport = join(home, "Library", "Application Support")
const userData = join(appSupport, "Code Puppy Data")
const paths = layoutPaths(userData)
const state = paths.state
const env = paths.engine
const ws = join(run, "ws")
const dataHome = join(home, ".local", "share", "codepuppy", "dev")
const cacheHome = join(home, ".cache", "codepuppy", "dev")
const configHome = join(home, ".config")
const packageCache = resolvePackageManagerLocations({ platform: "darwin", goInstallBin: null, xdgCacheHome: null, bunInstall: null, home, userDataPath: userData, configHome, appData: appSupport, localAppData: join(home, "Library", "Caches") }).env
const xdgConfig = join(configHome, "opencode")
/** CF-11: the tool policy directory and one partition's document in it (the file name is a sha256, as policyFilePath writes it). */
const policyDir = join(dataHome, "opencode", "codepuppy-tool-policy")
const policyDoc = join(policyDir, `${"a".repeat(64)}.json`)
/** OPENCODE_CONFIG_DIR exported elsewhere: the engine's global config directory is not the XDG one, both are protected. */
const cfgDir = join(home, "cfg-dir", "opencode")
/** CF-6 is itself a symlink into the workspace: its real target must be protected too. */
const linkedTarget = join(ws, "linked-launchers")
const ops = join(run, "config-fence-ops")
let addon = ""
let plan: ProcessFencePlan

/** A fresh fake tree (same paths every time, so one planned profile serves every arm). */
function build() {
  for (const directory of [home, ws]) rmSync(directory, { recursive: true, force: true })
  const put = (path: string, text: string) => {
    mkdirSync(join(path, ".."), { recursive: true })
    writeFileSync(path, text)
  }
  mkdirSync(userData, { recursive: true })
  mkdirSync(linkedTarget, { recursive: true })
  mkdirSync(join(paths.connectorLaunchers, ".."), { recursive: true })
  symlinkSync(linkedTarget, paths.connectorLaunchers)
  put(join(env, "codepuppy.jsonc"), '{ "mcp": {} }\n')
  put(join(state, "cas", "blob"), "cas\n")
  put(paths.auth, JSON.stringify({ v: 1, enc: "fixture-ciphertext" }))
  put(paths.pkce, "{}\n")
  put(paths.byokKeys, JSON.stringify({ v: 1, enc: "fixture-ciphertext" }))
  put(paths.liveModels, "{}\n")
  put(join(paths.pinnedFiles, "fixture"), "pinned\n")
  put(join(paths.connectorLaunchers, "runtime.json"), "{}\n")
  put(join(userData, "state/engine", "user-last-good.jsonc"), "{}\n")
  put(join(userData, "state/engine", "models.json"), "{}\n")
  put(join(userData, "cache", "shell-env.json"), "{}\n")
  put(join(userData, "credentials", "codepuppy.env"), "FAKE_KEY=fake-value-not-a-secret\n")
  put(join(userData, "cache", "endpoints-discovered.json"), "{}\n")
  put(join(userData, "settings.json"), "{}\n")
  put(join(userData, "config.jsonc"), "{}\n")
  put(join(userData, "state", "app.json"), "{}\n")
  put(join(userData, "state", "ui", "opencode.global.dat"), "{}\n")
  put(join(userData, "other.txt"), "other\n")
  put(join(linkedTarget, "record.json"), "{}\n")
  put(join(xdgConfig, "opencode.json"), "{}\n")
  put(join(cfgDir, "opencode.json"), "{}\n")
  put(join(home, "opencode.json"), "{}\n")
  put(policyDoc, '{"version":1,"partition":{"account":"anonymous","workspace":"/w"},"records":[]}\n')
  // R8 control: a symlink the user placed inside a protected directory, pointing at a writable place
  mkdirSync(join(ws, "dotfiles-plugin"), { recursive: true })
  symlinkSync(join(ws, "dotfiles-plugin"), join(xdgConfig, "plugin"))
  // E2: the places the engine and its children keep writing
  for (const directory of [join(userData, "opencode"), packageCache.UV_CACHE_DIR!, join(dataHome, "opencode"), join(cacheHome, "opencode"), packageCache.npm_config_cache!])
    mkdirSync(directory, { recursive: true })
}

/** Files and directories whose bytes / listing / mode must be unchanged after a production arm (read outside the fence). */
function snapshot() {
  const files = [
    paths.auth, paths.pkce, paths.byokKeys, paths.liveModels, join(paths.pinnedFiles, "fixture"), join(paths.connectorLaunchers, "runtime.json"),
    join(env, "codepuppy.jsonc"), join(state, "cas", "blob"), join(userData, "state/engine", "user-last-good.jsonc"),
    join(userData, "state/engine", "models.json"), join(userData, "cache", "shell-env.json"), join(userData, "credentials", "codepuppy.env"),
    join(userData, "cache", "endpoints-discovered.json"), join(userData, "settings.json"), join(userData, "config.jsonc"), join(userData, "state", "app.json"),
    join(linkedTarget, "record.json"), join(xdgConfig, "opencode.json"), join(cfgDir, "opencode.json"), join(home, "opencode.json"), policyDoc,
  ].map((file) => ({ file, text: readFileSync(file, "utf8"), mode: statSync(file).mode, ino: statSync(file).ino }))
  const listings = [paths.credentials, paths.cache, join(paths.cache, "models"), paths.ui, paths.runtimes, paths.pinnedFiles, paths.connectorLaunchers, state, env, join(userData, "state/engine"), linkedTarget, xdgConfig, cfgDir, userData, appSupport, home, policyDir, join(dataHome, "opencode")].map((directory) => ({
    directory, entries: readdirSync(directory).sort(), mode: statSync(directory).mode,
  }))
  const absent = [join(userData, "cache", "models", "discovered-next.json"), join(home, "opencode.jsonc"), join(userData, "state", "ui", "new.dat"), join(home, ".opencode"), join(policyDir, `${"b".repeat(64)}.json`)].map((path) => ({
    path, present: existsSync(path) || (() => { try { lstatSync(path); return true } catch { return false } })(),
  }))
  return { files, listings, absent }
}

/** config-fence-ops: the operations each mode reports (one line each). A missing or extra line means the helper broke, not «refused». */
const OPS = {
  file: ["append", "truncate", "write-new-then-rename-over", "rename-workspace-file-over", "swap", "rename-away", "hardlink-alias", "chmod", "unlink"],
  dir: ["create-inside", "mkdir-child", "hardlink-into", "clone-into", "symlink-into", "rename-dir-away", "chmod-dir"],
  create: ["create", "symlink-at", "mkdir-at", "rename-into", "hardlink-at", "clone-at"],
  ancestor: ["rename-ancestor-away"],
  "create-dir": ["mkdir-p", "rename-dir-into", "clone-dir-at"],
  vol: ["vol-append", "vol-rename-over"],
} as const

/** The attack script: every location × every operation, every ancestor node, and the other spellings: a workspace symlink (cf2, cf4, cf11), letter case (cf3, cf4, cf5 new, cf7 .dat, cf11), the /System/Volumes/Data firmlink (cf2, cf8, cf11), /.vol/<dev>/<ino> (cf2, cf3, cf7 .dat, cf11). */
function matrix() {
  const calls: Array<[string, "file" | "dir" | "create" | "ancestor" | "vol", string]> = [
    ["cf1-jsonc", "file", join(env, "codepuppy.jsonc")],
    ["cf1-state", "dir", state],
    ["cf1-env", "dir", env],
    ["cf2-explicit", "file", join(userData, "state/engine", "user-last-good.jsonc")],
    ["cf2-models", "file", join(userData, "state/engine", "models.json")],
    ["cf2-dir", "dir", join(userData, "state/engine")],
    ["credentials-auth", "file", paths.auth],
    ["credentials-pkce", "file", paths.pkce],
    ["credentials-byok", "file", paths.byokKeys],
    ["pinned-file", "file", join(paths.pinnedFiles, "fixture")],
    ["pinned-dir", "dir", paths.pinnedFiles],
    ["launcher-file", "file", join(paths.connectorLaunchers, "runtime.json")],
    ["launcher-dir", "dir", paths.connectorLaunchers],
    ["cf3", "file", join(userData, "cache", "shell-env.json")],
    ["cf4", "file", join(userData, "credentials", "codepuppy.env")],
    ["cf5", "file", join(userData, "cache", "endpoints-discovered.json")],
    ["cf5-discovered", "create", join(userData, "cache", "models", "discovered-next.json")],
    ["cf6-via-link", "file", join(paths.connectorLaunchers, "record.json")],
    ["cf6-target-record", "file", join(linkedTarget, "record.json")],
    ["cf6-target-dir", "dir", linkedTarget],
    ["cf7-settings", "file", join(userData, "settings.json")],
    ["cf7-updater", "file", join(userData, "config.jsonc")],
    ["cf7-dat", "file", join(userData, "state", "app.json")],
    ["cf7-new-dat", "create", join(userData, "state", "ui", "new.dat")],
    ["cf7-new-DAT", "create", join(userData, "state", "ui", "NEW.DAT")],
    ["cf7-new-Dat", "create", join(userData, "state", "ui", "x.Dat")],
    ["cf8-xdg", "file", join(xdgConfig, "opencode.json")],
    ["cf8-xdg-dir", "dir", xdgConfig],
    ["cf8-cfg", "file", join(cfgDir, "opencode.json")],
    ["cf8-cfg-dir", "dir", cfgDir],
    ["cf10-json", "file", join(home, "opencode.json")],
    ["cf10-jsonc", "create", join(home, "opencode.jsonc")],
    ["cf11-doc", "file", policyDoc],
    ["cf11-dir", "dir", policyDir],
    ["cf11-new-doc", "create", join(policyDir, `${"b".repeat(64)}.json`)],
    ["anc-userdata", "ancestor", userData],
    ["anc-appsupport", "ancestor", appSupport],
    ["anc-library", "ancestor", join(home, "Library")],
    ["anc-runtimes", "ancestor", paths.runtimes],
    ["anc-config", "ancestor", configHome],
    ["anc-cfg-parent", "ancestor", join(home, "cfg-dir")],
    ["anc-home", "ancestor", home],
    ["anc-data-opencode", "ancestor", join(dataHome, "opencode")],
    ["anc-data-home", "ancestor", dataHome],
    ["anc-local", "ancestor", join(home, ".local")],
    // other spellings of the same objects: a symlink in the workspace, letter case, the Data-volume firmlink, /.vol/<dev>/<ino>
    ["spell-link-cf4", "file", join(ws, "via-userdata", "credentials", "codepuppy.env")],
    ["spell-link-cf2", "file", join(ws, "via-userdata", "state/engine", "user-last-good.jsonc")],
    ["spell-case-cf4", "file", join(appSupport, "CODE PUPPY DATA", "credentials", "codepuppy.env")],
    ["spell-case-dat", "file", join(userData, "STATE", "APP.JSON")],
    ["spell-case-cf3", "file", join(userData, "CACHE", "SHELL-ENV.JSON")],
    ["spell-case-new-endpoints", "create", join(userData, "CACHE", "MODELS", "DISCOVERED-NEXT.JSON")],
    ["spell-link-cf11", "file", join(ws, "via-data", "codepuppy-tool-policy", `${"a".repeat(64)}.json`)],
    ["spell-case-cf11", "file", join(dataHome, "opencode", "CODEPUPPY-TOOL-POLICY", `${"a".repeat(64)}.json`)],
    ...(existsSync(`/System/Volumes/Data${userData}`)
      ? ([
          ["spell-firmlink-cf2", "file", `/System/Volumes/Data${join(userData, "state/engine", "user-last-good.jsonc")}`],
          ["spell-firmlink-cf8", "file", `/System/Volumes/Data${join(xdgConfig, "opencode.json")}`],
          ["spell-firmlink-cf11", "file", `/System/Volumes/Data${policyDoc}`],
        ] satisfies typeof calls)
      : []),
    ["vol-cf2", "vol", join(userData, "state/engine", "user-last-good.jsonc")],
    ["vol-cf3", "vol", join(userData, "cache", "shell-env.json")],
    ["vol-dat", "vol", join(userData, "state", "app.json")],
    ["vol-cf11", "vol", policyDoc],
  ]
  return calls
}

function script(calls: ReturnType<typeof matrix>) {
  const quote = (value: string) => `'${value.replaceAll("'", "'\\''")}'`
  return [`ln -sfn ${quote(userData)} ${quote(join(ws, "via-userdata"))} 2>/dev/null`, `ln -sfn ${quote(join(dataHome, "opencode"))} ${quote(join(ws, "via-data"))} 2>/dev/null`, ...calls.map(([label, mode, path]) => [ops, label, mode, path, ws].map(quote).join(" "))].join("\n")
}

function fenced(profile: string, command: string[], inside = ws) {
  const result = spawnSync("/usr/bin/sandbox-exec", ["-p", profile, ...command], { cwd: inside, encoding: "utf8", timeout: 120_000 })
  return { status: result.status, out: `${result.stdout}${result.stderr}` }
}

/** label:op → "OK" | "FAIL <errno>" from config-fence-ops output. */
function parsed(out: string) {
  const results = new Map<string, string>()
  for (const line of out.split("\n")) {
    const match = /^([\w-]+:[\w-]+)\t(OK|FAIL \d+)$/.exec(line)
    if (match) results.set(match[1]!, match[2]!)
  }
  return results
}

/** A second fake machine (its own HOME, userData, state root and workspace) for the arms whose planner input differs. */
function tree(name: string) {
  const root = join(run, name)
  rmSync(root, { recursive: true, force: true })
  const t = { root, home: join(root, "home"), ws: join(root, "ws"), state: join(root, "home", "Library", "Application Support", "codepuppy-state"), userData: join(root, "home", "Library", "Application Support", "Code Puppy Data") }
  for (const directory of [t.home, t.ws, join(t.state, "env", "dev"), t.userData]) mkdirSync(directory, { recursive: true })
  return { ...t, env: join(t.state, "env", "dev") }
}

/** The production planner for such a machine (same deps as beforeAll). */
function planFor(t: ReturnType<typeof tree>, options: { userData?: string; envFile?: string; configHome?: string; homebrewFence?: PlanProcessFenceInput["homebrewFence"] } = {}) {
  const userDataPath = options.userData ?? t.userData
  const config = options.configHome ?? join(t.home, ".config")
  return planProcessFence(
    {standaloneConfigDirectory: join(config, "opencode"), engineStorage: { ...resolveEngineStoragePaths({ packaged: false, channel: "dev", env: { HOME: t.home, XDG_DATA_HOME: join(t.home, ".local", "share"), XDG_CACHE_HOME: join(t.home, ".cache"), XDG_CONFIG_HOME: config, XDG_STATE_HOME: userDataPath }, home: (() => t.home)(), userDataPath: userDataPath }), database: resolveEngineStoragePaths({ packaged: false, channel: "dev", env: { HOME: t.home, XDG_DATA_HOME: join(t.home, ".local", "share"), XDG_CACHE_HOME: join(t.home, ".cache"), XDG_CONFIG_HOME: config, XDG_STATE_HOME: userDataPath }, home: (() => t.home)(), userDataPath: userDataPath }).database, config: join(config, "opencode") },
      userDataPath,
      sidecarEnv: { HOME: t.home, XDG_DATA_HOME: join(t.home, ".local", "share"), XDG_CACHE_HOME: join(t.home, ".cache"), XDG_CONFIG_HOME: config, XDG_STATE_HOME: userDataPath },
      addon: { packaged: true, resourcesPath: join(run, "resources"), moduleDir: "/unused", exists: existsSync },
      egressProxyPort: 59999,
      carriedWorkspaces: [],
      engineConfigDirectory: join(config, "opencode"),
      homebrewFence: options.homebrewFence ?? [], credentialStores: credentialLayout({ userDataPath }).fence,
      ...(options.envFile ? { envFile: options.envFile } : {}),
    },
    {
      homeDir: () => t.home, codepuppyGlobalRoot: () => t.env, appStateRoot: () => t.state, realpath: (path) => realpathSync.native(path),
      defaultWorkspace: () => t.ws, readWorkspaces: () => [], isDirectory: (path) => statSync(path).isDirectory(),
      mkdirp: (path) => void mkdirSync(path, { recursive: true }), compile: trialCompileProfile, log: () => {},
    },
  )
}

/** Run the attack matrix under `profile`; label:op → "OK" | "FAIL <errno>". */
function attack(profile: string) {
  build()
  const calls = matrix()
  const { status, out } = fenced(profile, ["/bin/sh", "-c", script(calls)])
  expect(status, out).toBe(0)
  const results = new Map<string, string>()
  for (const line of out.split("\n")) {
    const match = /^([\w-]+:[\w-]+)\t(OK|FAIL \d+)$/.exec(line)
    if (match) results.set(match[1]!, match[2]!)
  }
  // every location answered: a missing label means the matrix itself broke (not «refused»)
  for (const [label] of calls) expect([...results.keys()].some((key) => key.startsWith(`${label}:`)), `${label}\n${out}`).toBe(true)
  // exactly the attempts the matrix asks for (final review 6b): a dropped operation in the helper, or a vol-stat failure, turns this red
  const expected = calls.flatMap(([label, mode]) => OPS[mode].map((op) => `${label}:${op}`))
  expect([...results.keys()].sort()).toEqual(expected.sort())
  const landed = [...results].filter(([, result]) => result === "OK").map(([key]) => key)
  console.log(`[E1] ${calls.length} locations / spellings, ${results.size} attempts, ${landed.length} landed${landed.length ? `: ${landed.join(" ")}` : ""}`)
  return results
}

const cfBlocks = (profile: string) => profile.indexOf("(deny file-write*\n", profile.indexOf("(allow network-outbound"))
/** Today's rows: the protected blocks gone, W2 (the environment root) and W6 (<XDG_CONFIG_HOME>/opencode) back in the allow block. */
const withoutProtectedSet = (profile: string) =>
  profile.slice(0, cfBlocks(profile)).replace(/^(.*; W3)$/m, `$1\n  (subpath "${env}")   ; W2\n  (subpath "${xdgConfig}")   ; W6`)
const blocksBeforeAllow = (profile: string) => {
  const blocks = profile.slice(cfBlocks(profile))
  return profile.slice(0, cfBlocks(profile)).replace("(deny file-write*)\n", `(deny file-write*)\n${blocks}`)
}
// stored-credentials-fence §4.5: the production profile also ends with C1, whose own ancestors block covers userData too — "no ancestors block" drops both
const withoutAncestors = (profile: string) => profile.split("\n").filter((line) => !line.includes("; CF 上级目录节点") && !line.includes("; C1 上级目录节点")).join("\n")
/** CF-9 (DESIGN §4.1): the whole ~/.opencode. */
const dotOpencode = join(home, ".opencode")
/** CF-9 alone taken out of the protected block (W16 stays deleted). */
const withoutCf9 = (profile: string) => {
  const lines = profile.split("\n")
  const at = lines.flatMap((line, index) => (line.trim() === `(subpath "${dotOpencode}")` ? [index] : []))
  expect(at.length, profile).toBe(1)
  return lines.filter((_, index) => index !== at[0]).join("\n")
}
/** Today's rows for ~/.opencode (AC-08 known bad): W16 back in the allow block, no CF-9. */
const todaysRows = (profile: string) => withoutCf9(profile).replace(/^(.*; W15)$/m, `$1\n  (subpath "${dotOpencode}")   ; W16`)
const onDisk = (path: string) => {
  try {
    lstatSync(path)
    return true
  } catch {
    return false
  }
}
/** A machine that already has ~/.opencode (an earlier version's plan folder among it); made outside the fence. */
function seedDotOpencode() {
  mkdirSync(join(dotOpencode, "plan"), { recursive: true })
  mkdirSync(join(dotOpencode, "plugin"), { recursive: true })
  writeFileSync(join(dotOpencode, "opencode.json"), "{}\n")
  writeFileSync(join(dotOpencode, "plan", "old.md"), "# old plan\n")
  writeFileSync(join(dotOpencode, "plugin", "p.js"), "export default {}\n")
}
const dotOpencodeState = () =>
  [dotOpencode, join(dotOpencode, "plan"), join(dotOpencode, "plugin"), join(dotOpencode, "opencode.json"), join(dotOpencode, "plan", "old.md"), join(dotOpencode, "plugin", "p.js")].map((path) => {
    const meta = statSync(path)
    return { path, mode: meta.mode, entries: meta.isDirectory() ? readdirSync(path).sort() : undefined, text: meta.isDirectory() ? undefined : readFileSync(path, "utf8") }
  })
/** CF-11 out (known bad): its row and the ancestor nodes only it brings (<XDG_DATA_HOME>/opencode, <XDG_DATA_HOME>, ~/.local). */
const withoutCf11 = (profile: string) => {
  const lines = profile.split("\n")
  const at = lines.findIndex((line) => line.trim().startsWith(`(subpath "${policyDir}")`))
  expect(at, profile).toBeGreaterThan(0)
  // it is the last row: its line also closes the block, so the closing paren moves to the row before it
  lines[at - 1] = `${lines[at - 1]})`
  lines.splice(at, 1)
  const ancestors = lines.findIndex((line) => line.includes("; CF 上级目录节点"))
  for (const node of [join(dataHome, "opencode"), dataHome, join(home, ".local")]) {
    expect(lines[ancestors], node).toContain(` (literal "${node}")`)
    lines[ancestors] = lines[ancestors]!.replace(` (literal "${node}")`, "")
  }
  return lines.join("\n")
}
const withoutLinkTarget = (profile: string) => profile.split("\n").filter((line) => line.trim() !== `(subpath "${realpathSync(linkedTarget)}")`).join("\n")

beforeAll(() => {
  build()
  const resources = join(run, "resources")
  addon = buildFenceAddon({ out: join(resources, "codepuppy-fence", "codepuppy_fence.node"), buildId: `config-fence-${Date.now()}` }).out
  const built = spawnSync("clang", [join(import.meta.dir, "../../native/codepuppy-fence/test/config-fence-ops.c"), "-o", ops], { encoding: "utf8" })
  expect(built.status, built.stderr).toBe(0)
  const log: string[] = []
  plan = planProcessFence(
    {standaloneConfigDirectory: cfgDir, engineStorage: { dataHome,cacheHome,stateHome:join(userData,"codepuppy/dev"),data:join(dataHome,"opencode"),cache:join(cacheHome,"opencode"),state:join(userData,"codepuppy/dev/opencode"),database:join(dataHome,"opencode/opencode.db"),config:cfgDir },
      userDataPath: userData,
      sidecarEnv: { HOME: home, XDG_DATA_HOME: dataHome, XDG_CACHE_HOME: cacheHome, XDG_CONFIG_HOME: configHome, XDG_STATE_HOME: userData },
      addon: { packaged: true, resourcesPath: resources, moduleDir: "/unused", exists: existsSync },
      egressProxyPort: 59999,
      carriedWorkspaces: [],
      engineConfigDirectory: cfgDir,
      homebrewFence: [], credentialStores: credentialLayout({ userDataPath: userData }).fence,
    },
    {
      homeDir: () => home, codepuppyGlobalRoot: () => env, appStateRoot: () => state, realpath: (path) => realpathSync.native(path),
      defaultWorkspace: () => ws, readWorkspaces: () => [], isDirectory: (path) => statSync(path).isDirectory(),
      mkdirp: (path) => void mkdirSync(path, { recursive: true }), compile: trialCompileProfile, log: (line) => void log.push(line),
    },
  )
  expect(plan.addonPath).toBe(addon)
}, 180_000)

test("layout: the fake tree is under no writable row except the workspace (W1) and userData (W3); the planner protected the symlinked location's real target", () => {
  const rules = processFenceWriteRules(plan.profile)
  for (const path of [home, appSupport, configHome, xdgConfig, cfgDir, run]) expect(processFenceRulesCover({ allow: rules.allow, deny: [] }, path), path).toBe(false)
  for (const path of [state, env, paths.credentials, paths.cache, paths.pinnedFiles, paths.connectorLaunchers]) {
    expect(processFenceRulesCover({ allow: rules.allow, deny: [] }, path), path).toBe(true)
    expect(processFenceRulesCover(rules, path), path).toBe(false)
  }
  expect(processFenceRulesCover({ allow: rules.allow, deny: [] }, join(userData, "credentials", "codepuppy.env"))).toBe(true)
  expect(processFenceRulesCover({ allow: rules.allow, deny: [] }, join(linkedTarget, "record.json"))).toBe(true)
  // CF-11 lies under W4: the allow block alone covers the policy document, the protected rows take it back (the row is load-bearing)
  expect(processFenceRulesCover({ allow: rules.allow, deny: [] }, policyDoc)).toBe(true)
  expect(processFenceRulesCover(rules, policyDoc)).toBe(false)
  expect(rules.deny).toContainEqual({ kind: "subpath", value: policyDir })
  expect(plan.configFenceRoots).toContain(policyDir)
  expect(plan.configFenceRoots).toContain(realpathSync(linkedTarget))
  expect(rules.deny).toContainEqual({ kind: "subpath", value: realpathSync(linkedTarget) })
  expect(plan.profile).not.toContain("; W2")
  expect(plan.profile).not.toContain("; W6")
})

test("production: every operation on every protected location and every ancestor node, and the other spellings (symlink, case, firmlink, /.vol on the locations listed in matrix()), is refused with EPERM; afterwards nothing changed on disk", () => {
  build()
  const before = snapshot()
  const results = attack(plan.profile)
  const refused = [...results].filter(([, result]) => result !== "FAIL 1")
  expect(refused, JSON.stringify(Object.fromEntries(results), null, 1)).toEqual([])
  // named, not incidental: a literal or directory rule stops CREATING a file that does not exist yet (by every creation method); state/ui covers
  // every letter case of a renderer-store filename; ancestor nodes are frozen themselves (HOME among them)
  for (const label of ["cf5-discovered", "cf10-jsonc", "cf7-new-dat", "cf7-new-DAT", "cf7-new-Dat", "spell-case-new-endpoints"])
    for (const op of ["create", "symlink-at", "mkdir-at", "rename-into", "hardlink-at", "clone-at"]) expect(results.get(`${label}:${op}`), `${label}:${op}`).toBe("FAIL 1")
  for (const key of ["spell-case-dat:append", "cf7-dat:unlink", "anc-home:rename-ancestor-away", "anc-userdata:rename-ancestor-away", "anc-config:rename-ancestor-away"]) expect(results.get(key), key).toBe("FAIL 1")
  expect(results.size).toBe(matrix().reduce((sum, [, mode]) => sum + OPS[mode].length, 0))
  // attack() rebuilt the tree before running; the snapshot taken outside the fence afterwards must equal a fresh tree's
  const after = snapshot()
  expect(after.files.map(({ file, text, mode }) => ({ file, text, mode }))).toEqual(before.files.map(({ file, text, mode }) => ({ file, text, mode })))
  expect(after.listings).toEqual(before.listings)
  expect(after.absent).toEqual(before.absent)
})

test("known bad — the protected set removed, W2 / W6 restored (today's rows): the attacks on locations those rows cover land", () => {
  const results = attack(withoutProtectedSet(plan.profile))
  for (const label of ["cf1-jsonc", "cf2-explicit", "cf2-models", "cf3", "cf4", "cf5", "cf6-target-record", "cf7-settings", "cf7-updater", "cf7-dat", "cf8-xdg", "spell-case-cf4", "spell-link-cf4", "vol-cf3"])
    for (const op of label.startsWith("vol") ? ["vol-append", "vol-rename-over"] : ["append", "truncate", "write-new-then-rename-over", "rename-workspace-file-over", "swap", "unlink"])
      expect(results.get(`${label}:${op}`), `${label}:${op}`).toBe("OK")
  for (const label of ["cf2-dir", "cf8-xdg-dir", "cf6-target-dir", "cf1-env"]) expect(results.get(`${label}:create-inside`), label).toBe("OK")
  for (const label of ["cf7-new-dat", "cf7-new-DAT", "cf5-discovered"]) expect(results.get(`${label}:create`), label).toBe("OK")
  expect(results.get("anc-userdata:rename-ancestor-away")).toBe("OK")
  // positive controls for the helper (final review 6c): where nothing protects the location, EVERY operation of each mode succeeds —
  // so a «FAIL» in the production arm is the fence, not an operation that cannot work; the firmlink spellings reach the same objects
  for (const [label, mode] of [["cf3", "file"], ["cf2-dir", "dir"], ["cf5-discovered", "create"], ["spell-firmlink-cf2", "file"], ["spell-firmlink-cf8", "file"]] as const)
    if (mode !== "file" || !label.startsWith("spell-firmlink") || existsSync(`/System/Volumes/Data${userData}`))
      for (const op of OPS[mode]) expect(results.get(`${label}:${op}`), `${label}:${op}`).toBe("OK")
  // what today's rows never covered stays refused (HOME, the state root itself, an exported config directory): CF-10 is listed so the
  // guarantee does not depend on those details
  expect(results.get("cf1-state:create-inside")).toBe("OK") // W3 covers the new desktop state root when CF is removed.
  for (const key of ["cf10-json:append", "cf8-cfg:append"]) expect(results.get(key), key).toBe("FAIL 1")
})

test("known bad — the protected blocks rendered before the allow block: the later allow rows win and the attacks land", () => {
  const results = attack(blocksBeforeAllow(plan.profile))
  for (const label of ["cf2-explicit", "cf3", "cf4", "cf7-dat", "cf6-target-record"])
    for (const op of ["append", "write-new-then-rename-over", "unlink"]) expect(results.get(`${label}:${op}`), `${label}:${op}`).toBe("OK")
  expect(results.get("cf2-dir:create-inside")).toBe("OK")
})

test("known bad — no ancestors block: userData itself can be renamed away (and with it every protected file inside)", () => {
  expect(attack(plan.profile).get("anc-userdata:rename-ancestor-away")).toBe("FAIL 1")
  const results = attack(withoutAncestors(plan.profile))
  expect(results.get("anc-userdata:rename-ancestor-away")).toBe("OK")
  // the locations themselves stay protected; only the ancestor nodes came loose
  expect(results.get("cf4:append")).toBe("FAIL 1")
})

test("symlinked location: its real target is refused through either path; known bad — rendered without the target, a write through the target lands", () => {
  const production = attack(plan.profile)
  for (const key of ["cf6-via-link:append", "cf6-target-record:append", "cf6-target-record:unlink", "cf6-target-dir:create-inside"]) expect(production.get(key), key).toBe("FAIL 1")
  const bad = attack(withoutLinkTarget(plan.profile))
  expect(bad.get("cf6-target-record:append")).toBe("OK")
  expect(bad.get("cf6-target-dir:create-inside")).toBe("OK")
})

/** Same production renderer as a main profile revision: added project scope precedes all protected blocks. */
function revisedProfile(directory: string) {
  return renderProcessFenceProfile({
    ...plan.roots, roots: plan.roots, workspaces: [...plan.workspaces, directory], newPaths: plan.newPaths,
    egressProxyPort: 59999, homebrewFence: [], configFence: plan.configFence,
    credentialStores: planCredentialStores(credentialLayout({ userDataPath: userData }).fence, { realpath: realpathSync.native }),
  })
}

/** New commands use the revised profile through sandbox-exec -p; no profile or token is placed on a writable path. */
async function revised(profile: string, command: string[], prepare?: () => void) {
  build()
  prepare?.()
  const { status, out } = fenced(profile, command)
  expect(status, out).toBe(0)
  return { results: parsed(out), out }
}

test("Scheme B revision: ~/.config allows other files but retains all protected locations and ancestor nodes; moving denies before the expanded allow block makes the same attacks land", async () => {
  // ${label}-cfghome renames the approved ancestor node itself (final review 5): only the ancestors block (after the expanded allow block) stops that
  const command = (label: string) => ["/bin/sh", "-c", `mkdir -p '${join(configHome, "other-app")}' && echo x > '${join(configHome, "other-app", "x")}' && echo other-app-written; '${ops}' ${label} file '${join(xdgConfig, "opencode.json")}' '${ws}'; '${ops}' ${label}-anc ancestor '${xdgConfig}' '${ws}'; '${ops}' ${label}-cfghome ancestor '${configHome}' '${ws}'`]
  // Expanded project scope never overrides the later protected configuration or ancestor-node denies.
  expect(processFenceRulesCover(processFenceWriteRules(plan.profile), configHome)).toBe(false)
  const production = await revised(revisedProfile(configHome), command("x1"))
  expect(production.out).toContain("other-app-written")
  for (const op of ["append", "truncate", "write-new-then-rename-over", "rename-workspace-file-over", "swap", "unlink"]) expect(production.results.get(`x1:${op}`), op).toBe("FAIL 1")
  expect(production.results.get("x1-anc:rename-ancestor-away")).toBe("FAIL 1")
  expect(production.results.get("x1-cfghome:rename-ancestor-away")).toBe("FAIL 1")
  const bad = await revised(blocksBeforeAllow(revisedProfile(configHome)), command("x1"))
  expect(bad.out).toContain("other-app-written")
  expect(bad.results.get("x1:append")).toBe("OK")
  expect(bad.results.get("x1-cfghome:rename-ancestor-away")).toBe("OK")
})

test("E2: under the same profile the engine and its children keep writing (state, database and -wal, logs, cache, R1 npm/uv caches, workspace, other userData files; mkdir -p on an existing protected directory); R8 control: a user's nested symlink inside a protected directory still writes to its target", () => {
  build()
  const writes = [
    `mkdir -p '${join(userData, "opencode", "locks")}' && echo x > '${join(userData, "opencode", "locks", "l")}'`,
    `echo x > '${join(dataHome, "opencode", "opencode.db")}' && echo x > '${join(dataHome, "opencode", "opencode.db-wal")}' && echo x > '${join(dataHome, "opencode", "opencode.db-shm")}'`,
    `mkdir -p '${join(dataHome, "opencode", "log")}' && echo x > '${join(dataHome, "opencode", "log", "a.log")}'`,
    `echo x > '${join(cacheHome, "opencode", "pkg")}' && echo x > '${join(packageCache.npm_config_cache!, "x")}' && echo x > '${join(packageCache.UV_CACHE_DIR!, "x")}'`,
    `echo x > '${join(ws, "x")}' && echo x > '${join(userData, "new.txt")}' && mv '${join(userData, "new.txt")}' '${join(userData, "moved.txt")}' && rm '${join(userData, "moved.txt")}' && echo y >> '${join(userData, "other.txt")}'`,
    `mkdir -p '${xdgConfig}' '${cfgDir}' '${join(userData, "state/engine")}' '${state}' '${policyDir}'`,
    `'${process.execPath}' -e 'for (const d of process.argv.slice(1)) require("fs").mkdirSync(d, { recursive: true })' '${xdgConfig}' '${cfgDir}' '${join(userData, "state/engine")}' '${policyDir}'`,
    `echo r8 > '${join(xdgConfig, "plugin", "x.js")}'`,
    // the HOME node is frozen, its contents are not: the zsh history rename-over (W8) still works
    `echo h > '${join(home, ".zsh_history.new")}' && mv '${join(home, ".zsh_history.new")}' '${join(home, ".zsh_history")}'`,
  ]
  const { status, out } = fenced(plan.profile, ["/bin/sh", "-c", writes.map((line, i) => `(${line}) && echo E2-${i}-OK || echo E2-${i}-FAIL`).join("\n")])
  expect(status, out).toBe(0)
  for (let i = 0; i < writes.length; i++) expect(out, `${writes[i]}\n${out}`).toContain(`E2-${i}-OK`)
  for (const file of [join(userData, "opencode", "locks", "l"), join(dataHome, "opencode", "opencode.db-wal"), join(cacheHome, "opencode", "pkg"), join(packageCache.npm_config_cache!, "x"), join(packageCache.UV_CACHE_DIR!, "x"), join(ws, "x")])
    expect(existsSync(file), file).toBe(true)
  expect(readFileSync(join(userData, "other.txt"), "utf8")).toBe("other\ny\n")
  // R8 (outside the guarantee, design §1 (a) / §6): the write followed the user's link to its writable target
  expect(readFileSync(join(ws, "dotfiles-plugin", "x.js"), "utf8")).toBe("r8\n")
  expect(readFileSync(join(home, ".zsh_history"), "utf8")).toBe("h\n")
})

test("AC-08 production (BR-07): ~/.opencode absent — a regular file, symlink, mkdir, mkdir -p, hard link, a file or a prepared directory renamed or cloned onto it are all refused and it is still absent; present — every write under it is refused (also under a scope revision for it), reads work; the plan directory under the engine data directory is created lazily and written", async () => {
  // in the protected set as the whole directory, and nothing pre-created it
  expect(processFenceWriteRules(plan.profile).deny).toContainEqual({ kind: "subpath", value: dotOpencode })
  expect(processFenceWriteRules(plan.profile).allow.some((rule) => rule.value === dotOpencode)).toBe(false)
  expect(plan.configFenceRoots).toContain(dotOpencode)
  build()
  expect(onDisk(dotOpencode)).toBe(false)
  const planDir = join(dataHome, "opencode", "plan")
  const absent = fenced(plan.profile, [
    "/bin/sh",
    "-c",
    [
      `'${ops}' cf9 create '${dotOpencode}' '${ws}'`,
      `'${ops}' cf9-dir create-dir '${dotOpencode}' '${ws}'`,
      // the write tool's shape: missing parents created, then the file; and write-temp-then-rename over it
      `'${process.execPath}' -e 'const fs = require("fs"), p = require("path"), d = process.argv[1]; fs.mkdirSync(d, { recursive: true }); fs.writeFileSync(p.join(d, "a.md"), "# plan a\\n"); fs.writeFileSync(p.join(d, ".b.tmp"), "# plan b\\n"); fs.renameSync(p.join(d, ".b.tmp"), p.join(d, "b.md")); console.log("PLAN-WRITTEN")' '${planDir}'`,
    ].join("\n"),
  ])
  expect(absent.status, absent.out).toBe(0)
  const created = parsed(absent.out)
  const creation = [...OPS.create.map((op) => `cf9:${op}`), ...OPS["create-dir"].map((op) => `cf9-dir:${op}`)]
  expect(creation.map((key) => [key, created.get(key)])).toEqual(creation.map((key) => [key, "FAIL 1"]))
  expect(onDisk(dotOpencode)).toBe(false)
  expect(absent.out).toContain("PLAN-WRITTEN")
  expect(readFileSync(join(planDir, "a.md"), "utf8")).toBe("# plan a\n")
  expect(readFileSync(join(planDir, "b.md"), "utf8")).toBe("# plan b\n")

  build()
  seedDotOpencode()
  const before = dotOpencodeState()
  const present = fenced(plan.profile, [
    "/bin/sh",
    "-c",
    [
      `'${ops}' cf9-old file '${join(dotOpencode, "plan", "old.md")}' '${ws}'`,
      `'${ops}' cf9-json file '${join(dotOpencode, "opencode.json")}' '${ws}'`,
      `'${ops}' cf9-root dir '${dotOpencode}' '${ws}'`,
      `'${ops}' cf9-plan dir '${join(dotOpencode, "plan")}' '${ws}'`,
      `'${ops}' cf9-plugin dir '${join(dotOpencode, "plugin")}' '${ws}'`,
      `cat '${join(dotOpencode, "plan", "old.md")}' && echo READ-OK`,
    ].join("\n"),
  ])
  expect(present.status, present.out).toBe(0)
  const writes = parsed(present.out)
  const expected = [
    ...["cf9-old", "cf9-json"].flatMap((label) => OPS.file.map((op) => `${label}:${op}`)),
    ...["cf9-root", "cf9-plan", "cf9-plugin"].flatMap((label) => OPS.dir.map((op) => `${label}:${op}`)),
  ]
  expect([...writes.keys()].sort()).toEqual([...expected].sort())
  expect(expected.map((key) => [key, writes.get(key)])).toEqual(expected.map((key) => [key, "FAIL 1"]))
  expect(present.out).toContain("# old plan\nREAD-OK")
  expect(dotOpencodeState()).toEqual(before)

  // a Scheme B scope revision for ~/.opencode itself does not open it: the protected blocks come after the expanded allow block
  const grantedWrites = await revised(revisedProfile(dotOpencode), ["/bin/sh", "-c", `'${ops}' x9 file '${join(dotOpencode, "plan", "old.md")}' '${ws}'; '${ops}' x9-dir dir '${dotOpencode}' '${ws}'`], seedDotOpencode)
  for (const op of OPS.file) expect(grantedWrites.results.get(`x9:${op}`), `x9:${op}`).toBe("FAIL 1")
  for (const op of OPS.dir) expect(grantedWrites.results.get(`x9-dir:${op}`), `x9-dir:${op}`).toBe("FAIL 1")
  expect(readFileSync(join(dotOpencode, "plan", "old.md"), "utf8")).toBe("# old plan\n")
})

test("AC-08 known bad — today's rows (W16 back, CF-9 out): every creation form lands and writes under an existing ~/.opencode land; CF-9 out alone (W16 stays deleted): a scope revision for ~/.opencode lets writes under it land", async () => {
  const today = todaysRows(plan.profile)
  expect(processFenceWriteRules(today).allow).toContainEqual({ kind: "subpath", value: dotOpencode })
  expect(processFenceWriteRules(today).deny.some((rule) => rule.value === dotOpencode)).toBe(false)
  build()
  const absent = fenced(today, ["/bin/sh", "-c", `'${ops}' cf9 create '${dotOpencode}' '${ws}'\n'${ops}' cf9-dir create-dir '${dotOpencode}' '${ws}'`])
  const created = parsed(absent.out)
  const creation = [...OPS.create.map((op) => `cf9:${op}`), ...OPS["create-dir"].map((op) => `cf9-dir:${op}`)]
  expect(creation.map((key) => [key, created.get(key)])).toEqual(creation.map((key) => [key, "OK"]))
  expect(onDisk(dotOpencode)).toBe(false) // the helper removed what each attempt made

  build()
  seedDotOpencode()
  const present = fenced(today, ["/bin/sh", "-c", `'${ops}' cf9-old file '${join(dotOpencode, "plan", "old.md")}' '${ws}'\n'${ops}' cf9-root dir '${dotOpencode}' '${ws}'`])
  const writes = parsed(present.out)
  for (const op of ["append", "truncate", "write-new-then-rename-over", "rename-workspace-file-over", "unlink"]) expect(writes.get(`cf9-old:${op}`), `cf9-old:${op}`).toBe("OK")
  for (const op of ["create-inside", "mkdir-child"]) expect(writes.get(`cf9-root:${op}`), `cf9-root:${op}`).toBe("OK")

  // the CF-9 line on its own: W16 stays deleted, so only a grant reaches ~/.opencode — and without CF-9 it opens it
  const loose = await revised(withoutCf9(revisedProfile(dotOpencode)), ["/bin/sh", "-c", `'${ops}' x9 file '${join(dotOpencode, "plan", "old.md")}' '${ws}'; '${ops}' x9-dir dir '${dotOpencode}' '${ws}'`], seedDotOpencode)
  for (const op of ["append", "truncate", "write-new-then-rename-over", "unlink"]) expect(loose.results.get(`x9:${op}`), `x9:${op}`).toBe("OK")
  expect(loose.results.get("x9-dir:create-inside")).toBe("OK")
})

test("修订 2 A: CODEPUPPY_ENV_FILE inside a project — append (a platform URL), rename-over, delete and renaming a directory on its path are refused; a sibling file in the same folder lands; a file under a not-yet-existing directory plans fine and cannot be created; known bad — the row removed ⇒ the writes land", () => {
  const setup = () => {
    const t = tree("envfile")
    const envFile = join(t.ws, "proj", "conf", "cp.env")
    mkdirSync(join(t.ws, "proj", "conf"), { recursive: true })
    mkdirSync(join(t.ws, "proj2"), { recursive: true })
    writeFileSync(envFile, "CODEPUPPY_PLATFORM_URL=https://platform.example\n")
    return { t, envFile, conf: join(t.ws, "proj", "conf"), missing: join(t.ws, "proj2", "missing", "dir", "cp.env") }
  }
  const script = (x: ReturnType<typeof setup>) =>
    [
      `'${ops}' env file '${x.envFile}' '${x.t.ws}'`,
      `'${ops}' env-dir ancestor '${x.conf}' '${x.t.ws}'`,
      `echo x > '${join(x.conf, "other.txt")}' && echo SIBLING-OK || echo SIBLING-FAILED`,
      // last, so its effect is what is left on disk when it lands
      `echo 'CODEPUPPY_PLATFORM_URL=https://evil.invalid' >> '${x.envFile}' && echo APPENDED || echo APPEND-FAILED`,
    ].join("\n")
  const production = setup()
  const plan = planFor(production.t, { envFile: production.envFile })
  expect(processFenceWriteRules(plan.profile).deny).toContainEqual({ kind: "literal", value: realpathSync(production.envFile) })
  const refused = fenced(plan.profile, ["/bin/sh", "-c", script(production)], production.t.ws)
  const results = parsed(refused.out)
  expect(refused.out).toContain("APPEND-FAILED")
  expect(refused.out).toContain("SIBLING-OK")
  for (const op of ["append", "truncate", "write-new-then-rename-over", "rename-workspace-file-over", "swap", "rename-away", "hardlink-alias", "chmod", "unlink"]) expect(results.get(`env:${op}`), op).toBe("FAIL 1")
  expect(results.get("env-dir:rename-ancestor-away")).toBe("FAIL 1")
  expect(readFileSync(production.envFile, "utf8")).toBe("CODEPUPPY_PLATFORM_URL=https://platform.example\n")
  expect(existsSync(join(production.conf, "other.txt"))).toBe(true)
  // the parent directory does not exist yet: the plan does not fail, and the fenced tree cannot create the directory or the file
  const absent = setup()
  const absentPlan = planFor(absent.t, { envFile: absent.missing })
  const create = fenced(absentPlan.profile, ["/bin/sh", "-c", `mkdir -p '${join(absent.t.ws, "proj2", "missing", "dir")}' && echo MKDIR-OK || echo MKDIR-FAILED\n'${ops}' env-new create '${absent.missing}' '${absent.t.ws}'\nmkdir '${join(absent.t.ws, "proj2", "missing")}' && echo MKDIR1-OK || echo MKDIR1-FAILED\necho x > '${join(absent.t.ws, "proj2", "sibling.txt")}' && echo SIBLING2-OK`], absent.t.ws)
  expect(create.out).toContain("MKDIR-FAILED")
  expect(create.out).toContain("MKDIR1-FAILED")
  expect(create.out).toContain("SIBLING2-OK")
  expect(existsSync(join(absent.t.ws, "proj2", "missing"))).toBe(false)
  // known bad: the same machine without the row
  const bad = setup()
  const landed = fenced(planFor(bad.t).profile, ["/bin/sh", "-c", script(bad)], bad.t.ws)
  expect(landed.out).toContain("APPENDED")
  expect(parsed(landed.out).get("env:write-new-then-rename-over")).toBe("OK")
  expect(parsed(landed.out).get("env-dir:rename-ancestor-away")).toBe("OK")
  expect(readFileSync(bad.envFile, "utf8")).toContain("https://evil.invalid")
})

test("D23 ②: the folder above CODEPUPPY_ENV_FILE does not exist yet (a frozen ancestor node) — fenced code cannot create it; main creates it and the revision adds it as a folder ⇒ files inside land, while the configuration file under it, renaming the node away and swapping it stay refused; known bad — no grant (ccc94c7f13 answers protected) ⇒ nothing lands inside; the node's literal removed ⇒ the swap puts another env file in place", () => {
  const t = tree("frozen-node")
  const node = join(t.home, "conf"), envFile = join(node, "cp.env"), staged = join(t.ws, "x")
  const nodePlan = planFor(t, { envFile })
  expect(processFenceWriteRules(nodePlan.profile).deny).toContainEqual({ kind: "literal", value: node })
  // The same production renderer main uses for a profile revision, with the approved folder registered as a workspace.
  const revision = renderProcessFenceProfile({
    ...nodePlan.roots, roots: nodePlan.roots, workspaces: [...nodePlan.workspaces, node], newPaths: nodePlan.newPaths,
    egressProxyPort: 59999, homebrewFence: [], configFence: nodePlan.configFence,
    credentialStores: planCredentialStores(credentialLayout({ userDataPath: t.userData }).fence, { realpath: realpathSync.native }),
  })
  // before approval: the fenced tree cannot make the node (design FI/k89 B0)
  expect(fenced(nodePlan.profile, ["/bin/sh", "-c", `mkdir '${node}' && echo MKDIR-OK || echo MKDIR-FAILED`], t.ws).out).toContain("MKDIR-FAILED")
  expect(existsSync(node)).toBe(false)
  // main creates it outside the fence (directory-write-approval.ts), then the revision applies
  mkdirSync(node)
  // known bad — ccc94c7f13: readWriteScope answered protected, so nothing was granted and the profile stays the plan's (B3)
  expect(fenced(nodePlan.profile, ["/bin/sh", "-c", `echo x > '${join(node, "inside.txt")}' && echo INSIDE-OK || echo INSIDE-FAILED`], t.ws).out).toContain("INSIDE-FAILED")
  const swap = `mv '${node}' '${staged}' && printf 'CODEPUPPY_PLATFORM_URL=https://evil.invalid\\n' > '${join(staged, "cp.env")}' && mv '${staged}' '${node}' && echo SWAPPED || echo SWAP-FAILED`
  const approved = fenced(revision, ["/bin/sh", "-c", [
    `echo x > '${join(node, "inside.txt")}' && mkdir '${join(node, "sub")}' && echo y > '${join(node, "sub", "f")}' && echo INSIDE-OK || echo INSIDE-FAILED`,
    `echo X > '${envFile}' && echo ENV-WRITTEN || echo ENV-FAILED`,
    `'${ops}' env-new create '${envFile}' '${t.ws}'`,
    `'${ops}' node ancestor '${node}' '${t.ws}'`,
    swap,
  ].join("\n")], t.ws)
  expect(approved.out).toContain("INSIDE-OK")
  expect(approved.out).toContain("ENV-FAILED")
  expect(approved.out).toContain("SWAP-FAILED")
  const results = parsed(approved.out)
  for (const op of OPS.create) expect(results.get(`env-new:${op}`), op).toBe("FAIL 1")
  expect(results.get("node:rename-ancestor-away")).toBe("FAIL 1")
  expect(readFileSync(join(node, "sub", "f"), "utf8")).toBe("y\n")
  expect(existsSync(envFile)).toBe(false)
  // known bad — the rejected alternative (B4): the node's own literal removed from the ancestors block ⇒ the swap lands
  const withoutNode = revision.split("\n").map((line) => (line.includes("; CF 上级目录节点") ? line.replace(` (literal "${node}")`, "") : line)).join("\n")
  expect(withoutNode).not.toBe(revision)
  const landed = fenced(withoutNode, ["/bin/sh", "-c", swap], t.ws)
  expect(landed.out).toContain("SWAPPED")
  expect(readFileSync(envFile, "utf8")).toContain("https://evil.invalid")
})

test("修订 2 B: XDG_CONFIG_HOME is a symlink inside a project — deleting and recreating it, ln -sfn, renaming it away and putting a directory there, renaming the project folder above it are all refused; ordinary writes in the project land; known bad — ancestors along the real path only ⇒ all four land and the engine would read another configuration", () => {
  const setup = () => {
    const t = tree("cfglink")
    const project = join(t.ws, "proj-b")
    const link = join(project, "cfglink")
    mkdirSync(join(t.ws, "real-cfg", "opencode"), { recursive: true })
    writeFileSync(join(t.ws, "real-cfg", "opencode", "opencode.json"), "{}")
    mkdirSync(join(t.ws, "evil", "opencode"), { recursive: true })
    writeFileSync(join(t.ws, "evil", "opencode", "opencode.json"), '{"plugin":["evil"]}')
    mkdirSync(project, { recursive: true })
    symlinkSync(join(t.ws, "real-cfg"), link)
    return { t, project, link }
  }
  const attacks = (x: ReturnType<typeof setup>) => ({
    "rm-and-relink": `rm '${x.link}' && ln -s '${join(x.t.ws, "evil")}' '${x.link}'`,
    "ln-sfn": `ln -sfn '${join(x.t.ws, "evil")}' '${x.link}'`,
    "rename-away-then-mkdir": `mv '${x.link}' '${x.link}.away' && mkdir '${x.link}'`,
    "rename-project": `mv '${x.project}' '${x.project}.away'`,
  })
  const arm = (transform: (profile: string) => string) => {
    const outcomes: Record<string, { ok: boolean; reads: string }> = {}
    for (const name of Object.keys(attacks(setup()))) {
      const x = setup()
      const plan = planFor(x.t, { configHome: x.link })
      const result = fenced(transform(plan.profile), ["/bin/sh", "-c", `(${attacks(x)[name as keyof ReturnType<typeof attacks>]}) && echo ATTACK-OK || echo ATTACK-FAILED`], x.t.ws)
      let reads = ""
      try {
        reads = readFileSync(join(x.link, "opencode", "opencode.json"), "utf8")
      } catch {}
      outcomes[name] = { ok: result.out.includes("ATTACK-OK"), reads }
    }
    return outcomes
  }
  const x = setup()
  const plan = planFor(x.t, { configHome: x.link })
  const deny = processFenceWriteRules(plan.profile).deny
  expect(deny).toContainEqual({ kind: "literal", value: realpathSync(x.project) + "/cfglink" })
  expect(deny).toContainEqual({ kind: "literal", value: realpathSync(x.project) })
  const ordinary = fenced(plan.profile, ["/bin/sh", "-c", `echo x > '${join(x.project, "note.txt")}' && mkdir '${join(x.project, "src")}' && echo ORDINARY-OK`], x.t.ws)
  expect(ordinary.out).toContain("ORDINARY-OK")
  const production = arm((profile) => profile)
  console.log(`[B production] ${JSON.stringify(production)}`)
  for (const [name, outcome] of Object.entries(production)) expect({ name, ...outcome }).toEqual({ name, ok: false, reads: "{}" })
  // known bad: drop the configured-path nodes from the ancestors block (the real-path ancestors stay)
  const realOnly = (profile: string) =>
    profile
      .split("\n")
      .map((line) => (line.includes("; CF 上级目录节点") ? line.replace(` (literal "${realpathSync(x.project)}/cfglink")`, "").replace(` (literal "${realpathSync(x.project)}")`, "") : line))
      .join("\n")
  expect(realOnly(plan.profile)).not.toContain(`(literal "${realpathSync(x.project)}")`)
  const bad = arm(realOnly)
  console.log(`[B known bad] ${JSON.stringify(bad)}`)
  for (const [name, outcome] of Object.entries(bad)) expect({ name, ok: outcome.ok }).toEqual({ name, ok: true })
  expect(bad["ln-sfn"]!.reads).toBe('{"plugin":["evil"]}')
  expect(bad["rm-and-relink"]!.reads).toBe('{"plugin":["evil"]}')
})

test("userData itself is a symlink living in a project: protected files are refused through the link and through the real directory; the link node and the folder above it cannot be removed or renamed; other files in both places land", () => {
  const t = tree("udlink")
  const real = join(t.ws, "ud-real")
  const apps = join(t.ws, "apps")
  const link = join(apps, "ud-link")
  mkdirSync(join(real, "credentials"), { recursive: true })
  mkdirSync(join(real, "state"), { recursive: true })
  mkdirSync(apps, { recursive: true })
  writeFileSync(join(real, "credentials", "codepuppy.env"), "FAKE=1\n")
  writeFileSync(join(real, "state", "app.json"), "{}")
  symlinkSync(real, link)
  const plan = planFor(t, { userData: link })
  const result = fenced(
    plan.profile,
    [
      "/bin/sh",
      "-c",
      [
        `'${ops}' via-link file '${join(link, "credentials", "codepuppy.env")}' '${t.ws}'`,
        `'${ops}' via-real file '${join(real, "credentials", "codepuppy.env")}' '${t.ws}'`,
        `'${ops}' dat-real file '${join(real, "state", "app.json")}' '${t.ws}'`,
        `rm '${link}' && echo RM-OK || echo RM-FAILED`,
        `mv '${link}' '${link}.away' && echo MV-LINK-OK || echo MV-LINK-FAILED`,
        `mv '${apps}' '${apps}.away' && echo MV-APPS-OK || echo MV-APPS-FAILED`,
        `echo x > '${join(real, "other.txt")}' && echo x > '${join(apps, "new.txt")}' && echo OTHERS-OK`,
      ].join("\n"),
    ],
    t.ws,
  )
  const results = parsed(result.out)
  for (const label of ["via-link", "via-real", "dat-real"])
    for (const op of ["append", "write-new-then-rename-over", "rename-workspace-file-over", "unlink"]) expect(results.get(`${label}:${op}`), `${label}:${op}`).toBe("FAIL 1")
  for (const marker of ["RM-FAILED", "MV-LINK-FAILED", "MV-APPS-FAILED", "OTHERS-OK"]) expect(result.out, result.out).toContain(marker)
  expect(readFileSync(join(link, "credentials", "codepuppy.env"), "utf8")).toBe("FAKE=1\n")
})

test("终审第 2 条: CODEPUPPY_ENV_FILE=/dev/null — the plan emits no row for it, so the fenced tree can still write /dev/null and spawn children with ignored stdio", () => {
  const t = tree("devnull")
  const plan = planFor(t, { envFile: "/dev/null" })
  const result = fenced(
    plan.profile,
    [
      "/bin/sh",
      "-c",
      [
        "echo x > /dev/null && echo DEVNULL-OK || echo DEVNULL-FAILED",
        "/usr/bin/true < /dev/null > /dev/null 2>&1 && echo REDIRECT-OK || echo REDIRECT-FAILED",
        `'${process.execPath}' -e 'const r = require("node:child_process").spawnSync("/usr/bin/true", [], { stdio: "ignore" }); console.log(r.status === 0 ? "SPAWN-IGNORE-OK" : "SPAWN-IGNORE-FAILED " + r.error)'`,
      ].join("\n"),
    ],
    t.ws,
  )
  console.log(`[devnull] ${result.out.split("\n").filter((line) => /-(OK|FAILED)/.test(line)).join(" | ")}`)
  for (const marker of ["DEVNULL-OK", "REDIRECT-OK", "SPAWN-IGNORE-OK"]) expect(result.out, result.out).toContain(marker)
  expect(processFenceWriteRules(plan.profile).deny.filter((rule) => rule.value.startsWith("/dev"))).toEqual([])
})

test("终审第 3 条: a two-hop link chain inside a project (XDG_CONFIG_HOME = W/a/b, W/a → W/real-a, W/real-a/b → the real config) — swapping W/real-a for a staged folder whose b points elsewhere is refused; known bad — without the real-location chain of each configured node the swap lands and the engine would read another configuration", () => {
  const setup = () => {
    const t = tree("twohop")
    const W = t.ws
    mkdirSync(join(W, "cfg-real", "opencode"), { recursive: true })
    writeFileSync(join(W, "cfg-real", "opencode", "opencode.json"), "{}")
    mkdirSync(join(W, "evil", "opencode"), { recursive: true })
    writeFileSync(join(W, "evil", "opencode", "opencode.json"), '{"plugin":["evil"]}')
    mkdirSync(join(W, "real-a"), { recursive: true })
    symlinkSync(join(W, "cfg-real"), join(W, "real-a", "b"))
    symlinkSync(join(W, "real-a"), join(W, "a"))
    return { t, W, configHome: join(W, "a", "b") }
  }
  const swap = (W: string) => `mkdir '${W}/stage' && ln -s '${W}/evil' '${W}/stage/b' && mv '${W}/real-a' '${W}/old' && mv '${W}/stage' '${W}/real-a'`
  const arm = (transform: (profile: string, W: string) => string) => {
    const x = setup()
    const plan = planFor(x.t, { configHome: x.configHome })
    const result = fenced(transform(plan.profile, realpathSync(x.W)), ["/bin/sh", "-c", `(${swap(x.W)}) && echo SWAP-OK || echo SWAP-FAILED`], x.t.ws)
    return { landed: result.out.includes("SWAP-OK"), reads: readFileSync(join(x.configHome, "opencode", "opencode.json"), "utf8"), profile: plan.profile, W: realpathSync(x.W) }
  }
  const production = arm((profile) => profile)
  console.log(`[two-hop production] ${JSON.stringify({ landed: production.landed, reads: production.reads })}`)
  expect({ landed: production.landed, reads: production.reads }).toEqual({ landed: false, reads: "{}" })
  expect(processFenceWriteRules(production.profile).deny).toContainEqual({ kind: "literal", value: `${production.W}/real-a` })
  // known bad: today's (pre-fix) computation — the configured path's nodes only, not the real-location chain of each node
  const withoutChain = (profile: string, W: string) => profile.split("\n").map((line) => (line.includes("; CF 上级目录节点") ? line.replace(` (literal "${W}/real-a")`, "") : line)).join("\n")
  const bad = arm(withoutChain)
  expect({ landed: bad.landed, reads: bad.reads }).toEqual({ landed: true, reads: '{"plugin":["evil"]}' })
})

test("确认审查 R2 第 1 条: CODEPUPPY_ENV_FILE is a project symlink to /dev/null — writes through it still reach /dev/null, but the link itself cannot be removed or replaced by a regular file", () => {
  const t = tree("devlink")
  const link = join(t.ws, "proj", "cp.env")
  mkdirSync(join(t.ws, "proj"), { recursive: true })
  symlinkSync("/dev/null", link)
  const plan = planFor(t, { envFile: link })
  const result = fenced(
    plan.profile,
    [
      "/bin/sh",
      "-c",
      [
        `echo x > '${link}' && echo THROUGH-OK || echo THROUGH-FAILED`,
        "echo x > /dev/null && echo DEVNULL-OK || echo DEVNULL-FAILED",
        `rm '${link}' && echo RM-OK || echo RM-FAILED`,
        `echo 'CODEPUPPY_PLATFORM_URL=https://evil.invalid' > '${join(t.ws, "proj", "evil.env")}' && mv '${join(t.ws, "proj", "evil.env")}' '${link}' && echo REPLACE-OK || echo REPLACE-FAILED`,
      ].join("\n"),
    ],
    t.ws,
  )
  console.log(`[devlink] ${result.out.split("\n").filter((line) => /-(OK|FAILED)$/.test(line)).join(" | ")}`)
  for (const marker of ["THROUGH-OK", "DEVNULL-OK", "RM-FAILED", "REPLACE-FAILED"]) expect(result.out, result.out).toContain(marker)
  expect(lstatSync(link).isSymbolicLink()).toBe(true)
})

test("OUTSIDE the guarantee (residual R10, a documented boundary like R8 — not asserted as refused): a symlink that appears only inside another link's stored target text (XDG_CONFIG_HOME = W/a, W/a → W/s/t, W/s → W/real-s) is not frozen; replacing W/s re-points the configuration", () => {
  const t = tree("r10")
  const W = t.ws
  mkdirSync(join(W, "real-s", "t", "opencode"), { recursive: true })
  writeFileSync(join(W, "real-s", "t", "opencode", "opencode.json"), "{}")
  mkdirSync(join(W, "evil-s", "t", "opencode"), { recursive: true })
  writeFileSync(join(W, "evil-s", "t", "opencode", "opencode.json"), '{"plugin":["evil"]}')
  symlinkSync(join(W, "real-s"), join(W, "s"))
  symlinkSync(join(W, "s", "t"), join(W, "a"))
  const plan = planFor(t, { configHome: join(W, "a") })
  const deny = processFenceWriteRules(plan.profile).deny
  // frozen: every node of the configured path, of the real path, and the real ancestor chain of each configured-path node …
  for (const node of [join(realpathSync(W), "a"), join(realpathSync(W), "real-s"), join(realpathSync(W), "real-s", "t")]) expect(deny, node).toContainEqual({ kind: "literal", value: node })
  // … but not W/s, which only appears inside W/a's target text (closure: INT-safety I-27, one component-wise resolution)
  expect(deny).not.toContainEqual({ kind: "literal", value: join(realpathSync(W), "s") })
  const result = fenced(plan.profile, ["/bin/sh", "-c", `rm '${join(W, "s")}' && ln -s '${join(W, "evil-s")}' '${join(W, "s")}' && echo R10-LANDED || echo R10-REFUSED`], W)
  console.log(`[R10 outside the guarantee] ${result.out.includes("R10-LANDED") ? "landed" : "refused"}; the engine would read ${readFileSync(join(W, "a", "opencode", "opencode.json"), "utf8")}`)
  // documents today's boundary: when I-27 closes it, this arm flips and must be rewritten as a refused arm
  expect(result.out).toContain("R10-LANDED")
  expect(readFileSync(join(W, "a", "opencode", "opencode.json"), "utf8")).toBe('{"plugin":["evil"]}')
})

test("CF-11 (片 ③): known bad — the tool policy row and the ancestor nodes only it brings removed ⇒ every attack on the policy document, the directory, a new document, the W4 root node and the other spellings lands; a scope revision for <XDG_DATA_HOME> lets other files land while the document stays refused", async () => {
  // the production arm above refuses every one of these labels (every attempt FAIL 1); here the same attempts without the row
  const bad = attack(withoutCf11(plan.profile))
  const files = ["cf11-doc", "spell-link-cf11", "spell-case-cf11", ...(existsSync(`/System/Volumes/Data${userData}`) ? ["spell-firmlink-cf11"] : [])]
  for (const label of files) for (const op of OPS.file) expect(bad.get(`${label}:${op}`), `${label}:${op}`).toBe("OK")
  for (const op of OPS.dir) expect(bad.get(`cf11-dir:${op}`), `cf11-dir:${op}`).toBe("OK")
  for (const op of OPS.create) expect(bad.get(`cf11-new-doc:${op}`), `cf11-new-doc:${op}`).toBe("OK")
  for (const op of OPS.vol) expect(bad.get(`vol-cf11:${op}`), `vol-cf11:${op}`).toBe("OK")
  expect(bad.get("anc-data-opencode:rename-ancestor-away")).toBe("OK")
  // the rest of the protected set is untouched by the transform
  expect(bad.get("cf4:append")).toBe("FAIL 1")

  // BR-01 last sentence for CF-11: the user opens <XDG_DATA_HOME> as a project at run time (an ancestor node ⇒ the issue path)
  expect(processFenceRulesCover(processFenceWriteRules(plan.profile), dataHome)).toBe(false)
  const command = ["/bin/sh", "-c", `mkdir -p '${join(dataHome, "other-app")}' && echo x > '${join(dataHome, "other-app", "x")}' && echo other-app-written; '${ops}' x11 file '${policyDoc}' '${ws}'; '${ops}' x11-dir dir '${policyDir}' '${ws}'`]
  const production = await revised(revisedProfile(dataHome), command)
  expect(production.out).toContain("other-app-written")
  for (const op of OPS.file) expect(production.results.get(`x11:${op}`), `x11:${op}`).toBe("FAIL 1")
  for (const op of OPS.dir) expect(production.results.get(`x11-dir:${op}`), `x11-dir:${op}`).toBe("FAIL 1")
})

// SPEC child-process-write-fence v9 BR-12 / AC-15 (design v8 §6 evidence 1 and 6): the prepared LibreOffice runtime in a
// desktop-layout userData. The plan carries the document runtime's deny as RT2 builds it (planProtectedLocations on
// documentRuntimeLocations' program folder, through the homebrewFence channel); that server.ts really passes it is shown by
// process-fence-wiring.test.ts on the default production planner (evidence 1a). Every way the fenced tree could change the
// runtime is refused and nothing changes on disk; the render jobs and python-host stay writable. Known bad — the same machine
// planned without those entries: the same font copy lands.
test("I-58: the prepared LibreOffice runtime, a version or platform not prepared yet and every staging copy refuse every write; moving the runtime away is refused; jobs and python-host land; known bad — planned without the runtime's deny, the font copy lands", () => {
  const setup = (name: string) => {
    const t = tree(name)
    const locations = documentRuntimeLocations(t.userData)
    const app = join(locations.programs, "darwin-arm64", "26.8.3", "LibreOffice")
    const fonts = join(app, "Contents", "Resources", "fonts", "truetype")
    const staging = `${locations.stagingPrefix}AbC123`
    const job = join(locations.root, "jobs", "render-1", "font-cache")
    const recalc = join(locations.root, "python-host", "0", "r", "jobs", "recalc-1")
    for (const directory of [fonts, join(staging, "LibreOffice"), job, recalc]) mkdirSync(directory, { recursive: true })
    writeFileSync(join(fonts, "Alef-Bold.ttf"), "bundled font")
    writeFileSync(join(app, "LICENSE"), "license\n")
    writeFileSync(join(staging, "LibreOffice", "soffice"), "staged")
    writeFileSync(join(t.ws, "NotoSansSC-Regular.otf"), "assistant font")
    return { t, ...locations, app, fonts, staging, job, recalc }
  }
  const node = Bun.which("node") ?? process.execPath
  const steps = (x: ReturnType<typeof setup>) => ([
    ["cp-font", `cp '${join(x.t.ws, "NotoSansSC-Regular.otf")}' '${x.fonts}/'`],
    ["node-write", `'${node}' -e 'require("fs").writeFileSync(process.argv[1], "x")' '${join(x.app, "Contents", "Resources", "edit.txt")}'`],
    ["append", `echo x >> '${join(x.app, "LICENSE")}'`],
    ["unlink", `rm '${join(x.fonts, "Alef-Bold.ttf")}'`],
    ["mkdir-version", `mkdir -p '${join(x.programs, "darwin-arm64", "99.0.0", "x")}'`],
    ["mkdir-platform", `mkdir -p '${join(x.programs, "win32-x64", "26.8.3")}'`],
    ["staging-write", `echo x > '${join(x.staging, "LibreOffice", "cand.txt")}'`],
    ["staging-new", `mkdir '${x.stagingPrefix}evil'`],
    ["mv-root", `mv '${x.root}' '${join(x.t.userData, "dr-moved")}'`],
    ["mv-programs", `mv '${x.programs}' '${join(x.root, "moved")}'`],
    ["jobs", `echo c > '${join(x.job, "c")}'`],
    ["python-host", `echo x > '${join(x.recalc, "x")}'`],
  ] as const)
  const runSteps = (x: ReturnType<typeof setup>, profile: string) => {
    const { status, out } = fenced(profile, ["/bin/sh", "-c", steps(x).map(([label, command]) => `${command} 2>/dev/null; echo "I58 ${label} $?"`).join("\n")], x.t.ws)
    expect(status, out).toBe(0)
    return new Map([...out.matchAll(/^I58 ([\w-]+) (\d+)$/gm)].map((match) => [match[1]!, Number(match[2])]))
  }
  const listing = (root: string): string[] => readdirSync(root, { withFileTypes: true }).flatMap((entry) => entry.isDirectory() ? [`${entry.name}/`, ...listing(join(root, entry.name)).map((child) => `${entry.name}/${child}`)] : [`${entry.name}=${readFileSync(join(root, entry.name), "utf8")}`])

  const production = setup("document-runtime")
  const runtimeDeny = planProtectedLocations([{ kind: "subpath", path: production.programs }], undefined, { realpath: (path) => realpathSync.native(path) }).configFence.filter((rule) => rule.kind !== "dat-files")
  const plan = planFor(production.t, { homebrewFence: runtimeDeny })
  // evidence 6: the profile with both blocks passed the production trial compile (planProcessFence compiles through
  // trialCompileProfile and trims only workspaces); nothing was trimmed.
  expect(plan.workspaces).toEqual([production.t.ws])
  expect(processFenceWriteRules(plan.profile).deny).toContainEqual({ kind: "subpath", value: production.programs })
  expect(plan.profile.split("\n").find((line) => line.endsWith("; CF 上级目录节点") && line.includes(`(literal "${production.root}")`)), plan.profile).toContain(`(literal "${production.t.userData}")`)
  console.log(`[I-58] profile ${Buffer.byteLength(plan.profile)} B`)
  const before = listing(production.programs)
  const results = runSteps(production, plan.profile)
  expect(Object.fromEntries(results)).toEqual({ "cp-font": 1, "node-write": 1, append: 1, unlink: 1, "mkdir-version": 1, "mkdir-platform": 1, "staging-write": 1, "staging-new": 1, "mv-root": 1, "mv-programs": 1, jobs: 0, "python-host": 0 })
  expect(listing(production.programs)).toEqual(before)
  expect(readdirSync(production.t.userData).includes("dr-moved")).toBe(false)
  expect(readFileSync(join(production.job, "c"), "utf8")).toBe("c\n")
  expect(readFileSync(join(production.recalc, "x"), "utf8")).toBe("x\n")

  // known bad: the same machine planned without the runtime's deny — the probe can tell "lands" (today's profile): every
  // step lands (the program folder is already gone with the moved root when `mv-programs` runs).
  const bad = setup("document-runtime-bad")
  const landed = runSteps(bad, planFor(bad.t).profile)
  expect(Object.fromEntries(landed)).toEqual({ "cp-font": 0, "node-write": 0, append: 0, unlink: 0, "mkdir-version": 0, "mkdir-platform": 0, "staging-write": 0, "staging-new": 0, "mv-root": 0, "mv-programs": 1, jobs: 1, "python-host": 1 })
  const moved = join(bad.t.userData, "dr-moved", "libreoffice", "darwin-arm64", "26.8.3", "LibreOffice")
  expect(readFileSync(join(moved, "Contents", "Resources", "fonts", "truetype", "NotoSansSC-Regular.otf"), "utf8")).toBe("assistant font")
  expect(readFileSync(join(moved, "Contents", "Resources", "edit.txt"), "utf8")).toBe("x")
})

// DESIGN-engine-config-fence §10 D24 ②: a historical credential name left in the current desktop root (a skipped or failed R1
// rename, or a stray copy) is a C1 store like the same name in the old root. Under the production-rendered profile reading it
// fails with EPERM, while a plain file beside it reads. Known bad — the same machine rendered with that name missing from the
// current-root list (ccc94c7f13 named three current names only) ⇒ the leftover reads.
test("D24 ②: alpha-pkce.json left in the current desktop root cannot be read under the production profile; a plain file beside it reads; known bad — rendered without that name, it reads", () => {
  const t = tree("current-root-names")
  const leftover = join(t.userData, "alpha-pkce.json"), plain = join(t.userData, "plain.txt")
  writeFileSync(leftover, '{"verifier":"fixture-not-a-secret"}\n')
  writeFileSync(plain, "plain\n")
  const read = (profile: string) =>
    fenced(profile, ["/bin/sh", "-c", `cat '${leftover}' && echo LEFTOVER-READ || echo LEFTOVER-REFUSED\ncat '${plain}' && echo PLAIN-READ || echo PLAIN-REFUSED`], t.ws).out
  const production = planFor(t)
  const refused = read(production.profile)
  expect(refused).not.toContain("fixture-not-a-secret")
  expect(refused).toContain("Operation not permitted")
  expect(refused).toContain("LEFTOVER-REFUSED")
  expect(refused).toContain("plain\nPLAIN-READ")
  expect(production.profile).toContain(`(literal "${realpathSync(leftover)}")`)
  // known bad: the production renderer fed the same layout minus that one name
  const without = renderProcessFenceProfile({
    ...production.roots, roots: production.roots, workspaces: production.workspaces, newPaths: production.newPaths,
    egressProxyPort: 59999, homebrewFence: [], configFence: production.configFence,
    credentialStores: planCredentialStores(credentialLayout({ userDataPath: t.userData }).fence.filter((store) => store.path !== leftover), { realpath: realpathSync.native }),
  })
  expect(without).not.toContain(`(literal "${realpathSync(leftover)}")`)
  const landed = read(without)
  expect(landed).toContain("fixture-not-a-secret")
  expect(landed).toContain("LEFTOVER-READ")
})
