// 对话模式的上下文左栏:项目与会话树(#1911 3A,AC-02,已批样张 #shell-chat;spec 能力保留表「项目与会话管理」)。
// #2000(样张 #shell-chat):顶上是品牌标与「Code Puppy」;「项目」一组(标题旁 + 添加项目)下是各项目与它的对话,
// 默认工作区里的对话单独一组「对话」;每行行尾是多久以前,正在回答的是转圈;一个项目超过 5 个对话时收成「显示另外 N 个」。
// 会话改名 / 复制内容 / 删除,项目新建对话 / 归档,以及「已归档 N 个项目」逐个或全部恢复 —— 都走既有项目 store
// (`use-projects`)与既有归档记录(`sidebar-state`),这里只换成设计系统的左栏与菜单。
import { createEffect, createMemo, createResource, createSignal, For, on, onCleanup, Show, untrack } from "solid-js"
import { clearHiddenProjects, hiddenProjects, hideProject, isProjectCollapsed, setProjectCollapsed, unhideProject } from "../sidebar/sidebar-state"
import { disambiguateProjectNames, projectSidebarGroups } from "../sidebar/project-display"
import { projectLabel } from "../sidebar/route"
import type { CodePuppyProject, CodePuppyProjectsApi, CodePuppySession } from "../sidebar/use-projects"
import { sessionDisplayTitle } from "../codepuppy-ui/session-title"
import { isDefaultWorkspaceDir, loadDefaultWorkspaceDir } from "../codepuppy-ui/default-workspace"
import { useServerSyncIfMounted } from "../stores/engine-sync"
import { Mark } from "../logo-codepuppy"
import {
  AlertDialog,
  Button,
  ContextualSidebar,
  Dialog,
  DropdownMenu,
  EmptyState,
  Icon,
  IconButton,
  Input,
  type MenuEntry,
  SidebarBody,
  SidebarFooter,
  SidebarHeader,
  SidebarItem,
  SidebarSearchTrigger,
  SidebarSection,
  Skeleton,
  toast,
} from "../design-system"

/** 一个项目先显示几个对话;更多的收在「显示另外 N 个」里。 */
export const SESSIONS_SHOWN = 5

/** 行尾的「多久以前」(样张 #shell-chat):刚刚 / N 分钟 / N 小时 / 昨天 / N 天(三天内)/ 月-日;跨年写年-月-日。 */
export function sessionAge(updated: number, now: number): string {
  const minutes = Math.floor((now - updated) / 60_000)
  if (minutes < 1) return "刚刚"
  if (minutes < 60) return `${minutes} 分钟`
  const at = new Date(updated)
  const today = new Date(now)
  const startOfToday = new Date(today.getFullYear(), today.getMonth(), today.getDate()).getTime()
  if (updated >= startOfToday) return `${Math.floor(minutes / 60)} 小时`
  const days = Math.ceil((startOfToday - updated) / 86_400_000)
  if (days <= 1) return "昨天"
  if (days <= 3) return `${days} 天`
  const pad = (value: number) => String(value).padStart(2, "0")
  return at.getFullYear() === today.getFullYear() ? `${pad(at.getMonth() + 1)}-${pad(at.getDate())}` : `${at.getFullYear()}-${pad(at.getMonth() + 1)}-${pad(at.getDate())}`
}

/** 左栏里可见的项目:去掉归档的,「/」虚拟项目按真实目录拆开(与旧侧栏同一个投影)。 */
export function visibleProjectGroups(projects: CodePuppyProject[], hidden: ReadonlySet<string>): CodePuppyProject[] {
  return projectSidebarGroups(projects).filter((project) => !hidden.has(project.worktree))
}

/**
 * 已归档的项目,按归档先后。归档记录本身就是唯一权威:数据层为了不对归档项目发任何请求,已经把它们从项目清单里拿掉,
 * 不能再拿清单去交叉(#1925)。重名按左栏同一条规则消歧(#1927),恢复的就是点的那一个。
 */
