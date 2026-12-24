import { existsSync, readFileSync, renameSync } from "node:fs"
import { CODEPUPPY_SETTINGS_DEFAULTS, type CodePuppySettings } from "../shared/settings-adapters"
import type { CodePuppyEndpoints } from "../../../ext/host/shared/codepuppy-config"
import type { SurfaceFailure } from "./codepuppy-surfaces"
import type { SurfaceId } from "../shared/codepuppy-surfaces"
import { layoutPaths } from "../../../ext/host/main/user-data-layout"

export type UserSettingsV1 = {
  v: 1
  ui: CodePuppySettings
  desktop: { defaultServerUrl?: string; wslServers?: unknown[]; pinchZoomEnabled?: boolean }
  updater: Record<string, unknown>
  endpoints: Partial<CodePuppyEndpoints>
}
export type AppStateV1 = {
  v: 1
  cloudScheduleLastPull?: string
  newLayoutSeeded?: boolean
  customAgentsSeeded?: boolean
  cloudPendingRuns: unknown[]
  cloudAwaitingAdmission?: unknown[]
  surfaceFailures?: Partial<Record<SurfaceId, SurfaceFailure>>
}

/** Each writer reads immediately before its synchronous update so sibling fields survive. */
export function readUserSettings(userDataPath: string, log: (line: string) => void = console.warn): UserSettingsV1 {
  return readUserSettingsFile(layoutPaths(userDataPath).settings, log)
}

export function readUserSettingsFile(file: string, log: (line: string) => void = console.warn): UserSettingsV1 {
  const defaults: UserSettingsV1 = {
    v: 1,
    ui: structuredClone(CODEPUPPY_SETTINGS_DEFAULTS),
    desktop: {},
    updater: {},
    endpoints: {},
  }
  if (!existsSync(file)) return defaults
  try {
    const value: unknown = JSON.parse(readFileSync(file, "utf8"))
    if (!value || typeof value !== "object" || Array.isArray(value) || !("v" in value) || value.v !== 1)
      throw new Error("invalid settings")
    const document = value as Partial<UserSettingsV1>
    const record = (input: unknown) => !!input && typeof input === "object" && !Array.isArray(input)
    return {
      ...defaults,
      ...document,
      v: 1,
      desktop: record(document.desktop) ? document.desktop! : {},
      updater: record(document.updater) ? document.updater! : {},
      endpoints: record(document.endpoints) ? document.endpoints! : {},
    }
  } catch {
    try {
      renameSync(file, `${file}.corrupt-${Date.now()}`)
    } catch {
      /* keep defaults even if quarantine fails */
    }
    log("settings.json unreadable/corrupt — using defaults")
    return defaults
  }
}

export function readAppState(userDataPath: string, log: (line: string) => void = console.warn): AppStateV1 {
  const file = layoutPaths(userDataPath).app
  if (!existsSync(file)) return { v: 1, cloudPendingRuns: [] }
  try {
    const value: unknown = JSON.parse(readFileSync(file, "utf8"))
    if (!value || typeof value !== "object" || Array.isArray(value) || !("v" in value) || value.v !== 1)
      throw new Error("invalid app state")
    return { cloudPendingRuns: [], ...value } as AppStateV1
  } catch {
    log("state/app.json unreadable/corrupt — treating as empty")
    return { v: 1, cloudPendingRuns: [] }
  }
}
