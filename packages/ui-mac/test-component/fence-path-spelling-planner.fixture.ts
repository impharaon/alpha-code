// Test fixture (D21): the production planner run under Electron — Bun's own realpath folds the Data-volume spelling into the
// plain one (FI/k87 realpath.out), Electron's keeps it, so the fault only exists here. Every input the user can spell (HOME, the
// default workspace, XDG roots, userData, a stored workspace) is spelled `/System/Volumes/Data/…`; the folders are made through the
// plain spelling first. The planner's realpath is the server wiring under test: `fence` = fenceRealpath (server.ts),
// `native` = realpathSync.native (the wiring before D21, ccc94c7f13).
import { mkdirSync, realpathSync, statSync } from "node:fs"
import { join } from "node:path"
import { credentialLayout } from "../../ext/host/main/codepuppy-secret-files"
import { engineGlobalConfigDirectory, resolveEngineStoragePaths, standaloneOpenCodeConfigDirectory } from "../src/main/engine-paths"
import { planProcessFence } from "../src/main/process-fence-plan"
import { fenceRealpath } from "../../ext/host/main/process-fence-profile"

const root = process.env.CODEPUPPY_FENCE_SPELLING_ROOT!
const arm = process.env.CODEPUPPY_FENCE_SPELLING_ARM
const spelled = `/System/Volumes/Data${root}`
const state = join(root, "state")
for (const directory of [join(root, "home"), state, join(root, "A", ".config", "opencode"), join(root, "install")]) mkdirSync(directory, { recursive: true })
const home = join(spelled, "home"), workspace = join(spelled, "A")
const sidecarEnv = { XDG_CONFIG_HOME: join(workspace, ".config") }
const userDataPath = join(spelled, "install")
const plan = planProcessFence(
  {
    engineStorage: resolveEngineStoragePaths({ packaged: false, channel: "dev", env: { XDG_DATA_HOME: join(home, ".local", "share"), XDG_CACHE_HOME: join(home, ".cache"), XDG_STATE_HOME: join(home, ".local", "state") }, home, userDataPath }),
    standaloneConfigDirectory: standaloneOpenCodeConfigDirectory(sidecarEnv, home),
    engineConfigDirectory: engineGlobalConfigDirectory(userDataPath),
    userDataPath,
    sidecarEnv,
    egressProxyPort: 59999,
    addon: { packaged: true, resourcesPath: root, moduleDir: root, exists: () => true },
    carriedWorkspaces: [],
    homebrewFence: [],
    credentialStores: credentialLayout({ userDataPath }).fence,
  },
  {
    homeDir: () => home, appStateRoot: () => state, codepuppyGlobalRoot: () => join(state, "env", "dev"), defaultWorkspace: () => workspace,
    readWorkspaces: () => [workspace],
    realpath: arm === "native" ? (path) => realpathSync.native(path) : (path) => fenceRealpath(path),
    isDirectory: (path) => statSync(path).isDirectory(), mkdirp: (path) => void mkdirSync(path, { recursive: true }), compile: () => ({ ok: true }), log: () => {},
  },
)
console.log(JSON.stringify({ profile: plan.profile, rawRealpath: realpathSync.native(workspace) }))
