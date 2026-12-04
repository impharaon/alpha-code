// 设置 · 账户与用量(spec BR-07 / AC-11,样张 #settings-account-usage)。余额与充值在一张卡里;5 小时 / 7 天额度条直接给百分比与
// 重置时间;近 7 日 token 与花费按天看;账单是可排序的表格。没有自动充值。数据都经 services/account(令牌只在 main)。
import "./account.css"
import { Show, createResource, createSignal, onCleanup } from "solid-js"
import {
  AsyncBoundary,
  Button,
  Chart,
  DataTable,
  EntityDetailHeader,
  InlineNotice,
  PageScaffold,
  QuotaMeter,
  SettingGroup,
  settle,
  type AsyncState,
  type DataColumn,
} from "../../design-system"
import { accountIdentity, accountService, type AccountResult, type AccountSummary, type AccountTransaction, type AuthState } from "../../services/account"
import { LEDGER_KIND, compactTokens, ledgerAmount, ledgerTime, resetText, yuan } from "./account-format"

type LedgerRow = { seq: number; time: string; createdAt: number; kind: string; domain: string; amount: string; raw: number }

const ERROR_TEXT: Record<string, string> = {
  "not-authenticated": "登录后可以查看账户与用量",
  unauthorized: "登录已失效,请重新登录",
  network: "暂时连不上账户服务",
}

function asState<T>(result: AccountResult<T> | undefined, loading: boolean, retry: () => void, isEmpty?: (value: T) => boolean): AsyncState<T> {
  if (loading || result === undefined) return { phase: "loading" }
  if (typeof result === "object" && result && "error" in result) return { phase: "error", message: ERROR_TEXT[result.error] ?? `账户服务返回了错误(${result.error})`, retry }
  return settle(result as T, isEmpty)
}

export function AccountUsagePage(props: { now?: () => number }) {
  const now = () => (props.now ?? Date.now)()
  const [auth, setAuth] = createSignal<AuthState | undefined>()
  void accountIdentity.state().then(setAuth)
  onCleanup(accountIdentity.subscribe(setAuth))
  const [summary, { refetch: refetchSummary }] = createResource(() => accountService.summary())
  const [daily, { refetch: refetchDaily }] = createResource(() => accountService.dailyUsage(7))
  const [ledger, { refetch: refetchLedger }] = createResource(() => accountService.transactions(50))

  const columns: DataColumn<LedgerRow>[] = [
    { key: "time", label: "时间", sortable: true, dim: true },
    { key: "kind", label: "类型", sortable: true },
    { key: "domain", label: "账户", dim: true },
    { key: "amount", label: "金额", align: "right", sortable: true, render: (row) => <span class="cp-num">{row.amount}</span> },
  ]
  const rows = (transactions: AccountTransaction[]): LedgerRow[] =>
    transactions.map((entry) => ({
      seq: entry.seq,
      createdAt: entry.createdAt,
      time: ledgerTime(entry.createdAt),
      kind: LEDGER_KIND[entry.kind] ?? entry.kind,
      domain: entry.domain === "wallet" ? "余额" : "会员额度",
      amount: ledgerAmount(entry),
      raw: entry.amount,
    }))

  return (
    <PageScaffold title="账户与用量" variant="centered">
      <AsyncBoundary state={asState(summary(), summary.loading, refetchSummary)}>
        {(value: AccountSummary) => (
          <>
            <EntityDetailHeader
              title={auth()?.account?.email ?? "已登录"}
              badge={<span class="cp-account__plan">{value.plan.status === "active" ? value.plan.name : "未开通会员"}</span>}
              meta={<span class="cp-num">余额 {yuan(value.balanceFen)}</span>}
              actions={<Button variant="primary" icon="wallet" onClick={() => void accountIdentity.openRecharge()}>充值</Button>}
            />
            <Show when={value.plan.status === "active" ? value.plan : undefined}>
              {(plan) => (
                <SettingGroup title="会员额度">
                  <div class="cp-account__meters">
                    <Show when={plan().window5h}>
                      {(window) => (
                        <QuotaMeter label="5 小时额度" used={window().usedCredits} total={window().limitCredits} footStart="5 小时额度" footEnd={resetText(window().resetsInMin, now())} />
                      )}
                    </Show>
                    <QuotaMeter label="7 天额度" used={plan().window7d.usedCredits} total={plan().window7d.limitCredits} footStart="7 天额度" footEnd={resetText(plan().window7d.resetsInMin, now())} />
                  </div>
                </SettingGroup>
              )}
            </Show>
          </>
        )}
      </AsyncBoundary>
      <SettingGroup title="最近 7 日用量与花费">
        <AsyncBoundary state={asState(daily(), daily.loading, refetchDaily)}>
          {(value: { days: Array<{ date: string; tokens: number; spendFen: number }> }) => (
            <div class="cp-account__trend">
              <Chart
                type="bar"
                title="Token 用量"
                unit="token"
                labels={value.days.map((day) => day.date.slice(5))}
                series={[{ name: "Token", values: value.days.map((day) => day.tokens) }]}
                height={160}
              />
              <div class="cp-account__totals cp-num">
                <span>合计 {compactTokens(value.days.reduce((sum, day) => sum + day.tokens, 0))} token</span>
                <span>花费 {yuan(value.days.reduce((sum, day) => sum + day.spendFen, 0))}</span>
              </div>
            </div>
          )}
        </AsyncBoundary>
      </SettingGroup>
      <AsyncBoundary state={asState(ledger(), ledger.loading, refetchLedger, (value) => value.transactions.length === 0)} empty={<InlineNotice tone="neutral">还没有账单记录</InlineNotice>}>
        {(value: { transactions: AccountTransaction[] }) => (
          <DataTable label="账单" title="账单" columns={columns} rows={rows(value.transactions)} rowKey={(row) => String(row.seq)} exportName="账单" onExportCsv={(content, name) => downloadCsv(content, name)} />
        )}
      </AsyncBoundary>
    </PageScaffold>
  )
}

function downloadCsv(content: string, fileName: string) {
  const url = URL.createObjectURL(new Blob([content], { type: "text/csv;charset=utf-8" }))
  const anchor = document.createElement("a")
  anchor.href = url
  anchor.download = fileName
  anchor.click()
  URL.revokeObjectURL(url)
}
