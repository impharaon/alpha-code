// 长期记忆(ADR-025/031/045;样张 #settings-memory-storage「长期记忆」)。在对话中用不用记忆的开关;有新记忆等确认时一条提示;
// 记忆条目按「全部 / 当前项目」筛,每条写归属与日期;查看、编辑、删除、确认候选、打开记忆文件夹。
// 真源是用户工作目录 Memory/*.md;写入、删除都在 main 完成并同步重渲带入对话的那份文件。删除只在用户点击时执行。
import { For, Show, createResource, createSignal, onCleanup, onMount } from "solid-js"
import {
  AsyncBoundary,
  Badge,
  Button,
  Dialog,
  EmptyState,
  IconButton,
  InlineNotice,
  Input,
  NumberStepper,
  SegmentedControl,
  SettingGroup,
  SettingRow,
  Select,
  Switch,
  Textarea,
  settle,
  toast,
} from "../../design-system"
import { memoryProjectKey, memoryService, type MemoryItem, type MemoryScope } from "../../services/memory"
import { MEMORY_CONTEXT_MAX_ITEMS } from "../../../../../ext/host/shared/memory-context"
import { settingsStore, type SettingsStore } from "../settings"

type MemoryScopeOption = MemoryScope["kind"]

const scopeLabel = (scope: MemoryScope, projectKey: string | undefined) =>
  scope.kind === "user-private" ? "所有项目" : scope.kind === "unassigned" ? "未指定(不带入对话)" : scope.projectKey === projectKey ? "本项目" : scope.projectKey.split("/").pop() || scope.projectKey

type Draft = { id?: string; title: string; body: string; scope: MemoryScopeOption; baseRevision?: string }

const day = (at: number) => {
  const date = new Date(at)
  return `${String(date.getMonth() + 1).padStart(2, "0")}-${String(date.getDate()).padStart(2, "0")}`
}

/** 「在对话中使用记忆」:设置仓里的 memory.inject,改了即存;main 按它重渲带入对话的那份文件。 */
function UseMemoryRow(props: { settings: SettingsStore }) {
  onMount(() => {
    if (props.settings.phase() !== "ready") void props.settings.load()
  })
  const row = () => props.settings.row("memory.inject")
  return (
    <Show when={props.settings.value()}>
      {(current) => (
        <SettingRow
          title="在对话中使用记忆"
          status={row().status}
          error={row().error}
          onRetry={() => props.settings.retry("memory.inject")}
          control={
            <Switch
              checked={current().memory.inject}
              ariaLabel="在对话中使用记忆"
              onChange={(inject) => void props.settings.commit("memory.inject", (value) => ({ ...value, memory: { ...value.memory, inject } }))}
            />
          }
        />
      )}
    </Show>
  )
}

/** 每次最多带入(样张 #settings-memory-storage,默认 5 条):本项目的先、所有项目的后,新的在前。 */
function MaxItemsRow(props: { settings: SettingsStore }) {
  const row = () => props.settings.row("memory.maxItems")
  return (
    <Show when={props.settings.value()}>
      {(current) => (
        <SettingRow
          title="每次最多带入"
          status={row().status}
          error={row().error}
          onRetry={() => props.settings.retry("memory.maxItems")}
          control={
            <NumberStepper
              label="每次最多带入"
              unit="条"
              min={1}
              max={MEMORY_CONTEXT_MAX_ITEMS}
              value={current().memory.maxItems}
              onChange={(maxItems) => void props.settings.commit("memory.maxItems", (value) => ({ ...value, memory: { ...value.memory, maxItems } }))}
            />
          }
        />
      )}
    </Show>
  )
}

