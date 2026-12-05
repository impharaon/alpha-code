// 长期记忆(ADR-025/031/045;样张 #settings-memory-storage「长期记忆」)。查看、编辑、删除、确认待确认的候选、打开记忆文件夹。
// 真源是用户工作目录 Memory/*.md;写入、删除都在 main 完成并同步重渲带入对话的那份文件。删除只在用户点击时执行。
import { For, Show, createResource, createSignal, onCleanup } from "solid-js"
import {
  AsyncBoundary,
  Badge,
  Button,
  Dialog,
  EmptyState,
  IconButton,
  Input,
  SettingGroup,
  SettingRow,
  Select,
  Textarea,
  settle,
  toast,
} from "../../design-system"
import { memoryProjectKey, memoryService, type MemoryItem, type MemoryScope } from "../../services/memory"

type MemoryScopeOption = MemoryScope["kind"]

const scopeLabel = (scope: MemoryScope, projectKey: string | undefined) =>
  scope.kind === "user-private" ? "所有项目" : scope.kind === "unassigned" ? "未指定(不带入对话)" : scope.projectKey === projectKey ? "本项目" : scope.projectKey.split("/").pop() || scope.projectKey

type Draft = { id?: string; title: string; body: string; scope: MemoryScopeOption; baseRevision?: string }

export function MemorySection(props: { projectDirectory?: string }) {
  const projectKey = () => (props.projectDirectory ? memoryProjectKey(props.projectDirectory) : undefined)
  const [items, { refetch }] = createResource(() => memoryService.list())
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
    <SettingGroup
      title="长期记忆"
      actions={
        <>
          <Button variant="ghost" size="sm" icon="folder-open" onClick={() => void memoryService.openFolder()}>
            打开记忆文件夹
          </Button>
          <Button variant="secondary" size="sm" icon="plus" onClick={() => setDraft({ title: "", body: "", scope: projectKey() ? "project" : "user-private" })}>
            添加
          </Button>
        </>
      }
    >
      <AsyncBoundary
        state={items.loading ? { phase: "loading" } : settle(items())}
        empty={<EmptyState icon="notebook" title="还没有长期记忆" description="在对话里说「记住…」,或在这里添加" />}
      >
        {(list: MemoryItem[]) => (
          <For each={[...list].sort((a, b) => Number(b.state === "candidate") - Number(a.state === "candidate") || b.updatedAt - a.updatedAt)}>
            {(item) => (
              <SettingRow
                title={item.title}
                badge={item.state === "candidate" ? <Badge tone="warning">待确认</Badge> : undefined}
                description={<span class="cp-dim">{scopeLabel(item.scope, projectKey())}</span>}
                control={
                  <div class="cp-memory__actions">
                    <Show when={item.state === "candidate"}>
                      <Button variant="secondary" size="sm" onClick={() => void confirm(item)}>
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
    </SettingGroup>
  )
}
