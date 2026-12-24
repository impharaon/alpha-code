// 首页 / 新对话首发由草稿所有者(draftId)持有的一份记录 —— DESIGN-desktop-execution-feedback §4.3。
// 发送在途时输入框会重挂(切页再回来、整叶换代),新实例从这里接手:同一次提交(预铸会话 id + messageID)、
// 按下那一刻的完整内容、离开时输入框里的那份草稿,以及这次提交眼下的状态。引擎确认受理(含只读核实确认)后即清。
import { createSignal, untrack } from "solid-js"
import type { ComposerAttachment } from "./composer-attachments-core"
import type { MentionPart } from "./composer-autocomplete-core"
import type { PendingSendPreview } from "./pending-sends"
import type { PromptSubmission } from "../services/engine-client"
import type { PermMode } from "../../../../ext/host/shared/permission-tier"
import type { ModelSelection } from "../../shared/engine-types"

/** 首发的会话落点:建好之前就铸好 id(`created` = 引擎已确认建成)。 */
export type LaunchSession = { serverKey: string | undefined; directory: string; sessionID: string; created: boolean }
export type LaunchContent = { text: string; mentions: readonly MentionPart[]; attachments: readonly ComposerAttachment[] }
/** 交接进会话时登记给新会话的开局选择(提交那一刻定格)。 */
export type LaunchSeed = { serverKey: string | undefined; directory: string; agent: string | null; perm: PermMode; explicitModel?: ModelSelection }
/** sending = 首发在路上;verifying = 回执没拿到,正按原 id 只读核实;unconfirmed = 核实也没读到(不等于没受理)。 */
export type LaunchPhase = "sending" | "verifying" | "unconfirmed"

export type LaunchRecord = {
  session?: LaunchSession
  submission?: PromptSubmission
  /** 按下发送那一刻的内容:受理后输入框里若仍是它就清掉,改过了就是新草稿、不拿走。 */
  submitted?: LaunchContent
  /** 没有输入框挂着时由所有者代管的那份草稿;下一个挂上的输入框取回(取后即删)。 */
  draft?: LaunchContent
  seed?: LaunchSeed
  /** 首发在路上时刚发出的那条(重挂的首页 / 新对话页照样显示它)。 */
  preview?: PendingSendPreview
  phase?: LaunchPhase
  /** 受理那一刻:按它清掉或移交还挂着的输入框里的内容(`carryKey` = 新会话的草稿暂存键)。 */
  admitted?: { token: object; carryKey: string | undefined }
}

const [records, setRecords] = createSignal<ReadonlyMap<string, LaunchRecord>>(new Map())

/** 这份草稿的首发记录(响应式)。 */
export const launchRecord = (key: string | undefined): LaunchRecord | undefined => (key ? records().get(key) : undefined)

/** 并入一段改动;各字段全空 = 删掉这条记录。传 `undefined` = 直接删掉。 */
export function updateLaunch(key: string | undefined, patch: Partial<LaunchRecord> | undefined) {
  if (!key) return
  const current = untrack(() => records().get(key))
  const next: LaunchRecord | undefined = patch ? { ...current, ...patch } : undefined
  const keep = next && Object.values(next).some((value) => value !== undefined)
  if (!keep && !current) return
  const all = new Map(untrack(records))
  if (keep) all.set(key, next)
  else all.delete(key)
  setRecords(all)
}

const sameMention = (a: MentionPart, b: MentionPart) =>
  a.type === b.type && a.content === b.content && (a.type === "agent" ? a.name === (b as typeof a).name : a.path === (b as typeof a).path)

/** 两份内容是不是同一份草稿(文字逐字、提及逐个、附件按 id)。 */
export function sameLaunchContent(a: LaunchContent, b: LaunchContent): boolean {
  return (
    a.text === b.text &&
    a.mentions.length === b.mentions.length &&
    a.mentions.every((mention, i) => sameMention(mention, b.mentions[i]!)) &&
    a.attachments.length === b.attachments.length &&
    a.attachments.every((attachment, i) => attachment.id === b.attachments[i]!.id)
  )
}

export const emptyLaunchContent = (content: LaunchContent) => !content.text && content.mentions.length === 0 && content.attachments.length === 0

export function resetLaunchesForTests() {
  setRecords(new Map())
}
