// 窄栏底部的头像菜单:账户段(登录态、计费方式、会员 / 余额 / 今日用量、「账户与用量」、登录 / 退出)、浅深色快速切换、
// 检查更新、帮助与反馈;以及「已就绪,重启安装」状态条(#1911 3A,spec 设置能力保留表「账户弹层快捷项与更新」)。
// 更新状态的呈现沿用 updater-state-surface 的唯一映射。账户段与设置「账户与用量」读同一份登录态与同一份账户现值(#1934)。
import { createSignal, onCleanup, onMount, Show } from "solid-js"
import type { AccountSummary, AuthState } from "../../preload/types"
import type { UpdaterState } from "../../shared/updater-types"
import type { ColorScheme } from "../../shared/theme-contract"
import { Avatar, Button, DropdownMenu, IconButton, type IconName, type MenuEntry } from "../design-system"
import { subscribeAuthState } from "../auth-recovery"
import { accountIdentityKey, accountSummary, markAccountSummaryStale, refreshAccountSummary } from "../account-summary"
import { accountIdentity } from "../services/account"
import { accountDisplayName, accountInitial, compactTokens, remainingCredits, resetText, yuan } from "../features/account"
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

const SCHEMES: ReadonlyArray<{ value: ColorScheme; label: string; icon: IconName }> = [
  { value: "light", label: "浅色", icon: "sun" },
  { value: "dark", label: "深色", icon: "moon" },
  { value: "system", label: "跟随系统", icon: "monitor" },
]

/** 头像上的字:与设置「账户与用量」同一个(账户名的第一个字;没有名字 —— 含未登录、尚未读到 —— 写「我」)。 */
export function avatarInitials(auth: AuthState | undefined): string {
  return accountInitial(auth)
}

/** 账户段第一行与头像的读屏名:尚未读到 / 未登录 / 账户名(邮箱或打码手机号,#2000;都没有写「已登录」,不当未登录)。 */
function accountLabel(auth: AuthState | undefined): string {
  if (!auth) return "正在读取账户…"
  if (auth.status !== "logged-in") return "未登录"
  return accountDisplayName(auth) ?? "已登录"
}

export type AccountMenuActions = {
  login: () => void
  logout: () => void
  /** 设置「账户与用量」。 */
  openAccount: () => void
  /** 订阅页(没有会员时)。 */
  openPlans: () => void
}

/**
 * 头像菜单的账户段(#1934)。尚未读到登录态只写「正在读取账户…」,不出登录 / 退出;未登录只给「登录」;
 * 已登录写邮箱与计费方式,账户现值在时分三类写会员、余额、今日用量,再给「账户与用量」与「退出登录」。
 */
export function accountMenuEntries(auth: AuthState | undefined, summary: AccountSummary | null, actions: AccountMenuActions, now: number = Date.now()): MenuEntry[] {
  if (!auth) return [{ kind: "label", label: accountLabel(auth) }]
  if (auth.status !== "logged-in") return [{ kind: "label", label: accountLabel(auth) }, { label: "登录", icon: "user", onSelect: actions.login }]
  return [
    { kind: "label", label: accountLabel(auth) },
    { kind: "label", label: auth.mode === "platform" ? "平台计费" : "自带密钥" },
    ...(summary ? summaryEntries(summary, actions, now) : []),
    { label: "账户与用量", icon: "gauge", onSelect: actions.openAccount },
    { label: "退出登录", icon: "log-out", onSelect: actions.logout },
  ]
}

function summaryEntries(summary: AccountSummary, actions: AccountMenuActions, now: number): MenuEntry[] {
  const plan = summary.plan
  const membership: MenuEntry[] =
    plan.status === "active"
      ? [
          { kind: "label", label: `${plan.name} · 7 天 ${remainingCredits(plan.window7d)} · ${resetText(plan.window7d.resetsInMin, now)}` },
          ...(plan.window5h ? [{ kind: "label" as const, label: `5 小时 ${remainingCredits(plan.window5h)} · ${resetText(plan.window5h.resetsInMin, now)}` }] : []),
        ]
      : [{ label: "查看套餐", icon: "arrow-up-right", onSelect: actions.openPlans }]
  return [...membership, { kind: "label", label: `余额 ${yuan(summary.balanceFen)}` }, { kind: "label", label: `今日用量 ${compactTokens(summary.usage.todayTokens)}` }]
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
  const actions: AccountMenuActions = {
    login: () => props.api.login(),
    logout: () => props.api.logout(),
    openAccount: () => openSettingsSection("account"),
    openPlans: () => {
      // 付款回来不到 30 秒,回到窗口也一定重取。
      markAccountSummaryStale()
      void accountIdentity.openPlans()
    },
  }
  // 打开菜单时取新账户现值(已登录才有可取的)。
  const refreshOnOpen = (open: boolean) => {
    if (open && accountIdentityKey(auth()) !== undefined) refreshAccountSummary()
  }
  // 选中时调的函数只建一次:菜单开着时账户现值回来、条目重算,没变的项才是「同一项」,节点与键盘焦点留在原处。
  const schemes = SCHEMES.map((scheme) => ({ ...scheme, select: () => props.setColorScheme(scheme.value) }))
  const openSettings = () => props.onOpenSettings()
  const checkUpdates = () => props.api.checkUpdates()
  const openHelp = () => props.api.openLink(FEEDBACK_URL)
  const entries = (): MenuEntry[] => [
    ...accountMenuEntries(auth(), accountSummary(), actions),
    { kind: "separator" },
    ...schemes.map(
      (scheme): MenuEntry => ({
        // 当前选中的方案打勾,其余显示各自图标。
        label: scheme.label,
        icon: scheme.value === props.colorScheme() ? "check" : scheme.icon,
        onSelect: scheme.select,
      }),
    ),
    { kind: "separator" },
    { label: "设置", icon: "settings", shortcut: "Mod+,", onSelect: openSettings },
    { label: "检查更新", icon: "refresh", onSelect: checkUpdates },
    { label: "帮助与反馈", icon: "circle-help", onSelect: openHelp },
  ]
  return (
    <DropdownMenu
      label="账户与偏好"
      triggerClass="rail-btn"
      placement="bottom-start"
      trigger={<Avatar initials={avatarInitials(auth())} label={accountLabel(auth())} />}
      entries={entries()}
      onOpenChange={refreshOnOpen}
    />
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
