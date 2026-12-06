// 设置 · 账户与用量(spec BR-07 / AC-11,样张 #settings-account-usage)。余额与充值在一张卡里;5 小时 / 7 天额度条直接给百分比与
// 重置时间;近 7 日 token 与花费按天看;账单是可排序的表格。没有自动充值。数据都经 services/account(令牌只在 main)。
//
// #1934:摘要读共享现值(与头像菜单、模型选择器同一份,取值只经 `readAccountSummary`);账本与七日用量按账号身份
// (`accountIdentityKey`)取 —— 未登录不取,登出 / 换号先清再取,旧账号迟到的回复丢掉。未登录整页只有一张登录引导卡。
import "./account.css"
import { createEffect, createMemo, createResource, createSignal, on, onCleanup, Show } from "solid-js"
import {
  AsyncBoundary,
  Button,
  Chart,
  DataTable,
  downloadCsvFile,
  EmptyState,
  EntityDetailHeader,
  InlineNotice,
  QuotaMeter,
  SettingGroup,
  settle,
  type AsyncState,
  type DataColumn,
} from "../../design-system"
import { subscribeAuthState } from "../../auth-recovery"
import { accountIdentityKey, accountSummary, markAccountSummaryStale, readAccountSummary } from "../../account-summary"
import { accountIdentity, accountService, type AccountResult, type AccountSummary, type AccountTransaction, type AuthState } from "../../services/account"
import { LEDGER_KIND, compactTokens, ledgerAmount, ledgerTime, remainingCredits, resetText, yuan } from "./account-format"

type LedgerRow = { seq: number; time: string; createdAt: number; kind: string; domain: string; amount: string; raw: number }

const SIGNED_OUT_TEXT = "登录后可以查看账户与用量"

const ERROR_TEXT: Record<string, string> = {
  "not-authenticated": SIGNED_OUT_TEXT,
  unauthorized: "登录已失效,请重新登录",
  network: "暂时连不上账户服务",
}

const errorText = (error: string) => ERROR_TEXT[error] ?? `账户服务返回了错误(${error})`

function asState<T>(result: AccountResult<T> | undefined, loading: boolean, retry: () => void, isEmpty?: (value: T) => boolean): AsyncState<T> {
  if (loading || result === undefined) return { phase: "loading" }
  if (typeof result === "object" && result && "error" in result) return { phase: "error", message: errorText(result.error), retry }
  return settle(result as T, isEmpty)
}

/** 打开订阅 / 充值页之前标记过期:付款回来不到 30 秒,回到窗口也一定重取。 */
function openBilling(open: () => Promise<void>) {
  markAccountSummaryStale()
  void open()
}

export function AccountUsagePage(props: { now?: () => number }) {
  const now = () => (props.now ?? Date.now)()
  const [auth, setAuth] = createSignal<AuthState | undefined>()
  // 登录现值只经 auth-recovery 的唯一订阅入口(含首值送达与有界自探),不另接桥。
  onCleanup(subscribeAuthState(setAuth))
  const identity = createMemo(() => accountIdentityKey(auth()))

  // 摘要:显示共享现值;本页只记「这个账号这次没取到」,好说清原因并给重试。
  const [summaryFailure, setSummaryFailure] = createSignal<{ key: string; error: string }>()
  const loadSummary = () => {
    const key = identity()
    setSummaryFailure(undefined)
    if (key === undefined) return
    void readAccountSummary().then(
      (result) => {
        if (identity() === key && "error" in result) setSummaryFailure({ key, error: result.error })
      },
      () => {
        if (identity() === key) setSummaryFailure({ key, error: "network" })
      },
    )
  }
  createEffect(
    on(identity, (key) => {
      setSummaryFailure(undefined)
      if (key === undefined) return
      // 换号的那一轮登录态广播里,本页可能先于共享现值收到新身份:等这一轮走完(共享现值已按新身份清空)再取,
      // 否则这次取值会被那次清空作废。
      queueMicrotask(() => {
        if (identity() === key) loadSummary()
      })
    }),
  )
  const summaryState = (): AsyncState<AccountSummary> => {
    const value = accountSummary()
    if (value) return { phase: "ready", value }
    const failure = summaryFailure()
    if (failure && failure.key === identity()) return { phase: "error", message: errorText(failure.error), retry: loadSummary }
    return { phase: "loading" }
  }

  // 账本与七日用量随账号:没有身份不取;身份变了重取,旧身份迟到的回复由 createResource 丢掉(它只采纳最后发出的那一份)。
  const [daily, { refetch: refetchDaily, mutate: setDaily }] = createResource(identity, () => accountService.dailyUsage(7))
  const [ledger, { refetch: refetchLedger, mutate: setLedger }] = createResource(identity, () => accountService.transactions(50))
  createEffect(
    on(
      identity,
      () => {
        // 登出 / 换号:上一个账号已显示的值先清掉。
        setDaily(undefined)
        setLedger(undefined)
      },
      { defer: true },
    ),
  )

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
    <Show when={auth()} fallback={<AsyncBoundary state={{ phase: "loading" }}>{() => null}</AsyncBoundary>}>
      <Show
        when={identity()}
        fallback={
          <EmptyState
            icon="user"
            title={SIGNED_OUT_TEXT}
            actions={
              <Button variant="primary" icon="user" onClick={() => void accountIdentity.signIn()}>
                登录
              </Button>
            }
          />
        }
      >
        <AsyncBoundary state={summaryState()}>
          {() => (
            // 边界的 ready 分支只渲染一次;同一个账号的共享现值被别处(菜单打开、回到窗口)取新时,这里按新值重画。
            <Show when={accountSummary()} keyed>
              {(value) => (
                <>
                  <EntityDetailHeader
                    title={auth()?.account?.email ?? "已登录"}
                    badge={<span class="cp-account__plan">{value.plan.status === "active" ? value.plan.name : "未开通会员"}</span>}
                    meta={<span class="cp-num">余额 {yuan(value.balanceFen)}</span>}
                    actions={
                      <>
                        <Show when={value.plan.status === "none"}>
                          <Button variant="secondary" icon="arrow-up-right" onClick={() => openBilling(accountIdentity.openPlans)}>
                            查看套餐
                          </Button>
                        </Show>
                        <Button variant="primary" icon="wallet" onClick={() => openBilling(accountIdentity.openRecharge)}>
                          充值
                        </Button>
                      </>
                    }
                  />
                  <Show when={value.plan.status === "active" ? value.plan : undefined}>
                    {(plan) => (
                      <SettingGroup title="会员额度">
                        <div class="cp-account__meters">
                          <Show when={plan().window5h}>
                            {(quota) => (
                              <QuotaMeter label="5 小时额度" used={quota().usedCredits} total={quota().limitCredits} footStart={remainingCredits(quota())} footEnd={resetText(quota().resetsInMin, now())} />
                            )}
                          </Show>
                          <QuotaMeter
                            label="7 天额度"
                            used={plan().window7d.usedCredits}
                            total={plan().window7d.limitCredits}
                            footStart={remainingCredits(plan().window7d)}
                            footEnd={resetText(plan().window7d.resetsInMin, now())}
                          />
                        </div>
                      </SettingGroup>
                    )}
                  </Show>
                </>
              )}
            </Show>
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
            <DataTable label="账单" title="账单" columns={columns} rows={rows(value.transactions)} rowKey={(row) => String(row.seq)} exportName="账单" onExportCsv={downloadCsvFile} />
          )}
        </AsyncBoundary>
      </Show>
    </Show>
  )
}