export function MemorySection(props: { projectDirectory?: string; settings?: SettingsStore }) {
  const settings = props.settings ?? settingsStore()
  const projectKey = () => (props.projectDirectory ? memoryProjectKey(props.projectDirectory) : undefined)
  const [items, { refetch }] = createResource(() => memoryService.list())
  const [filter, setFilter] = createSignal<"all" | "project">("all")
  const inProject = (item: MemoryItem) => item.scope.kind === "user-private" || (item.scope.kind === "project" && item.scope.projectKey === projectKey())
  const candidates = () => (items() ?? []).filter((item) => item.state === "candidate")
  const shown = () => {
    const list = items()
    if (!list) return list
    return filter() === "project" && projectKey() ? list.filter(inProject) : list
  }
  let listRef: HTMLDivElement | undefined
  /** 「查看」:带到第一条待确认的记忆,焦点落在它的「确认」上。 */
  const reviewCandidates = () => {
    setFilter("all")
    queueMicrotask(() => listRef?.querySelector<HTMLElement>("[data-memory-confirm]")?.focus())
  }
  onCleanup(memoryService.onChange(() => void refetch()))
  const [draft, setDraft] = createSignal<Draft>()
  const [saving, setSaving] = createSignal(false)

  const scopeOptions = () => [
    ...(projectKey() ? [{ value: "project" as const, label: "本项目" }] : []),
    { value: "user-private" as const, label: "所有项目" },
    { value: "unassigned" as const, label: "未指定(不带入对话)" },
  ]
  const toScope = (option: MemoryScopeOption, existing?: MemoryScope): MemoryScope =>
    option === "project" ? (existing?.kind === "project" ? existing : { kind: "project", projectKey: projectKey()! }) : { kind: option }
  const optionOf = (scope: MemoryScope): MemoryScopeOption => scope.kind

  const edit = async (item: MemoryItem) => {
    const read = await memoryService.read(item.id)
    if (!read.ok) return toast.error("没能打开这条记忆", read.message)
    setDraft({ id: item.id, title: read.item.title, body: read.body, scope: optionOf(read.item.scope), baseRevision: read.item.revision })
  }
  const save = async (value: Draft) => {
    setSaving(true)
    const existing = value.id ? items()?.find((item) => item.id === value.id)?.scope : undefined
    const result = await memoryService.upsert({ ...(value.id ? { id: value.id, baseRevision: value.baseRevision } : {}), title: value.title, body: value.body, scope: toScope(value.scope, existing) })
    setSaving(false)
    if (!result.ok) return toast.error(result.code === "conflict" ? "这条记忆刚被改过,请重新打开再改" : "没能保存", result.message)
    setDraft(undefined)
    void refetch()
  }
  const remove = async (item: MemoryItem) => {
    const result = await memoryService.delete([item.id])
    if (!result.ok) return toast.error("没能删除", result.message)
    toast.success(`已删除「${item.title}」`)
    void refetch()
  }
  const confirm = async (item: MemoryItem) => {
    const result = await memoryService.confirmCandidate(item.id)
    if (!result.ok) return toast.error("没能确认", result.message)
    void refetch()
  }

  return (
    <>
      <SettingGroup
        title="长期记忆"
        actions={
          <Button variant="ghost" size="sm" icon="folder-open" onClick={() => void memoryService.openFolder()}>
            打开记忆文件夹
          </Button>
        }
      >
        <UseMemoryRow settings={settings} />
        <MaxItemsRow settings={settings} />
      </SettingGroup>
      <Show when={candidates().length > 0}>
        <div class="cp-memory__notice">
          <InlineNotice
            tone="info"
            actions={
              <Button variant="secondary" size="sm" onClick={reviewCandidates}>
                查看
              </Button>
            }
          >
            有 {candidates().length} 条来自对话的新记忆等你确认
          </InlineNotice>
        </div>
      </Show>
      <SettingGroup
        title="记忆条目"
        actions={
          <>
            <Show when={projectKey()}>
              <SegmentedControl
                label="显示哪些记忆"
                size="sm"
                value={filter()}
                onChange={setFilter}
                items={[
                  { value: "all", label: "全部", count: items()?.length ?? 0 },
                  { value: "project", label: "当前项目", count: (items() ?? []).filter(inProject).length },
                ]}
              />
            </Show>
            <Button variant="secondary" size="sm" icon="plus" onClick={() => setDraft({ title: "", body: "", scope: projectKey() ? "project" : "user-private" })}>
              添加
            </Button>
          </>
        }
      >
        <div ref={listRef} class="cp-memory__list">
          <AsyncBoundary
            state={items.loading ? { phase: "loading" } : settle(shown())}
            empty={<EmptyState icon="notebook" title="还没有长期记忆" description="在对话里说「记住…」,或在这里添加" />}
          >
            {(list: MemoryItem[]) => (
              <For each={[...list].sort((a, b) => Number(b.state === "candidate") - Number(a.state === "candidate") || b.updatedAt - a.updatedAt)}>
                {(item) => (
                  <SettingRow
                    title={item.title}
                    badge={item.state === "candidate" ? <Badge tone="warning">待确认</Badge> : undefined}
                    description={<span class="cp-dim cp-num">{`${scopeLabel(item.scope, projectKey())} · ${day(item.updatedAt)}`}</span>}
                    control={
                      <div class="cp-memory__actions">
                        <Show when={item.state === "candidate"}>
                          <Button variant="secondary" size="sm" data-memory-confirm onClick={() => void confirm(item)}>
                            确认
                          </Button>
                        </Show>
                        <IconButton icon="pencil" size="sm" label={`编辑 ${item.title}`} onClick={() => void edit(item)} />
                        <IconButton icon="trash" size="sm" label={`删除 ${item.title}`} onClick={() => void remove(item)} />
                      </div>
                    }
                  />
                )}
              </For>
            )}
          </AsyncBoundary>
        </div>
      </SettingGroup>
      <Show when={draft()}>
        {(value) => (
          <Dialog
            open
            onOpenChange={(open) => !open && setDraft(undefined)}
            title={value().id ? "编辑记忆" : "添加记忆"}
            footer={
              <Button variant="primary" loading={saving()} disabledReason={value().title.trim() ? undefined : { message: "先写一个标题" }} onClick={() => void save(value())}>
                保存
              </Button>
            }
          >
            <Input label="标题" value={value().title} onChange={(title) => setDraft({ ...value(), title })} />
            <Textarea label="内容" rows={6} value={value().body} onChange={(body) => setDraft({ ...value(), body })} />
            <Select label="带入哪些对话" value={value().scope} options={scopeOptions()} onChange={(scope) => setDraft({ ...value(), scope })} />
          </Dialog>
        )}
      </Show>
    </>
  )
}
