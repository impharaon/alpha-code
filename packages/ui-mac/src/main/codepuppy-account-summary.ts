// Account summary read (`GET {ACCOUNT_BASE}/v1/account/summary`): decoder and display projection.
import { ContractIncompatibleError, decodeJsonContract, type AccountSummaryV1 } from "@codepuppy/contracts-consumer"
import type { AccountPlan, AccountSummary, AccountWindow } from "../preload/types"

// #631 / #1895: decoded, not cast (until #631 this surface was a bare `JSON.parse(...) as AccountSummary`). The
// account summary is a POSTEL_READ display read of the web producer's published `codepuppy.web-account.summary.v1`: a field or nested field the producer adds decodes (and is dropped by the
// projection below) instead of blanking the account surface; a wrong `schema_version` / `schema`, a missing
// required field or a value outside the schema still becomes `contract-incompatible`.
//
// The projection keeps the one deliberate narrowing: an ACTIVE plan cannot be represented without `name`,
// `window7d`, `renewsAt` and `daysLeft` (the schema leaves them optional for both statuses). An inactive plan
// keeps only what its variant carries — every optional property was already value-checked by the schema.
const reject = (summary: AccountSummaryV1): never => {
  throw new ContractIncompatibleError({
    surface: "account",
    received_version: summary.schema_version ?? "missing",
    reason: "schema-validation",
  })
}
const windowOf = (value: NonNullable<AccountSummaryV1["plan"]["window7d"]>): AccountWindow => ({
  usedCredits: value.usedCredits,
  limitCredits: value.limitCredits,
  resetsInMin: value.resetsInMin,
})

/** Throws `ContractIncompatibleError` on anything the contract does not describe, so the authed read surfaces
 *  `contract-incompatible` and reports it instead of handing the renderer a malformed summary. Kept free of
 *  Electron imports so its tests load it directly. */
export function decodeAccountSummary(text: string): AccountSummary {
  const summary = decodeJsonContract("AccountSummaryV1", text, "account")
  // `balanceFen` is the one signed amount (#1853): a negative balance is debt, carried as the ledger holds it. An
  // integer the JSON number cannot represent exactly is not a balance.
  if (!Number.isSafeInteger(summary.balanceFen)) return reject(summary)
  const { plan } = summary
  let projected: AccountPlan
  if (plan.status === "none") {
    projected = { id: plan.id, ...(plan.name !== undefined ? { name: plan.name } : {}), status: "none" }
  } else {
    if (plan.name === undefined || plan.window7d === undefined || plan.renewsAt === undefined || plan.daysLeft === undefined)
      return reject(summary)
    projected = {
      id: plan.id,
      name: plan.name,
      status: "active",
      ...(plan.window5h !== undefined ? { window5h: windowOf(plan.window5h) } : {}),
      window7d: windowOf(plan.window7d),
      renewsAt: plan.renewsAt,
      daysLeft: plan.daysLeft,
    }
  }
  return {
    balanceFen: summary.balanceFen,
    walletUsedFen: summary.walletUsedFen,
    plan: projected,
    usage: {
      todayTokens: summary.usage.todayTokens,
      weekTokens: summary.usage.weekTokens,
      tasksThisMonth: summary.usage.tasksThisMonth,
    },
    usageSeries: summary.usageSeries.map((point) => ({ date: point.date, tokens: point.tokens })),
  }
}
