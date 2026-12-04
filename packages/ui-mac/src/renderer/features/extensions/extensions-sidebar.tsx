// 定制中心的上下文左栏:连接器 / 技能 / 助手三类 + 当前类的已安装列表(#1911 3A,AC-02,已批样张 #shell-hub)。
// 分类与主区页签是同一个状态(`ext-hub-state` 的 hubSection);点已安装项由主区定位到那一行。
import { createMemo, createSignal, For, onMount, Show } from "solid-js"
import type { InstallLedgerView } from "../../../preload/types"
import { hubSection, installedRowKey, openExtHubAt, setHubSection, type HubSection } from "../../extensions/ext-hub-state"
import { ContextualSidebar, EmptyState, SidebarBody, SidebarHeader, SidebarItem, SidebarSearchTrigger, SidebarSection, type IconName } from "../../design-system"
import { extIpc } from "../../extensions/ext-ipc"
import { installedFromLedger, type InstalledExtension } from "./installed"

const CATEGORIES: ReadonlyArray<{ value: HubSection; label: string; icon: IconName }> = [
  { value: "connectors", label: "连接器", icon: "plug" },
  { value: "skills", label: "技能", icon: "zap" },
  { value: "agents", label: "助手", icon: "bot" },
]

export function ExtensionsSidebar(props: {
  listInstalls?: (projectDir?: string) => Promise<InstallLedgerView>
  projectDir?: string
  onSearch: () => void
  searchShortcut?: string
}) {
  const listInstalls = () => props.listInstalls ?? ((dir?: string) => extIpc.listInstalls(dir))
  const [installed, setInstalled] = createSignal<readonly InstalledExtension[]>([])
  const [failed, setFailed] = createSignal(false)
  const refresh = async () => {
    try {
      setInstalled(installedFromLedger(await listInstalls()(props.projectDir)))
      setFailed(false)
    } catch {
      setFailed(true)
    }
  }
  onMount(() => void refresh())
  const inSection = createMemo(() => installed().filter((item) => item.section === hubSection()))
  const countOf = (section: HubSection) => installed().filter((item) => item.section === section).length
  return (
    <ContextualSidebar label="定制中心">
      <SidebarHeader title="定制中心" />
      <SidebarSearchTrigger onOpen={props.onSearch} shortcut={props.searchShortcut} />
      <SidebarBody>
        <SidebarSection title="分类">
          <For each={CATEGORIES}>
            {(category) => (
              <SidebarItem
                label={category.label}
                icon={category.icon}
                active={hubSection() === category.value}
                meta={<span class="num">{countOf(category.value)}</span>}
                onSelect={() => {
                  setHubSection(category.value)
                  void refresh()
                }}
              />
            )}
          </For>
        </SidebarSection>
        <SidebarSection title="已安装">
          <Show when={!failed()} fallback={<EmptyState icon="circle-alert" title="读不到已安装列表" />}>
            <Show when={inSection().length > 0} fallback={<EmptyState icon="package" title="这一类还没有安装" />}>
              <For each={inSection()}>
                {(item) => (
                  <SidebarItem
                    label={item.name}
                    sub
                    meta={item.scope === "project" ? "本项目" : undefined}
                    onSelect={() => openExtHubAt(item.section, installedRowKey(item.type, item.name))}
                  />
                )}
              </For>
            </Show>
          </Show>
        </SidebarSection>
      </SidebarBody>
    </ContextualSidebar>
  )
}
