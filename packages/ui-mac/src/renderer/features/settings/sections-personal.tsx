// 常规 / 外观 / 通知 / 快捷键 / 运行权限 —— `CodePuppySettings` 的各项,改动即经 settings-store 自动保存。
// 开关与分段控件在选择时提交;字号在步进确定后提交;快捷键在录到新组合时提交。每行行尾自己显示保存状态。
import { createMemo, createResource, createSignal, For, Show } from "solid-js"
import { EDITOR_APPS, type InstalledEditor } from "../../../shared/editor-apps"
import type { CodePuppySettings } from "../../../shared/settings-adapters"
import type { ColorScheme } from "../../../shared/theme-contract"
import { IconButton, NumberStepper, SegmentedControl, Select, SettingGroup, SettingRow, ShortcutRecorder, Switch, type SaveStatus } from "../../design-system"
import { chooseLocale, currentLocale } from "../../i18n"
import { comboToKeybind, effectiveKeybind, keybindToCombo, SHORTCUTS, type ShortcutGroup } from "./keybinds"
import { SAVED_HINT_MS, type SettingsChange, type SettingsStore } from "./settings-store"

export type SectionProps = { store: SettingsStore; editable: boolean }

/** 一行的保存状态接到 SettingRow 上。 */
function rowStatus(store: SettingsStore, key: string) {
  const state = () => store.row(key)
  return {
    get status() {
      return state().status
    },
    get error() {
      return state().error
    },
    onRetry: () => store.retry(key),
  }
}

function ToggleRow(props: SectionProps & { rowKey: string; title: string; description?: string; checked: boolean; change: (value: boolean) => SettingsChange }) {
  const row = rowStatus(props.store, props.rowKey)
  return (
    <SettingRow
      title={props.title}
      description={props.description}
      status={row.status}
      error={row.error}
      onRetry={row.onRetry}
      control={<Switch checked={props.checked} ariaLabel={props.title} disabled={!props.editable} onChange={(value) => void props.store.commit(props.rowKey, props.change(value))} />}
    />
  )
}

const general =
  <K extends keyof CodePuppySettings["general"]>(key: K, value: CodePuppySettings["general"][K]): SettingsChange =>
  (current) => ({ ...current, general: { ...current.general, [key]: value } })

export function GeneralSection(props: SectionProps) {
  const value = () => props.store.value()
  return (
    <>
      <Show when={value()}>
        {(current) => (
          <SettingGroup title="行为">
            <FollowupRow {...props} value={current().general.followup} />
            <ToggleRow
              {...props}
              rowKey="general.showCustomAgents"
              title="显示自定义助手"
              description="在助手选择里列出你创建或导入的助手"
              checked={current().general.showCustomAgents}
              change={(v) => general("showCustomAgents", v)}
            />
            <ToggleRow {...props} rowKey="general.releaseNotes" title="更新后显示版本说明" checked={current().general.releaseNotes} change={(v) => general("releaseNotes", v)} />
          </SettingGroup>
        )}
      </Show>
      <SettingGroup title="界面">
        <LanguageRow />
        <Show when={value()}>{(current) => <OpenFilesWithRow {...props} value={current().general.openFilesWith} />}</Show>
      </SettingGroup>
    </>
  )
}

/** 「系统默认」在选择框里的值(空串会被当成没选)。 */
const SYSTEM_DEFAULT = "system"

/** 本机装了的编辑器(main 按 bundle id 找);取不到 ⇒ 只有「系统默认」。 */
function loadInstalledEditors(): Promise<InstalledEditor[]> {
  const api = typeof window === "object" ? window.api : undefined
  return Promise.resolve()
    .then(() => api?.installedEditors?.())
    .then((list) => (Array.isArray(list) ? list : []), () => [])
}

