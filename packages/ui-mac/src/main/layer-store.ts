import { CODEPUPPY_SETTINGS_DEFAULTS, type CodePuppySettings } from "../shared/settings-adapters"
import { readFileSync, existsSync } from "node:fs"
import { join } from "node:path"
import {
  SETTINGS_STORE,
  UPDATER_STORE,
  RENDERER_SETTINGS_STORE,
  RENDERER_SETTINGS_KEY,
  CLOUD_SCHEDULE_LAST_PULL_KEY,
  NEW_LAYOUT_SEEDED_KEY,
  CUSTOM_AGENTS_SEEDED_KEY,
  CLOUD_PENDING_RUNS_KEY,
  CLOUD_AWAITING_ADMISSION_KEY,
  WSL_SERVERS_KEY,
} from "./store-keys"
import { layoutPaths } from "../../../ext/host/main/user-data-layout"
import { readUserSettings, readAppState } from "./layer-state"
import { writeLayerFile } from "../../../ext/host/main/layer-file"

const APP_KEYS: Record<string, string> = {
  [CLOUD_SCHEDULE_LAST_PULL_KEY]: "cloudScheduleLastPull",
  [NEW_LAYOUT_SEEDED_KEY]: "newLayoutSeeded",
  [CUSTOM_AGENTS_SEEDED_KEY]: "customAgentsSeeded",
  [CLOUD_PENDING_RUNS_KEY]: "cloudPendingRuns",
  [CLOUD_AWAITING_ADMISSION_KEY]: "cloudAwaitingAdmission",
}

// Keep the IPC/store names; only the owning document and field change.
export function createLayerStore(userData: string, name = SETTINGS_STORE) {
  if (!name || name.includes("/") || name.includes("\\") || name.includes("..")) throw new Error("invalid store name")
  const paths = layoutPaths(userData)
  const settings = [SETTINGS_STORE, UPDATER_STORE, RENDERER_SETTINGS_STORE].includes(name)
  const uiFile = join(paths.ui, name)
  const file = settings ? paths.settings : uiFile
  const readUi = (): Record<string, unknown> => {
    if (!existsSync(uiFile)) return {}
    try {
      const value: unknown = JSON.parse(readFileSync(uiFile, "utf8"))
      return value && typeof value === "object" && !Array.isArray(value) ? (value as Record<string, unknown>) : {}
    } catch {
      return {}
    }
  }
  const field = name === UPDATER_STORE ? "updater" : "desktop"
  const read = (): Record<string, unknown> => {
    if (name === RENDERER_SETTINGS_STORE)
      return { ...readUi(), [RENDERER_SETTINGS_KEY]: JSON.stringify(readUserSettings(userData).ui) }
    if (settings) {
      const state = name === SETTINGS_STORE ? (readAppState(userData) as unknown as Record<string, unknown>) : {}
      const values = readUserSettings(userData)[field]
      return {
        ...values,
        ...(name === SETTINGS_STORE && "wslServers" in values && Array.isArray(values.wslServers)
          ? { [WSL_SERVERS_KEY]: { servers: values.wslServers } }
          : {}),
        ...(name === SETTINGS_STORE
          ? Object.fromEntries(
              Object.entries(APP_KEYS)
                .filter(([, key]) => state[key] !== undefined)
                .map(([key, value]) => [key, state[value]]),
            )
          : {}),
      }
    }
    return readUi()
  }
  const update = (key: string, value: unknown, remove = false) => {
    if (name === SETTINGS_STORE && APP_KEYS[key]) {
      const state = readAppState(userData) as unknown as Record<string, unknown>
      if (remove) delete state[APP_KEYS[key]]
      if (!remove) state[APP_KEYS[key]] = key === CLOUD_SCHEDULE_LAST_PULL_KEY ? String(value) : value
      writeLayerFile(paths.app, JSON.stringify(state))
      return
    }
    if (name === RENDERER_SETTINGS_STORE && key !== RENDERER_SETTINGS_KEY) {
      const document = readUi()
      if (remove) delete document[key]
      if (!remove) document[key] = value
      writeLayerFile(uiFile, JSON.stringify(document))
      return
    }
    if (settings) {
      const document = readUserSettings(userData)
      if (name === RENDERER_SETTINGS_STORE) {
        if (key !== RENDERER_SETTINGS_KEY) return
        document.ui = remove
          ? structuredClone(CODEPUPPY_SETTINGS_DEFAULTS)
          : typeof value === "string"
            ? JSON.parse(value)
            : (value as CodePuppySettings)
      } else {
        const values = document[field] as Record<string, unknown>
        if (remove) delete values[key]
        if (!remove)
          values[key] =
            key === WSL_SERVERS_KEY && value && typeof value === "object" && "servers" in value ? value.servers : value
      }
      writeLayerFile(file, JSON.stringify(document))
      return
    }
    const document = read()
    if (remove) delete document[key]
    if (!remove) document[key] = value
    writeLayerFile(file, JSON.stringify(document))
  }
  return {
    path: file,
    get store() {
      return read()
    },
    get: (key: string) => read()[key],
    set: (key: string, value: unknown) => update(key, value),
    delete: (key: string) => update(key, undefined, true),
    clear() {
      Object.keys(read()).forEach((key) => update(key, undefined, true))
    },
  }
}
