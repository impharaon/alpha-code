// 窗口级待答请求投影(DESIGN-v033-plugins-preview-office §4.1,#1954;ADR-056 决定 4)。
//
// 不持有请求:审批、提问、连接器提问与通用表单仍由各目录 store 持有(engine-sync.tsx);这里只把它们按会话树汇总 ——
// 父会话的停靠区据此看见子助手在等的回答。后代关系的唯一来源是会话记录上的 parentID(子树已并进目录的引导)。
import type { PermissionRequest } from "../../shared/engine-types"
import { resolveApprovalAgent } from "../services/engine-approvals"
import type { DirectoryState, EngineSync } from "./engine-sync"
import { SCOPE_ANCESTRY_MAX_DEPTH } from "./session-tree"

export type PendingRequestKind = "permission" | "question" | "elicitation" | "form"
export type PendingRequestRef = {
  kind: PendingRequestKind
  requestID: string
  /** 发起请求的会话,可能是子会话;连接器提问与通用表单可为 "global"。 */
  sessionID: string
  /** 请求所在目录 store。 */
  directory: string
  /** 本投影第一次见到这条请求的先后(单调递增;请求本身不带时间)。 */
  createdAt: number
}
export interface PendingRequests {
  /** 本会话及全部后代上的待答请求,加上本目录 "global" 桶里的连接器提问与通用表单;按 createdAt 升序。 */
  forTree(rootSessionID: string): readonly PendingRequestRef[]
  /** 会话的后代 id(深度优先,自身除外)。 */
  descendants(sessionID: string): readonly string[]
  /** 本会话是否为 ancestor 的后代或本身(提交前校验用)。 */
  within(ancestorID: string, sessionID: string): boolean
}

const BUCKETS: ReadonlyArray<readonly [PendingRequestKind, "permission" | "question" | "elicitation" | "form", boolean]> = [
  ["permission", "permission", false],
  ["question", "question", false],
  ["elicitation", "elicitation", true],
  ["form", "form", true],
]

export function createPendingRequests(sync: EngineSync): PendingRequests {
  const order = new Map<string, number>()
  let serial = 0
  const seenAt = (key: string) => {
    const known = order.get(key)
    if (known !== undefined) return known
    order.set(key, ++serial)
    return serial
  }

  const placed = (sessionID: string): { directory: string; state: DirectoryState } | undefined => {
    const directory = sync.session.directoryOf(sessionID)
    return directory ? { directory, state: sync.directory(directory).state } : undefined
  }

  function childrenOf(state: DirectoryState) {
    const index = new Map<string, string[]>()
    for (const session of state.session) if (session.parentID) (index.get(session.parentID) ?? index.set(session.parentID, []).get(session.parentID)!).push(session.id)
    return index
  }

  function descendants(sessionID: string): string[] {
    const where = placed(sessionID)
    if (!where) return []
    const index = childrenOf(where.state)
    const out: string[] = []
    const visited = new Set([sessionID])
    const walk = (id: string, depth: number) => {
      if (depth >= SCOPE_ANCESTRY_MAX_DEPTH) return
      for (const childID of index.get(id) ?? []) {
        if (visited.has(childID)) continue
        visited.add(childID)
        out.push(childID)
        walk(childID, depth + 1)
      }
    }
    walk(sessionID, 0)
    return out
  }

  function within(ancestorID: string, sessionID: string): boolean {
    if (ancestorID === sessionID) return true
    const where = placed(ancestorID)
    if (!where) return false
    const parentOf = new Map(where.state.session.map((session) => [session.id, session.parentID]))
    let current: string | undefined = sessionID
    for (let depth = 0; current && depth < SCOPE_ANCESTRY_MAX_DEPTH; depth += 1) {
      current = parentOf.get(current)
      if (current === ancestorID) return true
    }
    return false
  }

  function forTree(rootSessionID: string): PendingRequestRef[] {
    const where = placed(rootSessionID)
    if (!where) return []
    const tree = [rootSessionID, ...descendants(rootSessionID)]
    const refs: PendingRequestRef[] = []
    for (const [kind, bucket, global] of BUCKETS) {
      const owners = global ? [...tree, "global"] : tree
      for (const sessionID of owners)
        for (const request of where.state[bucket][sessionID] ?? [])
          refs.push({ kind, requestID: request.id, sessionID, directory: where.directory, createdAt: seenAt(`${kind}:${request.id}`) })
    }
    return refs.sort((a, b) => a.createdAt - b.createdAt)
  }

  return { forTree, descendants, within }
}

/**
 * 审批卡的「谁在请求」(§4.1):已载入消息 → 同一目录 store 里该会话记录的 agent → 调一次 session.get,取到即止。
 * 三步都取不到交回 undefined,审批面照现状按未核实处理(核实规则不放宽)。
 */
export async function resolveRequestAgent(sync: EngineSync, directory: string, request: Pick<PermissionRequest, "sessionID" | "tool">): Promise<string | undefined> {
  const state = sync.directory(directory).state
  const fromMessages = resolveApprovalAgent(state.message[request.sessionID], request.tool?.messageID)
  if (fromMessages) return fromMessages
  const recorded = state.session.find((session) => session.id === request.sessionID)?.agent
  if (recorded?.trim()) return recorded
  const fetched = await sync.client.session.get(request.sessionID).catch(() => undefined)
  return fetched?.agent?.trim() ? fetched.agent : undefined
}
