import { USER_DATA_LAYOUT } from "./user-data-layout"

export const SETTINGS_STORE = "opencode.settings"
/** 更新器设置的 electron-store 名(userData 根下的文件名);store 与围栏的受保护配置清单都取这一个(SPEC-engine-config-fence CF-7)。 */
export const UPDATER_STORE = "opencode.updater"
export const RENDERER_SETTINGS_STORE = "default.dat"
export const RENDERER_SETTINGS_KEY = "settings.v3"
export const DEFAULT_SERVER_URL_KEY = "defaultServerUrl"
export const WSL_SERVERS_KEY = "wslServers"
export const PINCH_ZOOM_ENABLED_KEY = "pinchZoomEnabled"
// opencode.settings 里的三个一次性标记;升级迁移(naming-migration.ts)把旧名键改到这里的新名。
export const CLOUD_SCHEDULE_LAST_PULL_KEY = "codepuppyCloudScheduleLastPull"
export const NEW_LAYOUT_SEEDED_KEY = "codepuppyNewLayoutSeeded"
export const CUSTOM_AGENTS_SEEDED_KEY = "codepuppyCustomAgentsSeeded"
/** 还没取回的云任务结果(cloud-run-tracker I9),跨退出重开存活。 */
export const CLOUD_PENDING_RUNS_KEY = "codepuppyCloudPendingRuns"
/** #1897:已落盘、还没被发起会话受理的云任务回流(cloud-run-tracker),跨退出重开存活。 */
export const CLOUD_AWAITING_ADMISSION_KEY = "codepuppyCloudAwaitingAdmission"

export const GENERIC_SETTINGS_ACCESS_ERROR =
  "default.dat/settings.v3 is reserved for the typed Settings adapter"
export const GENERIC_STORE_NAME_ERROR = "generic renderer store name must be a platform-safe filename"
export const GENERIC_STORE_RESERVED_ERROR = "generic renderer store name is a main-owned user data file"
export const GENERIC_STORE_UNKNOWN_ERROR = "generic renderer store name is not a renderer store"

// #1857:renderer 经通用存储 IPC 能碰的只有它自己的 store —— default.dat 与 opencode.<…>.dat(全局 / 工作区 / 草稿 / 窗口,
// codepuppy-app/src/utils/persist.ts 动态生成)。main 自己的文件(USER_DATA_LAYOUT:端点、鉴权、密钥…;以及
// opencode.settings / opencode.updater 这类不带 .dat 的 main store)一律拒绝。
const RENDERER_STORE_NAME = /^(default|opencode\.[A-Za-z0-9._-]+)\.dat$/
const MAIN_OWNED_FILES: ReadonlySet<string> = new Set(Object.values(USER_DATA_LAYOUT).map((name) => name.toLowerCase()))

export function normalizeGenericStoreName(name: string) {
  if (/[\\/]/.test(name)) throw new Error(GENERIC_STORE_NAME_ERROR)
  return normalizeNtfsBaseComponent(name)
}

export function isRendererSettingsAuthorityTarget(name: string, key?: string) {
  if (normalizeGenericStoreName(name) !== RENDERER_SETTINGS_STORE) return false
  return key === undefined || normalizeNtfsBaseComponent(key) === RENDERER_SETTINGS_KEY
}

/** Every generic store IPC (get/set/delete/clear/keys/length) opens only a renderer store (#1857). */
export function assertGenericStoreName(name: string) {
  if (MAIN_OWNED_FILES.has(normalizeGenericStoreName(name))) throw new Error(GENERIC_STORE_RESERVED_ERROR)
  if (!RENDERER_STORE_NAME.test(name)) throw new Error(GENERIC_STORE_UNKNOWN_ERROR)
}

/** The generic renderer store bridge must never read, mutate, delete, or clear Settings authority. */
export function assertGenericStoreAccess(name: string, key?: string) {
  if (isRendererSettingsAuthorityTarget(name, key)) throw new Error(GENERIC_SETTINGS_ACCESS_ERROR)
  assertGenericStoreName(name)
}

function normalizeNtfsBaseComponent(value: string) {
  const colon = value.indexOf(":")
  return value.slice(0, colon < 0 ? value.length : colon).replace(/[ .]+$/u, "").toLowerCase()
}
