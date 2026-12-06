// 审查行内评论的会话级暂存(DESIGN-v033-plugins-preview-office §4.15,`#1958`;ADR-056 决定 4:评论属会话级状态)。
//
// 与草稿暂存(session-drafts.ts)同级、同一把键(会话身份三元组 `identityKey`),但单独一份:草稿暂存有 LRU 容量,
// 评论是用户写下的内容,不设条数或容量上限。切页签、离开对话、重挂工作区都不丢;应用重启不保留(与草稿一致)。
//
// 每条评论记下它评的是哪一版(回合的用户消息 id + 该文件 patch 的 sha256),外加行文本与改动块两份快照。
// 审查面当前回合与指纹都对得上 = 常驻在行下方;任一项对不上 = 过期:不删,只在上下文条标「旧版本」,
// 发送时序列化带 `outdated`。发送按 `(id, revision)` 认领:只清发送那一刻拍下、且此后没被改过的条目。
import { sha256Hex } from "@codepuppy/kernel"
import { createSignal } from "solid-js"
import { reviewFileChangeOf } from "../codepuppy-ui/session-rail/review/review-core"

export type ReviewCommentSide = "new" | "old"

export type ReviewLineComment = {
  id: string
  /** 每次 update 加一;发送按 (id, revision) 认领。 */
  revision: number
  /** 工作区相对 POSIX 路径(审查卡的 file)。 */
  file: string
  /** add/context 行 = new,del 行 = old;拆分视图按所在列。 */
  side: ReviewCommentSide
  /** 对应侧的行号(ReviewLine.newLine / oldLine)。 */
  line: number
  kind: "add" | "del" | "context"
  /** 该行文本快照,原样。 */
  snippet: string
  /** 所在改动块的 unified diff 片段快照(从当时的 patch 中截取);截不出时缺席。 */
  hunk?: string
  source: {
    /** 当时审查面展示的那个回合:summary.diffs 所在的用户消息 id。 */
    turnMessageID: string
    /** 当时该文件 patch 文本的 sha256。 */
    diffFingerprint: string
  }
  /** 用户写的评论,非空。 */
  note: string
  createdAt: number
}

/** 评论锚在哪一版的哪一行:编辑器打开那一刻拍下,确认时原样存(期间改动刷新了也不混入新版本)。 */
export type ReviewCommentAnchor = Omit<ReviewLineComment, "id" | "revision" | "createdAt" | "note">

export type CommentClaim = ReadonlyArray<{ id: string; revision: number }>

export interface SessionReviewComments {
  list(sessionKey: string): readonly ReviewLineComment[]
  add(sessionKey: string, comment: Omit<ReviewLineComment, "id" | "revision" | "createdAt">): ReviewLineComment
  update(sessionKey: string, id: string, note: string): void
  remove(sessionKey: string, id: string): void
  /** 发送时拍下的认领快照。 */
  claim(sessionKey: string): CommentClaim
  /** 发送成功后只清掉快照里 (id, revision) 都还对得上的;发送期间被改过或新加的保留。发送失败不调用。 */
  consume(sessionKey: string, claim: CommentClaim): void
}

const EMPTY: readonly ReviewLineComment[] = []

export function createSessionReviewComments(): SessionReviewComments {
  const [byKey, setByKey] = createSignal<ReadonlyMap<string, readonly ReviewLineComment[]>>(new Map())
  const write = (sessionKey: string, next: (current: readonly ReviewLineComment[]) => readonly ReviewLineComment[]) =>
    setByKey((current) => {
      const before = current.get(sessionKey) ?? EMPTY
      const after = next(before)
      if (after === before) return current
      const map = new Map(current)
      if (after.length === 0) map.delete(sessionKey)
      else map.set(sessionKey, after)
      return map
    })
  return {
    list: (sessionKey) => byKey().get(sessionKey) ?? EMPTY,
    add(sessionKey, input) {
      const comment: ReviewLineComment = { ...input, id: crypto.randomUUID(), revision: 1, createdAt: Date.now() }
      write(sessionKey, (current) => [...current, comment])
      return comment
    },
    update(sessionKey, id, note) {
      write(sessionKey, (current) => {
        const index = current.findIndex((comment) => comment.id === id)
        const target = current[index]
        if (!target || target.note === note) return current
        const next = [...current]
        next[index] = { ...target, note, revision: target.revision + 1 }
        return next
      })
    },
    remove(sessionKey, id) {
      write(sessionKey, (current) => (current.some((comment) => comment.id === id) ? current.filter((comment) => comment.id !== id) : current))
    },
    claim: (sessionKey) => (byKey().get(sessionKey) ?? EMPTY).map(({ id, revision }) => ({ id, revision })),
    consume(sessionKey, claim) {
      if (claim.length === 0) return
      const claimed = new Map(claim.map(({ id, revision }) => [id, revision]))
      write(sessionKey, (current) => {
        const kept = current.filter((comment) => claimed.get(comment.id) !== comment.revision)
        return kept.length === current.length ? current : kept
      })
    },
  }
}

