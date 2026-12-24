import { readdirSync } from "node:fs"

import { isEditorBundleId } from "../shared/editor-apps"
import { MEMORY_CONTEXT_MAX_ITEMS } from "../../../ext/host/shared/memory-context"
import { packagesStore } from "./packages-store/service"
import { layoutPaths } from "../../../ext/host/main/user-data-layout"
import { writeLayerFile } from "../../../ext/host/main/layer-file"
import { readUserSettingsFile } from "./layer-state"
import { createHash } from "node:crypto"
import { closeSync, existsSync, fsyncSync, mkdirSync, openSync, renameSync, unlinkSync, writeFileSync } from "node:fs"
import { dirname } from "node:path"


import { fsyncDirRequiredSync, fsyncFileSync } from "../../../ext/host/main/ext-atomic-fs"
import { writeFileDurableAtomicSync, type DurableAtomicFileSystem, type DurableAtomicWriteOptions } from "./settings-durable-writer"
import { CODEPUPPY_SETTINGS_DEFAULTS, type CodePuppySettings, type ExtensionStorageResult, type ExtensionStorageSnapshot, type SettingsAuthority, type SettingsReadResult, type SettingsValidateResult, type SettingsWriteResult } from "../shared/settings-adapters"


const REVISION_PATTERN = /^s1:[0-9a-f]{64}$/
const MAX_MODEL_REF_CHARS = 300
const MAX_FONT_CHARS = 256
const MAX_KEYBINDS = 1_000
const MAX_KEYBIND_CHARS = 256
const MAX_SOUND_ID_CHARS = 64
const INVALID = Symbol("invalid")

export type SettingsAdapterOptions = {
  onCommitPoint?: DurableAtomicWriteOptions["onCommitPoint"]
  /** Test-only syscall seam for the durable atomic helper. */
  fileSystem?: DurableAtomicFileSystem
}

export function createSettingsAdapter(file: string, options?: SettingsAdapterOptions) {
  // Resolve once to the same fixed syscall shape used by tests; the private default identity cannot cross this boundary.
  const durableAtomicOptions: DurableAtomicWriteOptions = {
    fileSystem: options?.fileSystem ?? {
      mkdirSync: (dir, mkdirOptions) => mkdirSync(dir, { ...mkdirOptions, mode: 0o700 }),
      writeFileSync: (writtenFile, data) => {
        // Keep the existing exclusive temporary-file boundary and crash probes. All content writes
        // use the layer writer; the outer writer still requires the final directory fsync.
        const fd = openSync(writtenFile, "wx", 0o600)
        closeSync(fd)
        writeLayerFile(writtenFile, data)
      },
      openSync: (openedFile, flags) => openSync(openedFile, flags),
      fsyncSync: (fd) => fsyncSync(fd),
      closeSync: (fd) => closeSync(fd),
      renameSync: (from, to) => renameSync(from, to),
      unlinkSync: (unlinkedFile) => unlinkSync(unlinkedFile),
    },
    onCommitPoint: options?.onCommitPoint,
  }
  return {
    read(): SettingsReadResult {
      const current = readCurrent(file)
      if (current.kind === "valid") return { ok: true, ...current.authority }
      if (current.kind === "invalid") return { ok: false, code: "authority-invalid", revision: current.revision }
      return { ok: false, code: "read-failed" }
    },
    validate(value: unknown): SettingsValidateResult {
      return decodeSettings(value, false) ? { ok: true } : { ok: false, code: "invalid-input" }
    },
    write(input: unknown): SettingsWriteResult {
      const envelope = object(input)
      if (!envelope || !keysAllowed(envelope, ["value", "expectedRevision"])) {
        return { ok: false, code: "invalid-input" }
      }
      const value = decodeSettings(envelope.value, false)
      if (
        !value ||
        typeof envelope.expectedRevision !== "string" ||
        !REVISION_PATTERN.test(envelope.expectedRevision)
      ) {
        return { ok: false, code: "invalid-input" }
      }
      const current = readCurrent(file)
      if (current.kind === "failed") return { ok: false, code: "read-failed" }
      const json = JSON.stringify(value)
      if (current.kind === "valid" && JSON.stringify(current.authority.value) === json) {
        try {
          if (existsSync(file)) {
            fsyncFileSync(file)
            fsyncDirRequiredSync(dirname(file))
          }
        } catch {
          return writeFailure(readCurrent(file))
        }
        return { ok: true, changed: false, ...current.authority }
      }
      const revision = current.kind === "valid" ? current.authority.revision : current.revision
      if (revision !== envelope.expectedRevision) {
        return {
          ok: false,
          code: "revision-conflict",
          ...(current.kind === "valid" ? { authoritative: current.authority } : {}),
          revision,
        }
      }
      try {
        const document = readSettingsDocument(file)
        document.ui = value
        writeFileDurableAtomicSync(file, JSON.stringify(document, null, "\t"), durableAtomicOptions)
      } catch {
        return writeFailure(readCurrent(file))
      }
      const saved = readCurrent(file)
      if (saved.kind === "valid" && JSON.stringify(saved.authority.value) === json) {
        return { ok: true, changed: true, ...saved.authority }
      }
      return writeFailure(saved)
    },
  }
}

