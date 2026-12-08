// 设置主区:720 居中的分组卡片,没有总保存按钮(#1911 3A,AC-04,已批样张 #shell-settings)。
// 本地设置读不到时给重试;本地设置损坏(authority-invalid)时给显式「恢复默认设置」,改任一项也会以默认值重基修复。
import { Match, onMount, Show, Switch } from "solid-js"
import { Banner, Button, PageScaffold, Skeleton } from "../../design-system"
import { settingsSection, type SettingsSectionId } from "./sections"
import {
  AppearanceSection,
  GeneralSection,
  NotificationsSection,
  resetShortcuts,
  RunPermissionsSection,
  ShortcutsSection,
  type ThemeControl,
} from "./sections-personal"
import { createToolsView, DiagnosticsSection, MemorySection, SlotSection, ToolsHeader, ToolsNetworkSection, windowSystemApis, type SystemApis } from "./sections-system"
import { settingsStore, type SettingsStore } from "./settings-store"

/** 依赖 `CodePuppySettings` 读值的分节(读不到 / 损坏时才需要提示)。 */
const STORE_SECTIONS: ReadonlySet<SettingsSectionId> = new Set(["general", "appearance", "notifications", "shortcuts", "run-permissions"])

export function SettingsPage(props: { section: SettingsSectionId; directory?: string; store?: SettingsStore; apis?: SystemApis; theme?: ThemeControl }) {
  const store = () => props.store ?? settingsStore()
  const apis = () => props.apis ?? windowSystemApis()
  const section = () => settingsSection(props.section)
  const editable = () => store().phase() === "ready" || store().phase() === "repair"
  onMount(() => {
    if (store().phase() !== "ready") void store().load()
  })
  const sectionProps = () => ({ store: store(), editable: editable() })
  // 工具与网络:页头吸顶,范围与搜索在页头上(#1994 #perm-settings);状态跨分节保留。
  const toolsView = createToolsView()
  return (
    <PageScaffold
      title={section().label}
      variant="centered"
      sticky={props.section === "tools-network"}
      actions={
        <Switch>
          <Match when={props.section === "shortcuts" && editable()}>
            <Button size="sm" variant="ghost" icon="undo" onClick={() => void store().commit("keybinds", resetShortcuts)}>
              全部恢复默认
            </Button>
          </Match>
          <Match when={props.section === "tools-network" && apis().toolPolicy !== undefined}>
            <ToolsHeader view={toolsView} directory={props.directory} />
          </Match>
        </Switch>
      }
    >
      <div data-settings-section={props.section}>
        <Show when={STORE_SECTIONS.has(props.section)}>
          <Switch>
            <Match when={store().phase() === "loading"}>
              <Skeleton lines={4} />
            </Match>
            <Match when={store().phase() === "failed"}>
              <Banner
                tone="error"
                actions={
                  <Button size="sm" variant="secondary" icon="refresh" onClick={() => void store().load()}>
                    重试
                  </Button>
                }
              >
                读不到本地设置
              </Banner>
            </Match>
            <Match when={store().phase() === "repair"}>
              <Banner
                tone="warning"
                actions={
                  <Button size="sm" variant="secondary" loading={store().row("repair").status === "saving"} onClick={() => void store().repair()}>
                    恢复默认设置
                  </Button>
                }
              >
                {store().row("repair").error ?? "本地设置已损坏,下面显示的是默认值"}
              </Banner>
            </Match>
          </Switch>
        </Show>
        <Switch>
          <Match when={props.section === "general"}>
            <GeneralSection {...sectionProps()} />
          </Match>
          <Match when={props.section === "appearance"}>
            <AppearanceSection {...sectionProps()} theme={props.theme} />
          </Match>
          <Match when={props.section === "notifications"}>
            <NotificationsSection {...sectionProps()} />
          </Match>
          <Match when={props.section === "shortcuts"}>
            <ShortcutsSection {...sectionProps()} />
          </Match>
          <Match when={props.section === "run-permissions"}>
            <RunPermissionsSection {...sectionProps()} />
          </Match>
          <Match when={props.section === "tools-network"}>
            <ToolsNetworkSection apis={apis()} directory={props.directory} view={toolsView} />
          </Match>
          <Match when={props.section === "memory"}>
            <MemorySection apis={apis()} directory={props.directory} />
          </Match>
          <Match when={props.section === "account" || props.section === "models" || props.section === "runtimes"}>
            <SlotSection id={props.section as "account" | "models" | "runtimes"} directory={props.directory} />
          </Match>
          <Match when={props.section === "diagnostics"}>
            <DiagnosticsSection apis={apis()} />
          </Match>
        </Switch>
      </div>
    </PageScaffold>
  )
}