export function archivedProjects(hidden: ReadonlySet<string>): Array<{ worktree: string; name: string }> {
  return disambiguateProjectNames([...hidden].map((worktree) => ({ worktree, name: projectLabel(worktree) })))
}

export type ChatSidebarProps = {
  projects: CodePuppyProjectsApi
  activeSessionId?: () => string | undefined
  onOpenSession: (session: CodePuppySession) => void
  /** 删之前要做的事(本机插件会话先结束);抛错就不删。 */
  onBeforeDelete?: (session: CodePuppySession) => Promise<void>
  onNewChat: (directory?: string) => void
  onOpenProject: () => void
  onSearch: () => void
  searchShortcut?: string
  copyText?: (text: string) => Promise<void>
}

export function ChatSidebar(props: ChatSidebarProps) {
  const store = () => props.projects.store
  const groups = createMemo(() => visibleProjectGroups(store().projects, hiddenProjects()))
  // 默认工作区(没选项目时对话落的地方)里的对话单独成「对话」一组,其余是项目。
  const [defaultDir] = createResource(loadDefaultWorkspaceDir)
  const projects = createMemo(() => (defaultDir(), groups().filter((project) => !isDefaultWorkspaceDir(project.worktree))))
  const chats = createMemo(() => (defaultDir(), groups().filter((project) => isDefaultWorkspaceDir(project.worktree)).flatMap((project) => project.sessions)))
  const names = createMemo(() => new Map(disambiguateProjectNames(projects()).map((entry) => [entry.worktree, entry.name])))
  // 正在回答:只读已经打开的目录的运行态(不在引擎同步里挂着 = 不画转圈)。
  const sync = useServerSyncIfMounted()
  const running = (id: string) => ["busy", "retry"].includes(sync?.session.status(id)?.type ?? "idle")
  // 「多久以前」每分钟走一次。
  const [now, setNow] = createSignal(Date.now())
  const tick = setInterval(() => setNow(Date.now()), 60_000)
  onCleanup(() => clearInterval(tick))
  // 展开了「显示另外 N 个」的分组(项目目录;默认工作区那组记作 "")。
  const [expanded, setExpanded] = createSignal<ReadonlySet<string>>(new Set())
  const expand = (key: string) => setExpanded((current) => new Set([...current, key]))
  const shown = (key: string, sessions: CodePuppySession[]) => (expanded().has(key) ? sessions : sessions.slice(0, SESSIONS_SHOWN))
  const archived = createMemo(() => archivedProjects(hiddenProjects()))
  // #1927:打开一个会话(左栏、⌘K、活动回跳、通知)时,它所在的项目若收起就展开,并把那一行滚进视野。
  // 每个会话只处理一次:之后用户再收起这个项目不会被弹开;项目清单晚到时等它出现再处理。
  let tree: HTMLDivElement | undefined
  let revealed: string | undefined
  createEffect(() => {
    const id = props.activeSessionId?.()
    // 离开会话(新对话、首页)即清掉:之后再打开同一个会话算一次新的打开。
    if (!id) revealed = undefined
    if (!id || id === revealed) return
    const owner = groups().find((project) => project.sessions.some((session) => session.id === id))
    if (!owner) return
    revealed = id
    untrack(() => {
      if (isProjectCollapsed(owner.worktree)) setProjectCollapsed(owner.worktree, false)
      // 收在「显示另外 N 个」里的也展开,那一行才看得见。
      if (owner.sessions.findIndex((session) => session.id === id) >= SESSIONS_SHOWN) expand(isDefaultWorkspaceDir(owner.worktree) ? "" : owner.worktree)
    })
    queueMicrotask(() => tree?.querySelector<HTMLElement>('.cs-item .cs-hit[aria-current="page"]')?.closest<HTMLElement>(".cs-item")?.scrollIntoView({ block: "nearest" }))
  })
  const [renaming, setRenaming] = createSignal<{ id: string; title: string }>()
  const [deleting, setDeleting] = createSignal<CodePuppySession>()
  const copy = (text: string) => (props.copyText ?? ((value: string) => navigator.clipboard.writeText(value)))(text)

  const copySession = async (session: CodePuppySession) => {
    const text = await props.projects.copySession(session.id)
    if (text === undefined) return toast.error("没能取到对话内容")
    await copy(text).then(
      () => toast.success("已复制对话内容"),
      () => toast.error("没能写入剪贴板"),
    )
  }
  const archive = (project: CodePuppyProject) => {
    hideProject(project.worktree)
    void props.projects.reload()
  }
  const restore = (worktree: string) => {
    unhideProject(worktree)
    void props.projects.reload()
  }
  const restoreAll = () => {
    clearHiddenProjects()
    void props.projects.reload()
  }
  const archivedEntries = (): MenuEntry[] => [
    ...archived().map((project): MenuEntry => ({ label: `恢复「${project.name}」`, icon: "undo", onSelect: () => restore(project.worktree) })),
    ...(archived().length > 1 ? [{ kind: "separator" } as const, { label: "全部恢复", icon: "undo", onSelect: restoreAll } as const] : []),
  ]

  const sessionRow = (session: CodePuppySession, inProject: boolean) => (
    <SidebarItem
      label={sessionDisplayTitle(session.title)}
      sub={inProject}
      icon={inProject ? undefined : "message"}
      active={props.activeSessionId?.() === session.id}
      onSelect={() => props.onOpenSession(session)}
      meta={
        running(session.id) ? (
          <span role="img" aria-label="正在回答" data-session-running>
            <Icon name="loader" size={14} class="spin" />
          </span>
        ) : (
          sessionAge(session.updated, now())
        )
      }
      actions={
        <DropdownMenu
          label="对话操作"
          triggerClass="ui-iconbtn sm"
          placement="bottom-end"
          trigger={<Icon name="more" size={14} />}
          entries={[
            { label: "重命名", icon: "pencil", onSelect: () => setRenaming({ id: session.id, title: session.title }) },
            { label: "复制对话内容", icon: "copy", onSelect: () => void copySession(session) },
            { kind: "separator" },
            { label: "删除", icon: "trash", danger: true, onSelect: () => setDeleting(session) },
          ]}
        />
      }
    />
  )

  return (
    <ContextualSidebar label="对话">
      <SidebarHeader lead={<Mark class="mark" />} title="Code Puppy" actions={<IconButton icon="plus" label="新建对话" onClick={() => props.onNewChat()} />} />
      <SidebarSearchTrigger onOpen={props.onSearch} shortcut={props.searchShortcut} />
      <SidebarBody>
        <Show when={store().ready} fallback={<Skeleton lines={5} />}>
          <Show
            when={!store().error}
            fallback={
              <EmptyState
                icon="circle-alert"
                title="读不到项目与对话"
                actions={
                  <Button size="sm" variant="secondary" icon="refresh" onClick={() => void props.projects.reload()}>
                    重试
                  </Button>
                }
              />
            }
          >
            <Show
              when={groups().length > 0}
              fallback={
                <EmptyState
                  icon="message"
                  title="还没有对话"
                  actions={
                    <Button size="sm" variant="primary" icon="plus" onClick={() => props.onNewChat()}>
                      新建对话
                    </Button>
                  }
                />
              }
            >
              <div ref={tree}>
                <SidebarSection title="项目" actions={<IconButton icon="plus" label="添加项目" size="sm" onClick={() => props.onOpenProject()} />}>
                  <For each={projects()}>
                    {(project) => (
                      <SidebarSection
                        title={names().get(project.worktree) ?? project.name}
                        hint={project.worktree}
                        collapsible={{ collapsed: isProjectCollapsed(project.worktree), onToggle: () => setProjectCollapsed(project.worktree, !isProjectCollapsed(project.worktree)) }}
                        actions={
                          <DropdownMenu
                            label={`${names().get(project.worktree) ?? project.name} 的操作`}
                            triggerClass="ui-iconbtn sm"
                            placement="bottom-end"
                            trigger={<Icon name="more" size={14} />}
                            entries={[
                              { label: "在此项目新建对话", icon: "plus", onSelect: () => props.onNewChat(project.worktree) },
                              { label: "归档项目", icon: "archive", onSelect: () => archive(project) },
                            ]}
                          />
                        }
                      >
                        <For each={shown(project.worktree, project.sessions)}>{(session) => sessionRow(session, true)}</For>
                        <MoreRow total={project.sessions.length} expanded={expanded().has(project.worktree)} onExpand={() => expand(project.worktree)} />
                      </SidebarSection>
                    )}
                  </For>
                </SidebarSection>
                <Show when={chats().length > 0}>
                  <SidebarSection title="对话">
                    <For each={shown("", chats())}>{(session) => sessionRow(session, false)}</For>
                    <MoreRow total={chats().length} expanded={expanded().has("")} onExpand={() => expand("")} />
                  </SidebarSection>
                </Show>
              </div>
            </Show>
          </Show>
        </Show>
      </SidebarBody>
      <Show when={archived().length > 0}>
        <SidebarFooter>
          <DropdownMenu
            label={`已归档 ${archived().length} 个项目`}
            triggerClass="ui-btn ui-btn--ghost ui-btn--sm"
            placement="bottom-start"
            trigger={
              <>
                <Icon name="archive" size={14} />
                <span>{`已归档 ${archived().length} 个项目`}</span>
              </>
            }
            entries={archivedEntries()}
          />
        </SidebarFooter>
      </Show>
      <RenameDialog
        target={renaming()}
        onClose={() => setRenaming(undefined)}
        onCommit={async (id, title) => {
          if (!(await props.projects.renameSession(id, title))) throw new Error("改名没有成功,可以再试一次")
        }}
      />
      <AlertDialog
        open={deleting() !== undefined}
        onOpenChange={(open) => !open && setDeleting(undefined)}
        title="删除这个对话?"
        description={`「${sessionDisplayTitle(deleting()?.title ?? "")}」和它的全部消息会被删除。`}
        confirmLabel="删除"
        tone="danger"
        onConfirm={async () => {
          const target = deleting()
          if (!target) return
          await props.onBeforeDelete?.(target)
          if (!(await props.projects.deleteSession(target.id))) throw new Error("删除没有成功,可以再试一次")
        }}
      />
    </ContextualSidebar>
  )
}

