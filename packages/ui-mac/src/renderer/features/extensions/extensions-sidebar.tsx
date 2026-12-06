// 定制中心的上下文左栏:连接器 / 技能 / 助手三类 + 当前类的已安装列表(#1911 3A,AC-02,已批样张 #shell-hub)。
// 分类与主区页签是同一个状态(`ext-hub-state` 的 hubSection);已安装列表与 ⌘K 读同一份投影(installed.ts):
// 包以显示名成一条、点开它的管理页;独立安装的条目点开由主区定位到那一行。当前项目一变、别处装卸了东西
// (main 的 hub-view-changed),列表自己重读(#1908 F06,#1973)。
import { createMemo, createSignal, For, on, onCleanup, Show, createEffect } from "solid-js"
import { hubSection, installedRowKey, openExtHubAt, openPackageManagement, setHubSection, type HubSection } from "../../extensions/ext-hub-state"
import { ContextualSidebar, EmptyState, SidebarBody, SidebarHeader, SidebarItem, SidebarSearchTrigger, SidebarSection, type IconName } from "../../design-system"
import { extIpc } from "../../extensions/ext-ipc"
import { installedEntries, type InstalledEntry } from "./installed"

const CATEGORIES: ReadonlyArray<{ value: HubSection; label: string; icon: IconName }> = [
  { value: "connectors", label: "连接器", icon: "plug" },
  { value: "skills", label: "技能", icon: "zap" },
  { value: "agents", label: "助手", icon: "bot" },
]

export function ExtensionsSidebar(props: { projectDir?: string; onSearch: () => void; searchShortcut?: string }) {
  const [installed, setInstalled] = createSignal<readonly InstalledEntry[]>([])
  const [failed, setFailed] = createSignal(false)
  // 晚到的旧读数不覆盖新读数(换项目时两次读并发)。
  let generation = 0
  const refresh = async () => {
    const mine = ++generation
    try {
      const [packages, ledger] = await Promise.all([extIpc.installedPackages(), extIpc.listInstalls(props.projectDir)])
      if (mine !== generation) return
      const entries = installedEntries(packages, ledger, props.projectDir)
      setInstalled(entries ?? [])
      setFailed(entries === undefined)
    } catch {
      if (mine === generation) setFailed(true)
    }
  }
  createEffect(on(() => props.projectDir, () => void refresh()))
  onCleanup(extIpc.onHubViewChanged(() => void refresh()))

  const inSection = createMemo(() => installed().filter((entry) => entry.sections.includes(hubSection())))
  const countOf = (section: HubSection) => installed().filter((entry) => entry.sections.includes(section)).length
  const open = (entry: InstalledEntry) => {
    if (entry.kind === "package") openPackageManagement(entry.packageId, hubSection(), entry.packageScope)
    else openExtHubAt(entry.sections[0], installedRowKey(entry.type, entry.name))
  }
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
                onSelect={() => setHubSection(category.value)}
              />
            )}
          </For>
        </SidebarSection>
        <SidebarSection title="已安装">
          <Show when={!failed()} fallback={<EmptyState icon="circle-alert" title="读不到已安装列表" />}>
            <Show when={inSection().length > 0} fallback={<EmptyState icon="package" title="这一类还没有安装" />}>
              <For each={inSection()}>
                {(entry) => <SidebarItem label={entry.name} sub meta={entry.scope === "project" ? "本项目" : undefined} onSelect={() => open(entry)} />}
              </For>
            </Show>
          </Show>
        </SidebarSection>
      </SidebarBody>
    </ContextualSidebar>
  )
}
