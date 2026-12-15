// 窄栏底部的头像弹层(#2018 B3,样张 docs/design/2026-12-15-account-popover-classic):身份栏(头像、账户名、计费方式、会员徽标)、
// 账户现值卡(会员 / 7 天额度、余额、今日用量、近 14 天走势)与订阅 / 充值两个按钮,再是「账户与用量」「设置」、单行外观三段切换、
// 检查更新、帮助与反馈,最底下「退出登录」与可点击复制的版本号;以及「已就绪,重启安装」状态条(#1911 3A)。
// 更新状态的呈现沿用 updater-state-surface 的唯一映射。账户段与设置「账户与用量」读同一份登录态与同一份账户现值(#1934)。
import { createSignal, onCleanup, onMount, Show } from "solid-js"
import type { AccountSummary, AuthState } from "../../preload/types"
import type { UpdaterState } from "../../shared/updater-types"
import type { ColorScheme } from "../../shared/theme-contract"
import { Avatar, Badge, Button, Icon, IconButton, KbdCombo, KeyValueList, Popover, QuotaMeter, SegmentedControl, Sparkline, toast, type IconName, type KeyValue } from "../design-system"
import { subscribeAuthState } from "../auth-recovery"
import { accountIdentityKey, accountSummary, markAccountSummaryStale, refreshAccountSummary } from "../account-summary"
import { accountIdentity } from "../services/account"
import { formatBuildIdentity, runtimesService, type BuildIdentity } from "../services/runtimes"
import { FREE_ALLOWANCE_TEXT, accountDisplayName, accountInitial, compactTokens, remainingCredits, resetText, yuan } from "../features/account"
import { updaterSurfaceFor } from "../sidebar/updater-state-surface"
import { t } from "../i18n"
import { openSettingsSection } from "./mode"

export const FEEDBACK_URL = "https://codepuppy.cn/feedback"

export type RailMenuApi = {
  login: () => void
  logout: () => void
  openLink: (url: string) => void
  checkUpdates: () => void
  installUpdate: () => void
  subscribeUpdater: (cb: (state: UpdaterState) => void) => Promise<() => void> | (() => void)
}

export function windowRailMenuApi(): RailMenuApi {
  return {
    login: () => void window.api.auth.start(),
    logout: () => void window.api.auth.logout(),
    openLink: (url) => window.api.openLink(url),
    checkUpdates: () => void window.api.updater.check(),
    installUpdate: () => void window.api.updater.install(),
    subscribeUpdater: (cb) => window.api.updater.subscribe(cb),
  }
}

const SCHEMES: ReadonlyArray<{ value: ColorScheme; label: string }> = [
  { value: "light", label: "浅色" },
  { value: "dark", label: "深色" },
  { value: "system", label: "系统" },
]

/** 近 14 天走势只取最后 14 个点;少于两个点画不出走势,这一行不出。 */
const SPARK_DAYS = 14

/** 头像上的字:与设置「账户与用量」同一个(账户名的第一个字;没有名字 —— 含未登录、尚未读到 —— 写「我」)。 */
export function avatarInitials(auth: AuthState | undefined): string {
  return accountInitial(auth)
}

/** 身份栏第一行与头像的读屏名:尚未读到 / 未登录 / 账户名(邮箱或打码手机号,#2000;都没有写「已登录」,不当未登录)。 */
function accountLabel(auth: AuthState | undefined): string {
  if (!auth) return "正在读取账户…"
  if (auth.status !== "logged-in") return "未登录"
  return accountDisplayName(auth) ?? "已登录"
}

/** 身份栏第二行:已登录写计费方式;未登录说登录后有什么;尚未读到不写。 */
function accountSubline(auth: AuthState | undefined): string | undefined {
  if (!auth) return undefined
  if (auth.status !== "logged-in") return "登录后同步平台额度与云能力"
  return auth.mode === "platform" ? "平台计费" : "自带密钥"
}

