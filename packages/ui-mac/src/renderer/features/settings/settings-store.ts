// 设置页的自动保存 store(#1911 3A,AC-04,design §4.5)。
//
// 写入只走 window 级串行协调器(`settingsAuthorityCoordinator.update`;本地设置损坏时 `repair` 以默认值重基),
// 不另起写队列或第二份权威。每一行的改动是一个纯函数 change:提交前先叠到界面看到的值上(选了什么立刻看到什么),
// 成功后由协调器发布的新权威取代;失败时这一行标错并保留刚才的选择,「重试」重放同一个 change。
// store 是窗口级单例,切页、关开设置都不丢在途的提交与行状态。
import { createRoot, createSignal } from "solid-js"
import { createStore } from "solid-js/store"
import {
  CODEPUPPY_SETTINGS_DEFAULTS,
  type CodePuppySettings,
  type SettingsAuthority,
  type SettingsReadResult,
} from "../../../shared/settings-adapters"
import { settingsAuthorityClient, settingsAuthorityCoordinator } from "../../codepuppy-ui/settings-authority-client"

export type SettingsChange = (current: CodePuppySettings) => CodePuppySettings
export type SettingsPhase = "loading" | "ready" | "repair" | "failed"
export type RowStatus = "idle" | "saving" | "saved" | "error"
export type RowState = { status: RowStatus; error?: string }

export type SettingsStoreApi = {
  read(): Promise<SettingsReadResult>
  update(change: SettingsChange): Promise<SettingsAuthority>
  repair(change?: SettingsChange): Promise<SettingsAuthority>
  subscribe(listener: (snapshot: SettingsAuthority) => void): () => void
}

/** 「已保存」停留多久后回到空闲(只影响行尾提示,不影响数据)。 */
export const SAVED_HINT_MS = 1600

const FAILURE_TEXT: Record<string, string> = {
  "invalid-input": "这个值无法保存",
  "revision-conflict": "设置刚被别处改过,请重试",
  "read-failed": "读不到当前设置",
  "write-failed": "写入失败",
  "authority-invalid": "本地设置已损坏",
}

/** 协调器抛出的错误 → 一句可读原因(错误信息以既有结果码结尾)。 */
export function failureText(error: unknown): string {
  const message = error instanceof Error ? error.message : String(error)
  const code = message.match(/([a-z]+(?:-[a-z]+)+)\s*$/)?.[1]
  return (code && FAILURE_TEXT[code]) || "保存失败"
}

type Pending = { key: string; change: SettingsChange }

export type SettingsStore = ReturnType<typeof createSettingsStore>

export function createSettingsStore(api: SettingsStoreApi, options: { savedHintMs?: number } = {}) {
  const [phase, setPhase] = createSignal<SettingsPhase>("loading")
  const [authority, setAuthority] = createSignal<CodePuppySettings | undefined>()
  const [pending, setPending] = createSignal<readonly Pending[]>([])
  const [rows, setRows] = createStore<Record<string, RowState>>({})
  const hintMs = options.savedHintMs ?? SAVED_HINT_MS
  let loadRun = 0

  api.subscribe((snapshot) => {
    setAuthority(snapshot.value)
    if (phase() !== "ready") setPhase("ready")
  })

  /** 界面看到的值:权威(修复中用默认值)之上叠在途与失败的改动,按提交顺序。 */
  const value = (): CodePuppySettings | undefined => {
    const base = authority() ?? (phase() === "repair" ? CODEPUPPY_SETTINGS_DEFAULTS : undefined)
    if (!base) return undefined
    return pending().reduce((current, entry) => entry.change(current), base)
  }

  async function load() {
    const run = ++loadRun
    setPhase("loading")
    try {
      const result = await api.read()
      if (run !== loadRun) return
      if (result.ok) {
        setAuthority(result.value)
        setPhase("ready")
      } else setPhase(result.code === "authority-invalid" ? "repair" : "failed")
    } catch {
      if (run === loadRun) setPhase("failed")
    }
  }

  function commit(key: string, change: SettingsChange): Promise<void> {
    const entry: Pending = { key, change }
    // 同一行只保留最后一次选择:界面值与重试都以它为准。
    setPending((list) => [...list.filter((item) => item.key !== key), entry])
    setRows(key, { status: "saving" })
    const operation = phase() === "repair" ? api.repair(change) : api.update(change)
    return operation.then(
      (next) => {
        setAuthority(next.value)
        setPhase("ready")
        setPending((list) => list.filter((item) => item !== entry))
        if (pending().some((item) => item.key === key)) return
        setRows(key, { status: "saved" })
        setTimeout(() => {
          if (rows[key]?.status === "saved") setRows(key, { status: "idle" })
        }, hintMs)
      },
      (error: unknown) => {
        if (!pending().includes(entry)) return
        setRows(key, { status: "error", error: failureText(error) })
      },
    )
  }

  return {
    phase,
    value,
    load,
    commit,
    row: (key: string): RowState => rows[key] ?? { status: "idle" },
    /** 失败行重放同一个改动(保留的就是用户刚才的选择)。 */
    retry(key: string) {
      const entry = pending().find((item) => item.key === key)
      if (entry) void commit(key, entry.change)
    },
    /** 损坏的本地设置以默认值覆写恢复(显式动作)。 */
    async repair() {
      setRows("repair", { status: "saving" })
      try {
        const next = await api.repair()
        setAuthority(next.value)
        setPhase("ready")
        setRows("repair", { status: "idle" })
      } catch (error) {
        setRows("repair", { status: "error", error: failureText(error) })
      }
    },
  }
}

let shared: SettingsStore | undefined

/** 窗口级唯一实例:读走协调器所在的同一个客户端,写走协调器。 */
export function settingsStore(): SettingsStore {
  shared ??= createRoot(() =>
    createSettingsStore({
      read: () => settingsAuthorityClient.read(),
      update: (change) => settingsAuthorityCoordinator.update(change),
      repair: (change) => settingsAuthorityCoordinator.repair(change),
      subscribe: (listener) => settingsAuthorityCoordinator.subscribe(listener),
    }),
  )
  return shared
}