export function createExtensionStorageAdapter(userDataPath: string) {
  const current: { state: ExtensionStorageSnapshot["state"]; result: ExtensionStorageResult | null } = { state: "not-run", result: null }
  const inspect = () => {
    const paths = layoutPaths(userDataPath)
    const live = packagesStore().read(db => new Set(db.prepare("SELECT content_digest AS digest FROM packages WHERE content_digest IS NOT NULL UNION SELECT runtime_digest AS digest FROM components WHERE runtime_digest IS NOT NULL").all().map(row => String(row.digest).slice(7))))
    const dirs = [paths.packages, paths.runtime].flatMap(root => existsSync(root) ? readdirSync(root) : [])
    return { blobsTotal: dirs.length, sweepableCount: dirs.filter(name => !live.has(name)).length }
  }
  const run = async (collect: boolean): Promise<ExtensionStorageResult> => {
    if (current.state === "checking" || current.state === "collecting") return emptyStorageResult("busy")
    current.state = collect ? "collecting" : "checking"
    try {
      const before = inspect()
      if (collect) await packagesStore().mutate("set-state", async () => {}, () => ({ value: undefined, afterCommit: [{ kind: "gc" }] }))
      const after = inspect()
      current.result = { code: "ok", ...after, sweptCount: before.blobsTotal - after.blobsTotal, keptByGrace: 0, warningCount: collect ? after.sweepableCount : 0 }
    } catch { current.result = emptyStorageResult("fail-closed") }
    current.state = "ready"
    return { ...current.result }
  }
  return { snapshot(): ExtensionStorageSnapshot { return current.state === "ready" && current.result ? { state: "ready", result: { ...current.result } } : { state: current.state as "not-run" | "checking" | "collecting", result: null } }, inspect: () => run(false), collect: () => run(true) }
}

type CurrentSettings =
  | { kind: "valid"; authority: SettingsAuthority }
  | { kind: "invalid"; revision: string }
  | { kind: "failed" }

function readCurrent(file: string): CurrentSettings {
  try {
    const raw = readSettingsDocument(file).ui
    const parsed = raw ?? {}
    if (parsed === INVALID) return { kind: "invalid", revision: revision(raw) }
    const value = decodeSettings(parsed, true)
    if (!value) return { kind: "invalid", revision: revision(raw) }
    return { kind: "valid", authority: { value, revision: revision(JSON.stringify(value)) } }
  } catch {
    return { kind: "failed" }
  }
}

function readSettingsDocument(file: string) {
  return readUserSettingsFile(file) as unknown as Record<string, unknown>
}

function revision(value: unknown) {
  return `s1:${createHash("sha256")
    .update(typeof value === "string" ? value : JSON.stringify(value))
    .digest("hex")}`
}

function writeFailure(current: CurrentSettings): SettingsWriteResult {
  if (current.kind === "valid") return { ok: false, code: "write-failed", authoritative: current.authority }
  if (current.kind === "invalid") return { ok: false, code: "write-failed", revision: current.revision }
  return { ok: false, code: "write-failed" }
}