/** 打开文件用(#2000 样张 #shell-settings):在 App 里打开代码 / 文本文件时用哪个编辑器;Office、PDF、图片和影音不受影响。 */
function OpenFilesWithRow(props: SectionProps & { value: string }) {
  const row = rowStatus(props.store, "general.openFilesWith")
  const [installed] = createResource(loadInstalledEditors, { initialValue: [] })
  const listed = createMemo(() => [
    { value: SYSTEM_DEFAULT, label: "系统默认" },
    ...installed().map((editor) => ({ value: editor.bundleId, label: editor.name, ...(editor.icon ? { image: editor.icon } : {}) })),
  ])
  // 选过的编辑器后来卸了:仍写出它的名字(打开时会落到系统默认)。
  const missing = createMemo(() => {
    const app = EDITOR_APPS.find((editor) => editor.bundleId === props.value)
    return app && !installed().some((editor) => editor.bundleId === app.bundleId) ? { value: app.bundleId, label: app.name } : undefined
  })
  const options = createMemo(() => {
    const extra = missing()
    return extra ? [...listed(), extra] : listed()
  })
  const current = () => props.value || SYSTEM_DEFAULT
  return (
    <SettingRow
      title="打开文件用"
      status={row.status}
      error={row.error}
      onRetry={row.onRetry}
      control={
        <Select
          label="打开文件用"
          hideLabel
          value={current()}
          options={options()}
          disabled={!props.editable}
          onChange={(next) => {
            if (next === current()) return
            void props.store.commit("general.openFilesWith", general("openFilesWith", next === SYSTEM_DEFAULT ? "" : next))
          }}
        />
      }
    />
  )
}

/** 回答进行中继续发送(#2000 样张 #shell-settings):排队 = 等这一轮答完再发;插入 = 带进正在进行的回答。 */
function FollowupRow(props: SectionProps & { value: CodePuppySettings["general"]["followup"] }) {
  const row = rowStatus(props.store, "general.followup")
  return (
    <SettingRow
      title="回答进行中继续发送"
      status={row.status}
      error={row.error}
      onRetry={row.onRetry}
      control={
        <SegmentedControl
          label="回答进行中继续发送"
          value={props.value}
          onChange={(next) => props.editable && void props.store.commit("general.followup", general("followup", next))}
          items={[
            { value: "queue", label: "排队" },
            { value: "steer", label: "插入" },
          ]}
        />
      }
    />
  )
}

/** 界面文案维护了简体中文与英文两份;别的系统语言落到英文。 */
const LANGUAGES = [
  { value: "zh", label: "简体中文" },
  { value: "en", label: "English" },
] as const
type LanguageChoice = (typeof LANGUAGES)[number]["value"]

/** 语言(#2000 样张 #shell-settings):选了立刻换,行尾说保存结果;不走设置仓(界面语言另有自己的存放处)。 */
function LanguageRow() {
  const [language, setLanguage] = createSignal<LanguageChoice>(currentLocale() === "zh" ? "zh" : "en")
  const [status, setStatus] = createSignal<SaveStatus>("idle")
  const choose = (next: LanguageChoice) => {
    setLanguage(next)
    setStatus("saving")
    chooseLocale(next).then(
      () => {
        setStatus("saved")
        setTimeout(() => setStatus((now) => (now === "saved" ? "idle" : now)), SAVED_HINT_MS)
      },
      () => setStatus("error"),
    )
  }
  return (
    <SettingRow
      title="语言"
      status={status()}
      error="没有记下来,下次打开会回到原来的语言"
      onRetry={() => choose(language())}
      control={<Select label="语言" hideLabel value={language()} options={LANGUAGES} onChange={choose} />}
    />
  )
}

export type ThemeControl = { colorScheme: () => ColorScheme; setColorScheme: (scheme: ColorScheme) => void }

export function AppearanceSection(props: SectionProps & { theme?: ThemeControl }) {
  const font = rowStatus(props.store, "appearance.fontSize")
  return (
    <SettingGroup title="界面">
      <Show when={props.theme}>
        {(theme) => (
          <SettingRow
            title="浅色与深色"
            control={
              <SegmentedControl
                label="浅色与深色"
                value={theme().colorScheme()}
                onChange={(scheme) => theme().setColorScheme(scheme)}
                items={[
                  { value: "light", label: "浅色", icon: "sun" },
                  { value: "dark", label: "深色", icon: "moon" },
                  { value: "system", label: "跟随系统", icon: "monitor" },
                ]}
              />
            }
          />
        )}
      </Show>
      <Show when={props.store.value()}>
        {(current) => (
          <SettingRow
            title="字号"
            status={font.status}
            error={font.error}
            onRetry={font.onRetry}
            control={
              <NumberStepper
                label="字号"
                unit="px"
                min={8}
                max={72}
                value={current().appearance.fontSize}
                disabled={!props.editable}
                onChange={(size) => void props.store.commit("appearance.fontSize", (s) => ({ ...s, appearance: { ...s.appearance, fontSize: size } }))}
              />
            }
          />
        )}
      </Show>
    </SettingGroup>
  )
}

