// alpha account reads (balance / membership / token usage) from the alpha-platform (B) in-region
// account-server, authed with the JWT alpha-web (C) issued. MAIN-ONLY: the renderer never sees the
// token, only the resolved summary over IPC (account-ipc.ts).
//
// Contract: alpha-platform docs/contracts/account-billing.md —
//   GET {ACCOUNT_BASE}/v1/account/summary   Authorization: Bearer <JWT>   → AccountSummary
//   GET {ACCOUNT_BASE}/v1/billing/transactions
//   401 = JWT 失效/缺失 → main 单飞续期并经 token-generation 换血入口旋转 sidecar;
//   续期失败或重试仍 401 才向 renderer 暴露 unauthorized。
// Account reads hit the in-region account-server (PII/金融 must stay in-region), NOT the model
// gateway. Overridable via CODEPUPPY_ACCOUNT_URL for dev/staging (consistent with CODEPUPPY_WEB_URL /
// CODEPUPPY_PLATFORM_URL; see shared/codepuppy-config.ts).

import { decodeJsonContract, type RoutePurpose } from "@codepuppy/contracts-consumer"
import { CODEPUPPY_PATHS } from "../shared/codepuppy-config"
import { resolveEndpoints } from "./codepuppy-endpoints"
import type { AccountResult, AccountSummary, AccountTransaction } from "../preload/types"
import type { DailyUsageDay, SpendSource } from "../shared/domain-services"
import { decodeAccountSummary } from "./codepuppy-account-summary"
import { mainCloudHttp } from "./main-cloud-http"

// Resolved by codepuppy-endpoints (env CODEPUPPY_ACCOUNT_URL > userData pin > login discovery > default).
const accountBase = () => resolveEndpoints().account

// #1895:账户读经 MainCloudHttpClient(main-cloud-http-client.ts)发出 —— 401 单飞续期一次再重试、续期后仍 401
// 在本身份代内锁住(#601)、拒绝经唯一错误码咽喉、契约失败上报健康面,全部在那一处。
const authedGet = <T>(path: string, purpose: RoutePurpose, decode: (text: string) => T): Promise<AccountResult<T>> =>
  mainCloudHttp().request(
    { tokenDomain: "platform_access", purpose },
    `${accountBase()}${path}`,
    { method: "GET", timeoutMs: 8000, label: "codepuppy-account" },
    decode,
  )

// #631 / #1895: decoded, not cast — see codepuppy-account-summary.ts (Postel AccountSummaryV1 + projection).
export const fetchAccountSummary = (): Promise<AccountResult<AccountSummary>> =>
  authedGet(CODEPUPPY_PATHS.accountSummary, "account.read", decodeAccountSummary)

export const fetchTransactions = (limit?: number): Promise<AccountResult<{ transactions: AccountTransaction[] }>> =>
  authedGet(
    limit ? `${CODEPUPPY_PATHS.transactions}?limit=${limit}` : CODEPUPPY_PATHS.transactions,
    "account.read",
    (text) => ({
      // #640: the page is append-only ledger facts (platform#101 hard cut). Carried through
      // verbatim — no display copy is synthesised here and no domain arithmetic is done, because
      // wallet amounts are fen and allowance amounts are credits. #2000 only adds `source`, a
      // classification of the fact's billing action (see withSpendSources).
      transactions: withSpendSources(decodeJsonContract("LedgerPageV1", text, "account").transactions.map((entry) => ({
        seq: entry.seq,
        opId: entry.op_id,
        kind: entry.kind,
        domain: entry.domain,
        amount: entry.amount,
        actionId: entry.action_id,
        reservationId: entry.reservation_id,
        windowId: entry.window_id,
        externalRef: entry.external_ref,
        createdAt: entry.created_at,
      }))),
    }),
  )

// #2000:花费来源。平台账本的计费动作(alpha-platform contracts/v1/billing-actions.ts)归成用户认得的几类;
// 新动作没归类前记「其它」,不丢钱。
const SOURCE_OF_ACTION: Readonly<Record<string, SpendSource>> = {
  "model.invoke.chat": "chat",
  "model.invoke.messages": "chat",
  "tool.web_search": "web",
  "tool.web_fetch": "web",
  "tool.vision": "vision",
  "tool.video_understand": "vision",
  "tool.image_generate": "generate",
  "tool.document_generate": "generate",
  "tool.decide": "decide",
}

/** 只有预扣(reservation_created)带 action_id;同一笔预扣的结算 / 扣费 / 额度使用经 reservation_id 认回它。 */
export function withSpendSources(transactions: AccountTransaction[]): AccountTransaction[] {
  const byReservation = new Map<string, string>()
  for (const entry of transactions) if (entry.actionId && entry.reservationId) byReservation.set(entry.reservationId, entry.actionId)
  return transactions.map((entry) => {
    const action = entry.actionId ?? (entry.reservationId ? byReservation.get(entry.reservationId) : undefined)
    return action ? { ...entry, source: SOURCE_OF_ACTION[action] ?? "other" } : entry
  })
}

// DESIGN-desktop-ux-standardization §4.6:近 7 日用量。Token 取 summary.usageSeries(平台按日给的),花费取钱包域账本里
// 已结算的扣费事实(usage_settled / reservation_settled / debt_incurred 的负额,单位分)按 UTC 日聚合。
// 账本只取最近一页(LEDGER_PAGE 条):更早的扣费不在页内时当日花费偏低,不伪造补齐。#2000:同时按来源拆开
// (`spendBySource`,来源见 withSpendSources;认不回预扣的扣费记「其它」)。
const SPEND_KINDS: ReadonlySet<AccountTransaction["kind"]> = new Set(["usage_settled", "reservation_settled", "debt_incurred"])
const LEDGER_PAGE = 200
const DAY_MS = 86_400_000

export function aggregateDailyUsage(
  series: AccountSummary["usageSeries"],
  transactions: AccountTransaction[],
  days: number,
  now: number,
): DailyUsageDay[] {
  const today = Math.floor(now / DAY_MS) * DAY_MS
  const out: DailyUsageDay[] = Array.from({ length: days }, (_, index) => ({
    date: new Date(today - (days - 1 - index) * DAY_MS).toISOString().slice(0, 10),
    tokens: 0,
    spendFen: 0,
    spendBySource: {},
  }))
  const byDate = new Map(out.map((day) => [day.date, day]))
  for (const point of series) {
    const day = byDate.get(point.date.slice(0, 10))
    if (day) day.tokens += point.tokens
  }
  for (const entry of transactions) {
    if (entry.domain !== "wallet" || !SPEND_KINDS.has(entry.kind) || entry.amount >= 0) continue
    const day = byDate.get(new Date(entry.createdAt).toISOString().slice(0, 10))
    if (!day) continue
    const source = entry.source ?? "other"
    day.spendFen += -entry.amount
    day.spendBySource[source] = (day.spendBySource[source] ?? 0) - entry.amount
  }
  return out
}

export async function fetchDailyUsage(days: 7, now: () => number = Date.now): Promise<AccountResult<{ days: DailyUsageDay[] }>> {
  const [summary, ledger] = await Promise.all([fetchAccountSummary(), fetchTransactions(LEDGER_PAGE)])
  if ("error" in summary) return summary
  if ("error" in ledger) return ledger
  return { days: aggregateDailyUsage(summary.usageSeries, ledger.transactions, days, now()) }
}