/** 账户现值卡的各行(#1934 三类分开写;I-24 只写 7 天额度,没有会员时说每月有免费额度、不写数额)。 */
function summaryItems(summary: AccountSummary, now: number): KeyValue[] {
  const plan = summary.plan
  const series = summary.usageSeries.slice(-SPARK_DAYS).map((point) => point.tokens)
  const membership: KeyValue =
    plan.status === "active"
      ? {
          label: "7 天额度",
          value: (
            <span class="ui-acct-quota">
              <span class="ui-acct-quota-meta">
                <span>{remainingCredits(plan.window7d)}</span>
                <span class="faint">{resetText(plan.window7d.resetsInMin, now)}</span>
              </span>
              <QuotaMeter variant="track" label="7 天额度" used={plan.window7d.usedCredits} total={plan.window7d.limitCredits} />
            </span>
          ),
        }
      : { label: "会员", value: FREE_ALLOWANCE_TEXT }
  return [
    membership,
    { label: "余额", value: yuan(summary.balanceFen) },
    { label: "今日用量", value: compactTokens(summary.usage.todayTokens) },
    ...(series.length > 1
      ? [{ label: `近 ${series.length} 天`, value: <Sparkline values={series} width={96} height={20} label={`近 ${series.length} 天用量:${series.map(compactTokens).join("、")}`} /> }]
      : []),
  ]
}

/** 弹层里的一行动作(全宽、图标在左;只用设计系统的按钮)。 */
function ActionRow(props: { icon: IconName; label: string; danger?: boolean; shortcut?: string; onSelect: () => void }) {
  return (
    <Button variant={props.danger ? "danger-ghost" : "ghost"} size="sm" icon={props.icon} class="ui-acct-row" onClick={() => props.onSelect()}>
      <span class="grow">{props.label}</span>
      <Show when={props.shortcut}>{(combo) => <KbdCombo combo={combo()} />}</Show>
    </Button>
  )
}

export function RailAccountMenu(props: {
  api: RailMenuApi
  colorScheme: () => ColorScheme
  setColorScheme: (scheme: ColorScheme) => void
  onOpenSettings: () => void
}) {
  // 第一次拿到登录态之前是 undefined —— 「尚未读到」不是「未登录」(#1934)。
  const [auth, setAuth] = createSignal<AuthState | undefined>()
  onCleanup(subscribeAuthState(setAuth))
  const [open, setOpen] = createSignal(false)
  const [identity, setIdentity] = createSignal<BuildIdentity>()
  const [copied, setCopied] = createSignal(false)
  const signedIn = () => auth()?.status === "logged-in"
  const memberPlan = () => {
    const plan = accountSummary()?.plan
    return plan?.status === "active" ? plan : undefined
  }
  const onOpenChange = (next: boolean) => {
    setOpen(next)
    if (!next) return
    // 打开时取新账户现值(已登录才有可取的);版本号只取一次。
    if (accountIdentityKey(auth()) !== undefined) refreshAccountSummary()
    // 取不到(主进程没有这条通道或出错)就不显示版本号这一行。
    if (!identity()) void Promise.resolve().then(runtimesService.buildIdentity).then(setIdentity, () => undefined)
  }
  // 点了就收起弹层再做事;外观切换与复制版本号留在弹层里。
  const choose = (action: () => void) => () => {
    setOpen(false)
    action()
  }
  // 付款回来不到 30 秒,回到窗口也一定重取。
  const billing = (page: () => unknown) =>
    choose(() => {
      markAccountSummaryStale()
      void page()
    })
  const openPlans = billing(accountIdentity.openPlans)
  const openRecharge = billing(accountIdentity.openRecharge)
  const copyVersion = (value: BuildIdentity) =>
    void navigator.clipboard.writeText(formatBuildIdentity(value)).then(
      () => {
        setCopied(true)
        setTimeout(() => setCopied(false), 1500)
      },
      () => toast.error("没能复制"),
    )
  return (
    <Popover
      label="账户与偏好"
      triggerClass="rail-btn"
      placement="right-end"
      contentClass="ui-acct-pop"
      open={open()}
      onOpenChange={onOpenChange}
      trigger={<Avatar initials={avatarInitials(auth())} label={accountLabel(auth())} />}
    >
      <div class="ui-acct-head">
        <Avatar initials={avatarInitials(auth())} label={accountLabel(auth())} />
        <div class="ui-acct-id">
          <div class="ui-acct-name">{accountLabel(auth())}</div>
          <Show when={accountSubline(auth())}>{(line) => <div class="ui-acct-sub">{line()}</div>}</Show>
        </div>
        <Show when={signedIn() && accountSummary()}>
          <Show when={memberPlan()} fallback={<Badge>未开通会员</Badge>}>
            {(plan) => <Badge tone="ink">{plan().name}</Badge>}
          </Show>
        </Show>
      </div>
      <Show when={auth() && !signedIn()}>
        <div class="ui-acct-cta">
          <Button variant="primary" size="sm" icon="user" onClick={choose(() => props.api.login())}>
            登录 / 注册
          </Button>
        </div>
      </Show>
      <Show when={signedIn() && accountSummary()}>
        {(summary) => (
          <>
            <div class="ui-acct-card">
              <KeyValueList items={summaryItems(summary(), Date.now())} />
            </div>
            <div class="ui-acct-cta">
              <Show
                when={memberPlan()}
                fallback={
                  <>
                    <Button variant="primary" size="sm" icon="arrow-up-right" onClick={openPlans}>
                      查看套餐
                    </Button>
                    <Button variant="secondary" size="sm" icon="plus" onClick={openRecharge}>
                      充值
                    </Button>
                  </>
                }
              >
                <Button variant="secondary" size="sm" icon="plus" onClick={openRecharge}>
                  充值
                </Button>
                <Button variant="secondary" size="sm" icon="arrow-up-right" onClick={openPlans}>
                  管理订阅
                </Button>
              </Show>
            </div>
          </>
        )}
      </Show>
      <div class="ui-pop-sep" role="separator" />
      <Show when={signedIn()}>
        <ActionRow icon="gauge" label="账户与用量" onSelect={choose(() => openSettingsSection("account"))} />
      </Show>
      <ActionRow icon="settings" label="设置" shortcut="Mod+," onSelect={choose(() => props.onOpenSettings())} />
      <div class="ui-acct-row-static">
        <Icon name="sun" size={14} class="lead" />
        <span class="grow">外观</span>
        <SegmentedControl label="外观" size="sm" value={props.colorScheme()} onChange={(scheme) => props.setColorScheme(scheme)} items={SCHEMES} />
      </div>
      <ActionRow icon="refresh" label="检查更新" onSelect={choose(() => props.api.checkUpdates())} />
      <ActionRow icon="circle-help" label="帮助与反馈" onSelect={choose(() => props.api.openLink(FEEDBACK_URL))} />
      <Show when={signedIn() || identity()}>
        <div class="ui-pop-sep" role="separator" />
      </Show>
      <Show when={signedIn()}>
        <ActionRow icon="log-out" label="退出登录" danger onSelect={choose(() => props.api.logout())} />
      </Show>
      <Show when={identity()}>
        {(value) => (
          <Button variant="ghost" size="xs" class="ui-acct-ver" onClick={() => copyVersion(value())}>
            {copied() ? "已复制" : `版本 ${value().version}`}
          </Button>
        )}
      </Show>
    </Popover>
  )
}