const NOTIFICATIONS = [
  { key: "agent", title: "助手完成时通知" },
  { key: "permissions", title: "需要批准时通知" },
  { key: "errors", title: "出错时通知" },
] as const

export function NotificationsSection(props: SectionProps) {
  return (
    <Show when={props.store.value()}>
      {(current) => (
        <SettingGroup title="系统通知">
          <For each={NOTIFICATIONS}>
            {(item) => (
              <ToggleRow
                {...props}
                rowKey={`notifications.${item.key}`}
                title={item.title}
                checked={current().notifications[item.key]}
                change={(v) => (s) => ({ ...s, notifications: { ...s.notifications, [item.key]: v } })}
              />
            )}
          </For>
        </SettingGroup>
      )}
    </Show>
  )
}

export function RunPermissionsSection(props: SectionProps) {
  return (
    <Show when={props.store.value()}>
      {(current) => (
        <SettingGroup title="批准">
          <ToggleRow
            {...props}
            rowKey="permissions.autoApprove"
            title="自动批准权限"
            description="普通审批自动允许一次;访问工作区外的文件夹和安装扩展仍会询问"
            checked={current().permissions.autoApprove}
            change={(v) => (s) => ({ ...s, permissions: { ...s.permissions, autoApprove: v } })}
          />
        </SettingGroup>
      )}
    </Show>
  )
}

const SHORTCUT_GROUPS: readonly ShortcutGroup[] = ["对话", "窗口", "导航"]

const setKeybind =
  (id: string, keybind: string | undefined): SettingsChange =>
  (current) => {
    const keybinds = { ...current.keybinds }
    if (keybind) keybinds[id] = keybind
    else delete keybinds[id]
    return { ...current, keybinds }
  }

/** 所有快捷键回到默认(只清本表登记过的命令,别的键位原样保留)。 */
export const resetShortcuts: SettingsChange = (current) => {
  const keybinds = { ...current.keybinds }
  for (const shortcut of SHORTCUTS) delete keybinds[shortcut.id]
  return { ...current, keybinds }
}

export function ShortcutsSection(props: SectionProps) {
  const combos = () => {
    const overrides = props.store.value()?.keybinds
    return SHORTCUTS.map((shortcut) => ({ id: shortcut.id, label: shortcut.label, combo: keybindToCombo(effectiveKeybind(shortcut.id, overrides)) ?? "" }))
  }
  return (
    <Show when={props.store.value()}>
      {(current) => (
        <For each={SHORTCUT_GROUPS}>
          {(group) => (
            <SettingGroup title={group}>
              <For each={SHORTCUTS.filter((shortcut) => shortcut.group === group)}>
                {(shortcut) => {
                  const key = `keybind.${shortcut.id}`
                  const row = rowStatus(props.store, key)
                  const custom = () => Boolean(current().keybinds[shortcut.id]?.trim())
                  return (
                    <SettingRow
                      title={shortcut.label}
                      status={row.status}
                      error={row.error}
                      onRetry={row.onRetry}
                      control={
                        <>
                          <ShortcutRecorder
                            label={shortcut.label}
                            value={combos().find((item) => item.id === shortcut.id)?.combo}
                            bindings={combos().filter((item) => item.id !== shortcut.id)}
                            onChange={(combo) => void props.store.commit(key, setKeybind(shortcut.id, combo ? comboToKeybind(combo) : undefined))}
                          />
                          <Show when={custom() && props.editable}>
                            <IconButton icon="undo" label="恢复默认" size="sm" onClick={() => void props.store.commit(key, setKeybind(shortcut.id, undefined))} />
                          </Show>
                        </>
                      }
                    />
                  )
                }}
              </For>
            </SettingGroup>
          )}
        </For>
      )}
    </Show>
  )
}
