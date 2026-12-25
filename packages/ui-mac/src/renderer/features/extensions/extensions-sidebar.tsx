// 定制中心的上下文左栏:连接器 / 技能 / 助手 / 扩展包四类 + 「已安装扩展包」列表(#1911 3A,AC-02,已批样张 #shell-hub;
// #2000 冻结稿 `2026-12-07-1994-ux-convergence/frames.html#hub-stage-status` 的左栏一列)。
// 分类与主区页签是同一个状态(`ext-hub-state` 的 hubSection);已安装列表与 ⌘K 读同一份投影(installed.ts):
// 包以显示名成一条、点开它的管理页;独立安装的条目点开由主区定位到那一行。当前项目一变、别处装卸了东西
// (main 的 hub-view-changed),列表自己重读(#1908 F06,#1973)。
// 每一条的尾巴只读 main 的状态投影、词只取 `extension-status-word.ts` 那一张表:已启用 = 绿点,要处理 = 黄/红一个词,
// 只有正在被操作的那一条转圈。
import { createSignal, For, on, onCleanup, Show, createEffect } from "solid-js"
import { hubSection, installedRowKey, openExtHubAt, openPackageManagement, setHubSection, type HubSection } from "../../extensions/ext-hub-state"
import { Button, ContextualSidebar, EmptyState, Icon, SidebarBody, SidebarHeader, SidebarItem, SidebarSearchTrigger, SidebarSection, StatusIndicator, type IconName } from "../../design-system"
import { brandOf } from "../../extensions/brand-of"
import { extIpc } from "../../extensions/ext-ipc"
import { useExtensionStatus } from "../../extensions/extension-status-client"
import { extensionStatusWord } from "../../extensions/extension-status-word"
import type { ExtensionStatusProjectionV1 } from "../../../../../ext/host/shared/extension-status-projection"
import type { ServerInfo } from "../../sidebar/use-projects"
import { installedEntries, type InstalledEntry } from "./installed"
import { sameDirectory } from "../../../../../util/src/path"

const CATEGORIES: ReadonlyArray<{ value: HubSection; label: string; icon: IconName }> = [
  { value: "connectors", label: "连接器", icon: "plug" },
  { value: "skills", label: "技能", icon: "zap" },
  { value: "agents", label: "助手", icon: "bot" },
  { value: "packages", label: "扩展包", icon: "package" },
]

const KIND_ICON: Record<HubSection, IconName> = { connectors: "plug", skills: "zap", agents: "bot", packages: "package" }

/** 一条已安装项对应的投影:包按 id + 作用域;独立安装的连接器按它的服务名(原生单条连接器也是一个包)。 */
export function projectionOfEntry(entry: InstalledEntry, projections: readonly ExtensionStatusProjectionV1[]): ExtensionStatusProjectionV1 | undefined {
  if (entry.kind === "package") return projections.find((item) => item.packageId === entry.packageId && item.scopeKey === entry.scopeKey)
  if (entry.type !== "mcp") return undefined
  return projections.find(
    (item) => (entry.scope === "project" ? item.scopeKey !== "" : item.scopeKey === "") && item.components.some((component) => component.kind === "mcp" && component.name === entry.name),
  )
}

/** 名称后的那一截:已启用只有绿点;正在被操作的转圈 + 一个词;要处理的一个词。没有投影 = 不写。 */
function EntryTail(props: { projection: ExtensionStatusProjectionV1 | undefined }) {
  const word = () => (props.projection ? extensionStatusWord(props.projection) : undefined)
  return (
    <Show when={word()}>
      {(current) => (
        <span data-rail-status={current().state}>
          <Show
            when={current().busy}
            fallback={<StatusIndicator status={current().tone} label={current().text} variant={current().quiet ? "only" : "dot"} />}
          >
            <span class="ui-status running">
              <Icon name="loader" size={12} class="spin" />
              <span class="lbl">{current().text}</span>
            </span>
          </Show>
        </span>
      )}
    </Show>
  )
}