function decodeSettings(value: unknown, allowMissing: boolean): CodePuppySettings | undefined {
  const root = object(value)
  if (!root || !keysAllowed(root, ["general", "appearance", "keybinds", "permissions", "memory", "models", "notifications", "sounds"]))
    return
  const general = decodeGeneral(root.general, allowMissing)
  const appearance = decodeAppearance(root.appearance, allowMissing)
  const keybinds = decodeKeybinds(root.keybinds, allowMissing)
  const permissions = decodeBooleans(
    root.permissions,
    ["autoApprove"],
    CODEPUPPY_SETTINGS_DEFAULTS.permissions,
    allowMissing,
  )
  const memory = decodeBooleans(root.memory, ["inject"], CODEPUPPY_SETTINGS_DEFAULTS.memory, allowMissing)
  const memorySource = group(root.memory, allowMissing)
  const maxItems = memorySource ? numberValue(memorySource, "maxItems", CODEPUPPY_SETTINGS_DEFAULTS.memory.maxItems, allowMissing) : INVALID
  const notifications = decodeBooleans(
    root.notifications,
    ["agent", "permissions", "errors"],
    CODEPUPPY_SETTINGS_DEFAULTS.notifications,
    allowMissing,
  )
  const sounds = decodeSounds(root.sounds, allowMissing)
  const models = decodeModels(root.models, allowMissing)
  if (!general || !appearance || !keybinds || !permissions || !memory || !models || !notifications || !sounds) return
  if (root.memory !== undefined && !keysAllowed(root.memory as Record<string, unknown>, ["inject", "maxItems"])) return
  if (maxItems === INVALID || maxItems < 1 || maxItems > MEMORY_CONTEXT_MAX_ITEMS) return
  return {
    general,
    appearance,
    keybinds,
    permissions: { autoApprove: permissions.autoApprove },
    memory: { inject: memory.inject, maxItems },
    models,
    notifications: {
      agent: notifications.agent,
      permissions: notifications.permissions,
      errors: notifications.errors,
    },
    sounds,
  }
}

