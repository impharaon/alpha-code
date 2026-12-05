// 窄栏底部的头像菜单:账户登录/退出、浅深色快速切换、检查更新、帮助与反馈;以及「已就绪,重启安装」状态条
// (#1911 3A,spec 设置能力保留表「账户弹层快捷项与更新」)。更新状态的呈现沿用 updater-state-surface 的唯一映射。
import { createSignal, onCleanup, onMount, Show } from "solid-js"
import type { AuthState } from "../../preload/types"
import type { UpdaterState } from "../../shared/updater-types"
import type { ColorScheme } from "../../shared/theme-contract"
import { Avatar, Button, DropdownMenu, IconButton, type IconName, type MenuEntry } from "../design-system"
import { subscribeAuthState } from "../auth-recovery"
import { updaterSurfaceFor } from "../sidebar/updater-state-surface"
import { t } from "../i18n"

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

/** 头像上的两个字:邮箱首字母,未登录显示「我」。 */
export function avatarInitials(auth: AuthState): string {
  const email = auth.account?.email
  return email ? email.slice(0, 1).toUpperCase() : "我"
}

export function RailAccountMenu(props: {
  api: RailMenuApi
  colorScheme: () => ColorScheme
  setColorScheme: (scheme: ColorScheme) => void
  onOpenSettings: () => void
}) {
  const [auth, setAuth] = createSignal<AuthState>({ status: "logged-out", mode: "byok" })
  onCleanup(subscribeAuthState(setAuth))
  const loggedIn = () => auth().status === "logged-in"
  const entries = (): MenuEntry[] => [
    { kind: "label", label: auth().account?.email ?? "未登录" },
    loggedIn() ? { label: "退出登录", icon: "log-out", onSelect: props.api.logout } : { label: "登录", icon: "user", onSelect: props.api.login },
    { kind: "separator" },
    ...SCHEMES.map(
      (scheme): MenuEntry => ({
        // 当前选中的方案打勾,其余显示各自图标。
        label: scheme.label,
        icon: scheme.value === props.colorScheme() ? "check" : scheme.icon,
        onSelect: () => props.setColorScheme(scheme.value),
      }),
    ),
    { kind: "separator" },
    { label: "设置", icon: "settings", shortcut: "Mod+,", onSelect: props.onOpenSettings },
    { label: "检查更新", icon: "refresh", onSelect: props.api.checkUpdates },
    { label: "帮助与反馈", icon: "circle-help", onSelect: () => props.api.openLink(FEEDBACK_URL) },
  ]
  return (
    <DropdownMenu
      label="账户与偏好"
      triggerClass="rail-btn"
      placement="bottom-start"
      trigger={<Avatar initials={avatarInitials(auth())} label={auth().account?.email ?? "未登录"} />}
      entries={entries()}
    />
  )
}

/**
 * 更新状态条:「已就绪,重启安装」等后台到达的状态始终可见;「已是最新 / 检查失败」只在用户主动检查后出现。
 * 呈现由 `updaterSurfaceFor` 穷尽映射决定。
 */
export function UpdaterPill(props: { api: RailMenuApi; solicited: () => boolean; setSolicited: (value: boolean) => void }) {
  const [state, setState] = createSignal<UpdaterState>({ status: "disabled" })
  onMount(() => {
    let unsubscribe: (() => void) | undefined
    void Promise.resolve(props.api.subscribeUpdater(setState)).then(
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
          <Show when={current.action === "install"}>
            <Button
              size="xs"
              variant="primary"
              onClick={() => {
                props.setSolicited(true)
                props.api.installUpdate()
              }}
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