export function ExtensionsSidebar(props: {
  projectDir?: string
  /** #2000 item 21 (K2):窗口正在看的目录(首页、草稿页也有)。状态投影只读它(main 为它读引擎);没定下来时不读。 */
  directory?: string
  server?: () => ServerInfo | undefined
  onSearch: () => void
  searchShortcut?: string
}) {
  const [installed, setInstalled] = createSignal<readonly InstalledEntry[]>([])
  const [failed, setFailed] = createSignal(false)
  /** AC-12:第一次读到已安装清单之前不显示「0」,也不显示「还没有安装扩展包」;读取中、空、读不到三态分开。 */
  const [loaded, setLoaded] = createSignal(false)
  const status = useExtensionStatus(() => props.directory, () => !!props.directory)
  // 连接器的状态变化(连上、要登录、启动失败)由引擎事件流报告,main 不另发变更:和右边的列表(use-extensions)读同一条流、
  // 在同样的事件上重读,左栏与列表才是同一个词。#2000 item 21:只听窗口正在看的目录 —— 它的连接器事件,与它自己的关闭
  // (窗口马上就会重新引导它,engine-sync 的 view);别的目录的事件不读(读的不是它们,刚被回收的目录也不该被读回来)。
  createEffect(() => {
    const follow = props.server?.()?.events
    if (!follow) return
    onCleanup(follow((eventDirectory, event) => {
      const viewed = props.directory
      if (!viewed || !sameDirectory(eventDirectory, viewed)) return
      if (event.type.startsWith("mcp") || event.type === "server.instance.disposed") void status.refresh()
    }))
  })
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
      setLoaded(true)
    } catch {
      if (mine === generation) setFailed(true)
    }
  }
  createEffect(on(() => props.projectDir, () => void refresh()))
  onCleanup(extIpc.onHubViewChanged(() => void refresh()))

  // 0.3.7 r2(样张 #hub-skills-list 左栏):「已安装扩展包」不随当前分类变,每个已装的包 / 独立条目只列一次;
  // 点包打开它的扩展包详情,点独立条目由它所在的频道定位到那一行。
  const open = (entry: InstalledEntry) => {
    if (entry.kind === "package") openPackageManagement(entry.packageId, hubSection(), entry.packageScope)
    else openExtHubAt(entry.sections[0], installedRowKey(entry.type, entry.name))
  }
  return (
    <ContextualSidebar label="定制中心">
      <SidebarHeader title="定制" />
      <SidebarSearchTrigger onOpen={props.onSearch} shortcut={props.searchShortcut} />
      <SidebarBody>
        <For each={CATEGORIES}>
          {(category) => (
            <SidebarItem
              label={category.label}
              icon={category.icon}
              active={hubSection() === category.value}
              onSelect={() => setHubSection(category.value)}
            />
          )}
        </For>
        <SidebarSection title="已安装扩展包" actions={<Show when={!failed()}><span class="num" data-installed-count="" aria-busy={loaded() ? undefined : "true"}>{loaded() ? installed().length : "…"}</span></Show>}>
          <Show
            when={!failed()}
            fallback={
              <EmptyState
                icon="circle-alert"
                title="读不到已安装列表"
                actions={<Button size="sm" variant="secondary" onClick={() => void refresh()}>重试</Button>}
              />
            }
          >
            <Show
              when={loaded()}
              fallback={
                <span data-installed-loading="" role="status" aria-busy="true" style={{ display: "flex", padding: "var(--a-space-1) var(--a-space-2)" }}>
                  <StatusIndicator status="running" label="读取中…" />
                </span>
              }
            >
              <Show when={installed().length > 0} fallback={<EmptyState icon="package" title="还没有安装扩展包" />}>
                <For each={installed()}>
                  {(entry) => {
                    const projection = () => projectionOfEntry(entry, status.projections())
                    const label = () => projection()?.displayName ?? entry.name
                    const brand = () => brandOf(label(), entry.kind === "package" ? entry.packageId : entry.name)
                    return (
                      <SidebarItem
                        label={label()}
                        brand={brand()}
                        icon={brand() ? undefined : KIND_ICON[entry.kind === "package" ? "packages" : entry.sections[0]]}
                        meta={
                          <>
                            <Show when={entry.scope === "project"}>本项目</Show>
                            <EntryTail projection={projection()} />
                          </>
                        }
                        onSelect={() => open(entry)}
                      />
                    )
                  }}
                </For>
              </Show>
            </Show>
          </Show>
        </SidebarSection>
      </SidebarBody>
    </ContextualSidebar>
  )
}