/**
 * 更新状态条:「已就绪,重启安装」等后台到达的状态始终可见;「已是最新 / 检查失败」只在用户主动检查后出现。
 * 呈现由 `updaterSurfaceFor` 穷尽映射决定。
 */
export function UpdaterPill(props: {
  api: RailMenuApi
  solicited: () => boolean
  setSolicited: (value: boolean) => void
  /** 每一次状态到达(含订阅回放),外壳据此判断这是不是用户要的那次检查。 */
  onStatus?: (status: UpdaterState["status"]) => void
  /** 点「重启安装」:外壳把它记成用户要的那次 —— 重启恢复的更新安装前会先重验一次(检查 / 下载 / 失败都照实显示)。 */
  onInstall: () => void
  /** 失败后点「重试」:与「检查更新」同一个入口,这一条随即就地变成「正在检查更新…」再给结果。 */
  onRetry: () => void
}) {
  const [state, setState] = createSignal<UpdaterState>({ status: "disabled" })
  onMount(() => {
    let unsubscribe: (() => void) | undefined
    const receive = (next: UpdaterState) => {
      props.onStatus?.(next.status)
      setState(next)
    }
    void Promise.resolve(props.api.subscribeUpdater(receive)).then(
      (dispose) => (unsubscribe = typeof dispose === "function" ? dispose : undefined),
      () => undefined,
    )
    onCleanup(() => unsubscribe?.())
  })
  const surface = () => updaterSurfaceFor(state(), props.solicited())
  return (
    <Show when={surface()} keyed>
      {(current) => (
        <div class="ui-updater-pill" role="status" data-status={state().status}>
          <span class="ellipsis">{t(current.textKey, current.params)}</span>
          <Show when={current.action === "retry"}>
            <Button size="xs" variant="secondary" onClick={() => props.onRetry()}>
              {t("codepuppy.updater.retry")}
            </Button>
          </Show>
          <Show when={current.action === "install"}>
            <Button
              size="xs"
              variant="primary"
              onClick={() => props.onInstall()}
            >
              {t("codepuppy.updater.installNow")}
            </Button>
          </Show>
          <Show when={current.dismissible}>
            <IconButton icon="x" size="xs" label={t("codepuppy.updater.dismiss")} onClick={() => props.setSolicited(false)} />
          </Show>
        </div>
      )}
    </Show>
  )
}
