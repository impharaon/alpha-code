// 设置 · 账户与用量(spec BR-07 / AC-11,样张 #settings-account-usage)。账户卡(头像、名字、会员、管理账户);余额卡里是大号余额、
// 充值与 5 小时 / 7 天额度条(百分比与重置时间);近 7 日花费按来源叠加,图例行给合计;账单是可排序、可导出的表格
// (排序与导出用原值,表里显示格式化的字)。没有自动充值。数据都经 services/account(令牌只在 main)。
//
// #1934:摘要读共享现值(与头像菜单、模型选择器同一份,取值只经 `readAccountSummary`);账本与七日用量按账号身份
// (`accountIdentityKey`)取 —— 未登录不取,登出 / 换号先清再取,旧账号迟到的回复丢掉。未登录整页只有一张登录引导卡。
import "./account.css"
import { createEffect, createMemo, createResource, createSignal, on, onCleanup, Show } from "solid-js"
import {
  AsyncBoundary,
  Avatar,
  Badge,
  Button,
  Chart,
  compactNumber,
  csvFileContent,
  DataTable,
  downloadCsvFile,
  EmptyState,
  InlineNotice,
  QuotaMeter,
  SettingGroup,
  SettingRow,
  settle,
  type AsyncState,
  type DataColumn,
} from "../../design-system"
import { subscribeAuthState } from "../../auth-recovery"
import { accountIdentityKey, accountSummary, markAccountSummaryStale, readAccountSummary } from "../../account-summary"
import { accountIdentity, accountService, type AccountResult, type AccountSummary, type AccountTransaction, type AuthState, type DailyUsageDay } from "../../services/account"
import { SPEND_SOURCE_LABEL, SPEND_SOURCE_ORDER, accountInitial, accountName, ledgerRow, ledgerTime, remainingCredits, resetText, yuan } from "./account-format"

type LedgerRow = ReturnType<typeof ledgerRow>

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
    // 按记账时刻本身排序(同一分钟里的两笔也分得出先后);导出写到秒的完整时间;表里只显示月日时分。
    { key: "createdAt", label: "时间", sortable: true, dim: true, render: (row) => <span class="cp-num">{ledgerTime(row.createdAt)}</span>, csv: (row) => row.at },
    { key: "content", label: "内容" },
    { key: "kind", label: "类型", dim: true },
    { key: "amount", label: "金额", align: "right", sortable: true, render: (row) => <span class={row.positive ? "cp-num cp-account__in" : "cp-num"}>{row.amountText}</span> },
  ]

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
          {(value) => (
            <>
              <SettingGroup>
                <SettingRow
                  lead={
                    <span class="cp-account__avatar">
                      <Avatar initials={accountInitial(auth())} label={accountName(auth())} />
                    </span>
                  }
                  title={accountName(auth())}
                  badge={value.plan.status === "active" ? <Badge tone="ink">{value.plan.name}</Badge> : <Badge>未开通会员</Badge>}
                  control={
                    <>
                      <Show when={value.plan.status !== "active"}>
                        <Button variant="secondary" size="sm" icon="arrow-up-right" onClick={() => openBilling(accountIdentity.openPlans)}>
                          查看套餐
                        </Button>
                      </Show>
                      <Button variant="secondary" size="sm" icon="external" onClick={() => void accountIdentity.openAccount()}>
                        管理账户
                      </Button>
                    </>
                  }
                />
              </SettingGroup>
              <SettingGroup body="bare">
                <div class="sg cp-account__wallet">
                  <div class="cp-account__balance">
                    <div class="ui-kpi">
                      <span class="k">余额</span>
                      <span class="v cp-account__amount">{yuan(value.balanceFen)}</span>
                    </div>
                    <span class="grow" />
                    <Button variant="primary" size="sm" icon="plus" onClick={() => openBilling(accountIdentity.openRecharge)}>
                      充值
                    </Button>
                  </div>
                  <Show when={value.plan.status === "active" ? value.plan : undefined}>
                    {(plan) => (
                      <div class="cp-account__meters">
                        <Show when={plan().window5h}>
                          {(quota) => (
                            <QuotaMeter label="5 小时额度" readout="percent" note={resetText(quota().resetsInMin, now())} used={quota().usedCredits} total={quota().limitCredits} footStart={remainingCredits(quota())} />
                          )}
                        </Show>
                        <QuotaMeter
                          label="7 天额度"
                          readout="percent"
                          note={resetText(plan().window7d.resetsInMin, now())}
                          used={plan().window7d.usedCredits}
                          total={plan().window7d.limitCredits}
                          footStart={remainingCredits(plan().window7d)}
                        />
                      </div>
                    )}
                  </Show>
                </div>
              </SettingGroup>
            </>
          )}
        </AsyncBoundary>
        <SettingGroup title="最近 7 日花费" body="padded">
          <AsyncBoundary state={asState(daily(), daily.loading, refetchDaily)}>
            {(value: { days: DailyUsageDay[] }) => <SpendChart days={value.days} />}
          </AsyncBoundary>
        </SettingGroup>
        <AsyncBoundary state={asState(ledger(), ledger.loading, refetchLedger, (value) => value.transactions.length === 0)} empty={<InlineNotice tone="neutral">还没有账单记录</InlineNotice>}>
          {(value: { transactions: AccountTransaction[] }) => {
            const rows = value.transactions.map(ledgerRow)
            return (
              <SettingGroup
                title="账单"
                body="bare"
                actions={
                  <Button variant="ghost" size="xs" icon="download" onClick={() => downloadCsvFile(csvFileContent(columns, rows), "账单.csv")}>
                    导出
                  </Button>
                }
              >
                <DataTable label="账单" dense columns={columns} rows={rows} rowKey={(row) => String(row.seq)} />
              </SettingGroup>
            )
          }}
        </AsyncBoundary>
      </Show>
    </Show>
  )
}

/** 近 7 日花费按来源叠加(元);只画花过钱的来源,一样都没花就画一条「花费」。最后一天写「今天」。 */
function SpendChart(props: { days: DailyUsageDay[] }) {
  const sources = () => SPEND_SOURCE_ORDER.filter((source) => props.days.some((day) => (day.spendBySource[source] ?? 0) > 0))
  const series = () =>
    sources().length > 0
      ? sources().map((source) => ({ name: SPEND_SOURCE_LABEL[source], values: props.days.map((day) => (day.spendBySource[source] ?? 0) / 100) }))
      : [{ name: "花费", values: props.days.map(() => 0) }]
  const total = () => props.days.reduce((sum, day) => sum + day.spendFen, 0)
  return (
    <Chart
      type="bar"
      stacked
      title="最近 7 日花费"
      labels={props.days.map((day, index) => (index === props.days.length - 1 ? "今天" : day.date.slice(5)))}
      series={series()}
      format={(value) => yuan(Math.round(value * 100))}
      tickFormat={(value) => `¥${compactNumber(value)}`}
      legendEnd={
        <span class="cp-account__total">
          合计 <b class="cp-num">{yuan(total())}</b>
        </span>
      }
      height={170}
    />
  )
}