/** 窗口唯一一份(与 sessionDraftStash 同级):审查面写、输入框读与清。 */
export const sessionReviewComments = createSessionReviewComments()

// 指纹缓存:同一份 patch 文本在审查面与输入框反复判过期,不必每次重算 sha256。条数有界,只是缓存。
const FINGERPRINT_CACHE_LIMIT = 64
const fingerprints = new Map<string, string>()

/** 该文件 patch 文本的 sha256(十六进制)。 */
export function reviewDiffFingerprint(patch: string): string {
  const cached = fingerprints.get(patch)
  if (cached !== undefined) return cached
  const digest = sha256Hex(new TextEncoder().encode(patch))
  if (fingerprints.size >= FINGERPRINT_CACHE_LIMIT) fingerprints.delete(fingerprints.keys().next().value!)
  fingerprints.set(patch, digest)
  return digest
}

/** 审查面当前展示的回合(`latestReviewTurnOf` 的结果)。 */
export type ReviewTurn = { messageID: string; diffs: readonly unknown[] }

/** 当前回合里该文件的 patch;文件不在本回合或没有文本 patch = undefined。 */
export function reviewPatchOf(turn: ReviewTurn | undefined, file: string): string | undefined {
  if (!turn) return undefined
  for (const diff of turn.diffs) {
    const change = reviewFileChangeOf(diff)
    if (change?.file === file) return change.patch
  }
  return undefined
}

/** 过期 = 当前回合不是它评的那个回合,或该文件的改动已经变了(含文件不再在本回合里)。 */
export function reviewCommentOutdated(comment: ReviewLineComment, turn: ReviewTurn | undefined): boolean {
  if (!turn || turn.messageID !== comment.source.turnMessageID) return true
  const patch = reviewPatchOf(turn, comment.file)
  return patch === undefined || reviewDiffFingerprint(patch) !== comment.source.diffFingerprint
}

const CHIP_NOTE_CHARS = 24

/** 上下文条标签文字:`file.ts:42 · "<note 前 24 个字>"`。 */
export function reviewCommentChipLabel(comment: Pick<ReviewLineComment, "file" | "line" | "note">): string {
  const name = comment.file.slice(comment.file.lastIndexOf("/") + 1)
  const chars = [...comment.note.trim().replace(/\s+/g, " ")]
  const note = chars.length > CHIP_NOTE_CHARS ? `${chars.slice(0, CHIP_NOTE_CHARS).join("").trimEnd()}…` : chars.join("")
  return `${name}:${comment.line} · "${note}"`
}

/** 包住 hunk 的围栏:比片段里最长的连续反引号长一位(至少三位),内容原样不转义。 */
function fenceFor(text: string): string {
  let longest = 0
  for (const run of text.match(/`+/g) ?? []) longest = Math.max(longest, run.length)
  return "`".repeat(Math.max(3, longest + 1))
}

const indent = (text: string, prefix: string) => text.split("\n").map((line) => `${prefix}${line}`).join("\n")

/**
 * 随消息发出的评论块,格式固定(`outdated` 只在过期时出现;hunk 缺失时省略整个 `hunk:` 段):
 *
 * ```text
 * <review-comments>
 * - path/to/file.ts:42 (new, add, outdated)
 *   > the line text
 *   hunk:
 *   ```diff
 *   @@ -40,3 +40,4 @@
 *   …
 *   ```
 *   note: 用户写的评论
 * </review-comments>
 * ```
 *
 * 多行评论的续行与 `note:` 下的内容同缩进(四个空格)。没有评论 = undefined(不追加任何 part)。
 */
export function serializeReviewComments(entries: ReadonlyArray<{ comment: ReviewLineComment; outdated: boolean }>): string | undefined {
  if (entries.length === 0) return undefined
  const items = entries.map(({ comment, outdated }) => {
    const tags = [comment.side, comment.kind, ...(outdated ? ["outdated"] : [])].join(", ")
    const lines = [`- ${comment.file}:${comment.line} (${tags})`, `  > ${comment.snippet}`]
    if (comment.hunk !== undefined) {
      const fence = fenceFor(comment.hunk)
      lines.push("  hunk:", `  ${fence}diff`, indent(comment.hunk, "  "), `  ${fence}`)
    }
    const [first = "", ...rest] = comment.note.split("\n")
    lines.push(`  note: ${first}`, ...rest.map((line) => `    ${line}`))
    return lines.join("\n")
  })
  return ["<review-comments>", ...items, "</review-comments>"].join("\n")
}