/** 「显示另外 N 个」:超过 SESSIONS_SHOWN 个且还没展开时出现,点了整组展开。 */
function MoreRow(props: { total: number; expanded: boolean; onExpand: () => void }) {
  return (
    <Show when={!props.expanded && props.total > SESSIONS_SHOWN}>
      <SidebarItem label={`显示另外 ${props.total - SESSIONS_SHOWN} 个`} sub muted onSelect={() => props.onExpand()} />
    </Show>
  )
}

function RenameDialog(props: { target: { id: string; title: string } | undefined; onClose: () => void; onCommit: (id: string, title: string) => Promise<void> }) {
  const [value, setValue] = createSignal("")
  const [error, setError] = createSignal<string>()
  const [saving, setSaving] = createSignal(false)
  const open = () => props.target !== undefined
  createEffect(
    on(
      () => props.target,
      (target) => {
        setValue(target ? target.title : "")
        setError(undefined)
      },
    ),
  )
  const commit = async () => {
    const target = props.target
    const title = value().trim()
    if (!target || !title) return
    setSaving(true)
    setError(undefined)
    try {
      await props.onCommit(target.id, title)
      props.onClose()
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause))
    } finally {
      setSaving(false)
    }
  }
  return (
    <Dialog
      open={open()}
      onOpenChange={(next) => !next && props.onClose()}
      title="重命名对话"
      footer={
        <>
          <Button variant="ghost" onClick={() => props.onClose()}>
            取消
          </Button>
          <Button variant="primary" loading={saving()} disabled={!value().trim()} onClick={() => void commit()}>
            保存
          </Button>
        </>
      }
    >
      <Input label="名称" value={value()} onChange={setValue} onSubmit={() => void commit()} error={error()} />
    </Dialog>
  )
}