function decodeGeneral(value: unknown, allowMissing: boolean): CodePuppySettings["general"] | undefined {
  const source = group(value, allowMissing)
  const keys = [
    "autoSave",
    "releaseNotes",
    "followup",
    "showFileTree",
    "showNavigation",
    "showSearch",
    "showStatus",
    "showTerminal",
    "showReasoningSummaries",
    "shellToolPartsExpanded",
    "editToolPartsExpanded",
    "showSessionProgressBar",
    "showCustomAgents",
    "openFilesWith",
    "mobileTitlebarPosition",
    "newLayoutDesigns",
    "layoutTransitionEligible",
    "newInterfaceNoticeDismissed",
    "shouldDisplayTabsToast",
  ]
  if (!source || !keysAllowed(source, keys)) return
  const booleans = decodeBooleans(
    source,
    keys.filter(
      (key) =>
        key !== "followup" &&
        key !== "openFilesWith" &&
        key !== "mobileTitlebarPosition" &&
        key !== "newLayoutDesigns" &&
        key !== "layoutTransitionEligible" &&
        key !== "newInterfaceNoticeDismissed" &&
        key !== "shouldDisplayTabsToast",
    ),
    CODEPUPPY_SETTINGS_DEFAULTS.general,
    allowMissing,
  )
  const followup = stringValue(source, "followup", CODEPUPPY_SETTINGS_DEFAULTS.general.followup, allowMissing)
  const mobileTitlebarPosition = stringValue(
    source,
    "mobileTitlebarPosition",
    CODEPUPPY_SETTINGS_DEFAULTS.general.mobileTitlebarPosition,
    allowMissing,
  )
  if (!booleans || followup === INVALID || (followup !== "queue" && followup !== "steer")) return
  const openFilesWith = stringValue(source, "openFilesWith", CODEPUPPY_SETTINGS_DEFAULTS.general.openFilesWith, allowMissing)
  if (openFilesWith === INVALID || (openFilesWith !== "" && !isEditorBundleId(openFilesWith))) return
  if (
    mobileTitlebarPosition === INVALID ||
    (mobileTitlebarPosition !== "top" && mobileTitlebarPosition !== "bottom")
  )
    return
  if (source.newLayoutDesigns !== undefined && typeof source.newLayoutDesigns !== "boolean") return
  if (source.layoutTransitionEligible !== undefined && typeof source.layoutTransitionEligible !== "boolean") return
  if (source.newInterfaceNoticeDismissed !== undefined && typeof source.newInterfaceNoticeDismissed !== "boolean")
    return
  if (source.shouldDisplayTabsToast !== undefined && typeof source.shouldDisplayTabsToast !== "boolean") return
  return {
    autoSave: booleans.autoSave,
    releaseNotes: booleans.releaseNotes,
    followup,
    showFileTree: booleans.showFileTree,
    showNavigation: booleans.showNavigation,
    showSearch: booleans.showSearch,
    showStatus: booleans.showStatus,
    showTerminal: booleans.showTerminal,
    showReasoningSummaries: booleans.showReasoningSummaries,
    shellToolPartsExpanded: booleans.shellToolPartsExpanded,
    editToolPartsExpanded: booleans.editToolPartsExpanded,
    showSessionProgressBar: booleans.showSessionProgressBar,
    showCustomAgents: booleans.showCustomAgents,
    openFilesWith,
    mobileTitlebarPosition,
    ...(typeof source.newLayoutDesigns === "boolean" ? { newLayoutDesigns: source.newLayoutDesigns } : {}),
    ...(typeof source.layoutTransitionEligible === "boolean"
      ? { layoutTransitionEligible: source.layoutTransitionEligible }
      : {}),
    ...(typeof source.newInterfaceNoticeDismissed === "boolean"
      ? { newInterfaceNoticeDismissed: source.newInterfaceNoticeDismissed }
      : {}),
    // #1476:上游「Introducing tabs」推广卡与本产品无关 —— 读写两侧一律钉为 false。上游设置层见到
    // 一个布尔值就不再自行判定是否展示(packages/app settings.tsx),推广卡因此永不出现;不改上游文件。
    shouldDisplayTabsToast: false,
  }
}

function decodeAppearance(value: unknown, allowMissing: boolean): CodePuppySettings["appearance"] | undefined {
  const source = group(value, allowMissing)
  if (!source || !keysAllowed(source, ["fontSize", "mono", "sans", "terminal", "colorScheme"])) return
  const fontSize = numberValue(source, "fontSize", CODEPUPPY_SETTINGS_DEFAULTS.appearance.fontSize, allowMissing)
  const mono = stringValue(source, "mono", CODEPUPPY_SETTINGS_DEFAULTS.appearance.mono, allowMissing)
  const sans = stringValue(source, "sans", CODEPUPPY_SETTINGS_DEFAULTS.appearance.sans, allowMissing)
  const terminal = stringValue(source, "terminal", CODEPUPPY_SETTINGS_DEFAULTS.appearance.terminal, allowMissing)
  const colorScheme = stringValue(source, "colorScheme", CODEPUPPY_SETTINGS_DEFAULTS.appearance.colorScheme, allowMissing)
  if (fontSize === INVALID || fontSize < 8 || fontSize > 72) return
  if (colorScheme !== "system" && colorScheme !== "light" && colorScheme !== "dark") return
  if (mono === INVALID || sans === INVALID || terminal === INVALID) return
  if ([mono, sans, terminal].some((font) => font.length > MAX_FONT_CHARS)) return
  return { fontSize, mono, sans, terminal, colorScheme }
}

function decodeKeybinds(value: unknown, allowMissing: boolean): Record<string, string> | undefined {
  const source = group(value, allowMissing)
  if (!source || Object.keys(source).length > MAX_KEYBINDS) return
  if (
    !Object.entries(source).every(
      ([key, binding]) =>
        safeKey(key) &&
        key.length <= MAX_KEYBIND_CHARS &&
        typeof binding === "string" &&
        binding.length <= MAX_KEYBIND_CHARS,
    )
  )
    return
  return Object.fromEntries(Object.entries(source) as Array<[string, string]>)
}

