// DESIGN-engine-config-fence D21 known-bad ① ⑥ (I-87): the production planner, run under Electron — Bun's own realpath folds
// the Data-volume spelling into the plain one (FI/k87 realpath.out), Electron's keeps it, so the fault only exists here.
// Every input the user can spell (XDG roots, userData, a workspace) is spelled `/System/Volumes/Data/…`; the planner's realpath
// is the server wiring under test: `fence` = fenceRealpath (server.ts after D21), `native` = realpathSync.native (ccc94c7f13).
import { mkdirSync, realpathSync, statSync } from "node:fs"
import { join } from "node:path"
import { credentialLayout } from "./codepuppy-secret-files"
import { engineGlobalConfigDirectory, resolveEngineStoragePaths, standaloneOpenCodeConfigDirectory } from "./engine-paths"
import { planProcessFence } from "./process-fence-plan"
import { fenceRealpath } from "./process-fence-profile"

const root = process.env.CODEPUPPY_FENCE_SPELLING_ROOT!
const arm = process.env.CODEPUPPY_FENCE_SPELLING_ARM
const spelled = `/System/Volumes/Data${root}`
const home = join(root, "home"), state = join(root, "state"), workspace = join(root, "A")
for (const directory of [home, state, join(workspace, ".config", "opencode"), join(root, "install")]) mkdirSync(directory, { recursive: true })
const sidecarEnv = { XDG_CONFIG_HOME: join(spelled, "A", ".config") }
const userDataPath = join(spelled, "install")
const plan = planProcessFence(
  {
    engineStorage: resolveEngineStoragePaths({ packaged: false, channel: "dev", env: { XDG_DATA_HOME: join(spelled, "home", ".local", "share"), XDG_CACHE_HOME: join(spelled, "home", ".cache"), XDG_STATE_HOME: join(spelled, "home", ".local", "state") }, home, userDataPath }),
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
    readWorkspaces: () => [join(spelled, "A")],
    realpath: arm === "native" ? (path) => realpathSync.native(path) : (path) => fenceRealpath(path),
    isDirectory: (path) => statSync(path).isDirectory(), mkdirp: (path) => void mkdirSync(path, { recursive: true }), compile: () => ({ ok: true }), log: () => {},
  },
)
console.log(JSON.stringify({ profile: plan.profile, rawRealpath: realpathSync.native(join(spelled, "A")) }))
