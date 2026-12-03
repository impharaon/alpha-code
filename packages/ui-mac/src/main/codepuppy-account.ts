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
      // wallet amounts are fen and allowance amounts are credits.
      transactions: decodeJsonContract("LedgerPageV1", text, "account").transactions.map((entry) => ({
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
      })),
    }),
  )