/** 新对话默认模型:`服务商 id/模型 id` 或空串(自动)。 */
function decodeModels(value: unknown, allowMissing: boolean): CodePuppySettings["models"] | undefined {
  const source = group(value, allowMissing)
  if (!source || !keysAllowed(source, ["newChat"])) return
  const newChat = stringValue(source, "newChat", CODEPUPPY_SETTINGS_DEFAULTS.models.newChat, allowMissing)
  if (newChat === INVALID || newChat.length > MAX_MODEL_REF_CHARS) return
  if (newChat && !/^[^/\s]+\/\S+$/.test(newChat)) return
  return { newChat }
}

function decodeSounds(value: unknown, allowMissing: boolean): CodePuppySettings["sounds"] | undefined {
  const source = group(value, allowMissing)
  if (
    !source ||
    !keysAllowed(source, ["agentEnabled", "agent", "permissionsEnabled", "permissions", "errorsEnabled", "errors"])
  )
    return
  const enabled = decodeBooleans(
    source,
    ["agentEnabled", "permissionsEnabled", "errorsEnabled"],
    CODEPUPPY_SETTINGS_DEFAULTS.sounds,
    allowMissing,
  )
  const agent = stringValue(source, "agent", CODEPUPPY_SETTINGS_DEFAULTS.sounds.agent, allowMissing)
  const permissions = stringValue(source, "permissions", CODEPUPPY_SETTINGS_DEFAULTS.sounds.permissions, allowMissing)
  const errors = stringValue(source, "errors", CODEPUPPY_SETTINGS_DEFAULTS.sounds.errors, allowMissing)
  if (!enabled || agent === INVALID || permissions === INVALID || errors === INVALID) return
  if ([agent, permissions, errors].some((id) => id.length > MAX_SOUND_ID_CHARS || !/^[a-z0-9-]+$/.test(id))) return
  return {
    agentEnabled: enabled.agentEnabled,
    agent,
    permissionsEnabled: enabled.permissionsEnabled,
    permissions,
    errorsEnabled: enabled.errorsEnabled,
    errors,
  }
}

function decodeBooleans<T extends Record<string, unknown>>(
  value: unknown,
  keys: string[],
  defaults: T,
  allowMissing: boolean,
): Record<string, boolean> | undefined {
  const source = group(value, allowMissing)
  if (!source) return
  const entries = keys.map((key) => [key, booleanValue(source, key, defaults[key] === true, allowMissing)] as const)
  if (entries.some(([, result]) => result === INVALID)) return
  return Object.fromEntries(entries) as Record<string, boolean>
}

function booleanValue(source: Record<string, unknown>, key: string, fallback: boolean, allowMissing: boolean) {
  if (source[key] === undefined) return allowMissing ? fallback : INVALID
  return typeof source[key] === "boolean" ? source[key] : INVALID
}

function stringValue(source: Record<string, unknown>, key: string, fallback: string, allowMissing: boolean) {
  if (source[key] === undefined) return allowMissing ? fallback : INVALID
  return typeof source[key] === "string" ? source[key] : INVALID
}

function numberValue(source: Record<string, unknown>, key: string, fallback: number, allowMissing: boolean) {
  if (source[key] === undefined) return allowMissing ? fallback : INVALID
  return typeof source[key] === "number" && Number.isSafeInteger(source[key]) ? source[key] : INVALID
}

function group(value: unknown, allowMissing: boolean) {
  if (value === undefined && allowMissing) return {}
  return object(value)
}

function object(value: unknown): Record<string, unknown> | undefined {
  if (!value || typeof value !== "object" || Array.isArray(value)) return
  return value as Record<string, unknown>
}

function keysAllowed(value: Record<string, unknown>, allowed: string[]) {
  return Object.keys(value).every((key) => allowed.includes(key) && safeKey(key))
}

function safeKey(key: string) {
  return key !== "__proto__" && key !== "prototype" && key !== "constructor"
}


function emptyStorageResult(code: ExtensionStorageResult["code"]): ExtensionStorageResult {
  return { code, blobsTotal: 0, sweepableCount: 0, sweptCount: 0, keptByGrace: 0, warningCount: 0 }
}
