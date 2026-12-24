// #1994 §4.3.4(样张 #hub-import):「从本机其他工具导入」抽屉。只在用户点开时读本机 Claude Code / Codex 的扩展,
// 打开时一项都不勾;已安装的那几行不能再选。勾选与导入都只经 main 给的候选 id,renderer 不碰来源路径。
import { createEffect, createMemo, createSignal, on, Show } from "solid-js"
import { Badge, Button, Checkbox, DataTable, InlineNotice, SegmentedControl, Sheet, type DataColumn } from "../design-system"
import type { ExtensionScope, ExternalCandidate, ExternalCandidateSource } from "../../../../ext/host/shared/extension-status-projection"
import { extensionsIpc } from "./ext-ipc"
import { EXTERNAL_IMPORT_COPY } from "./package-copy"

type Filter = "all" | ExternalCandidateSource
type CandidateRow = { candidateId: string; name: string; source: string; componentCount: number; alreadyInstalled: boolean }

const SOURCES: readonly ExternalCandidateSource[] = ["claude", "codex"]
const sourceLabel = (source: ExternalCandidateSource) => (source === "claude" ? EXTERNAL_IMPORT_COPY.claude : EXTERNAL_IMPORT_COPY.codex)

/** 已选计数:只数仍在候选里、且没装过的那些(换筛选不丢勾选)。 */
export function externalImportSelection(candidates: readonly ExternalCandidate[], selected: ReadonlySet<string>) {
  const picked = candidates.filter((item) => !item.alreadyInstalled && selected.has(item.candidateId))
  return { ids: picked.map((item) => item.candidateId), items: picked.length, components: picked.reduce((sum, item) => sum + item.componentCount, 0) }
}

export function ExternalImportSheet(props: {
  open: boolean
  onOpenChange: (open: boolean) => void
  scope: ExtensionScope
  /** 导入成功后回调(刷新定制中心);抽屉随之关闭。 */
  imported?: (packageIds: readonly string[]) => void
}) {
  const [candidates, setCandidates] = createSignal<readonly ExternalCandidate[]>([])
  const [loading, setLoading] = createSignal(false)
  const [loadFailed, setLoadFailed] = createSignal(false)
  const [filter, setFilter] = createSignal<Filter>("all")
  const [selected, setSelected] = createSignal<ReadonlySet<string>>(new Set())
  const [busy, setBusy] = createSignal(false)
  const [failed, setFailed] = createSignal<false | "consent" | "other">(false)
  let generation = 0

  // 每次打开都重读、清空勾选:「打开时全部不勾选」。
  createEffect(
    on(
      () => props.open,
      (open) => {
        if (!open) return
        const current = ++generation
        setSelected(new Set<string>())
        setFilter("all")
        setFailed(false)
        setLoadFailed(false)
        setCandidates([])
        const api = extensionsIpc()
        if (!api) {
          setLoadFailed(true)
          return
        }
        setLoading(true)
        void Promise.all(SOURCES.map((source) => api.discoverExternalCandidates({ source, scope: props.scope })))
          .then((lists) => {
            if (current === generation) setCandidates(lists.flat())
          })
          .catch(() => {
            if (current === generation) setLoadFailed(true)
          })
          .finally(() => {
            if (current === generation) setLoading(false)
          })
      },
    ),
  )

  const count = (source: ExternalCandidateSource) => candidates().filter((item) => item.source === source).length
  const visible = createMemo(() => candidates().filter((item) => filter() === "all" || item.source === filter()))
  const selectable = () => visible().filter((item) => !item.alreadyInstalled)
  const allVisibleSelected = () => selectable().length > 0 && selectable().every((item) => selected().has(item.candidateId))
  const someVisibleSelected = () => selectable().some((item) => selected().has(item.candidateId))
  const summary = () => externalImportSelection(candidates(), selected())

  const toggle = (candidateId: string, checked: boolean) =>
    setSelected((prev) => {
      const next = new Set(prev)
      if (checked) next.add(candidateId)
      else next.delete(candidateId)
      return next
    })
  const toggleAll = (checked: boolean) =>
    setSelected((prev) => {
      const next = new Set(prev)
      for (const item of selectable()) {
        if (checked) next.add(item.candidateId)
        else next.delete(item.candidateId)
      }
      return next
    })

  const submit = async () => {
    const api = extensionsIpc()
    const ids = summary().ids
    if (!api || !ids.length || busy()) return
    setBusy(true)
    setFailed(false)
    try {
      const result = await api.importSelectedCandidates({ candidateIds: ids, scope: props.scope })
      if (!result.ok) {
        setFailed(result.code === "consent_required" ? "consent" : "other")
        return
      }
      props.imported?.(result.packageIds)
      props.onOpenChange(false)
    } catch {
      setFailed("other")
    } finally {
      setBusy(false)
    }
  }

  const rows = (): CandidateRow[] =>
    visible().map((item) => ({
      candidateId: item.candidateId,
      name: item.name,
      source: sourceLabel(item.source),
      componentCount: item.componentCount,
      alreadyInstalled: item.alreadyInstalled,
    }))
  const columns: DataColumn<CandidateRow>[] = [
    {
      key: "pick",
      label: EXTERNAL_IMPORT_COPY.pick,
      render: (row) => (
        <span data-import-pick={row.candidateId}>
          <Checkbox
            ariaLabel={row.name}
            checked={!row.alreadyInstalled && selected().has(row.candidateId)}
            disabled={row.alreadyInstalled}
            disabledReason={row.alreadyInstalled ? { message: EXTERNAL_IMPORT_COPY.installed } : undefined}
            onChange={(checked) => toggle(row.candidateId, checked)}
          />
        </span>
      ),
    },
    {
      key: "name",
      label: EXTERNAL_IMPORT_COPY.name,
      render: (row) => (
        <span data-import-row={row.candidateId} data-import-installed={row.alreadyInstalled ? "" : undefined}>
          {row.name}
          <Show when={row.alreadyInstalled}>
            {" "}
            <Badge>{EXTERNAL_IMPORT_COPY.installed}</Badge>
          </Show>
        </span>
      ),
    },
    { key: "source", label: EXTERNAL_IMPORT_COPY.source, dim: true },
    { key: "componentCount", label: EXTERNAL_IMPORT_COPY.components, align: "right" },
  ]

  return (
    <Show when={props.open}>
      <Sheet
        open={props.open}
        onOpenChange={props.onOpenChange}
        title={EXTERNAL_IMPORT_COPY.title}
        footer={
          <div class="codepuppy-ext-external-import-f" data-external-import-footer="">
            <span class="grow num" data-import-count="">
              {EXTERNAL_IMPORT_COPY.selected(summary().items, summary().components)}
            </span>
            <Button variant="secondary" disabled={busy()} onClick={() => props.onOpenChange(false)}>
              {EXTERNAL_IMPORT_COPY.cancel}
            </Button>
            <Button variant="primary" loading={busy()} disabledReason={summary().items === 0 ? { message: EXTERNAL_IMPORT_COPY.pickFirst } : undefined} onClick={() => void submit()}>
              {EXTERNAL_IMPORT_COPY.submit}
            </Button>
          </div>
        }
      >
        <div class="codepuppy-ext-external-import" data-external-import="">
          <SegmentedControl
            label={EXTERNAL_IMPORT_COPY.source}
            value={filter()}
            onChange={setFilter}
            size="sm"
            items={[
              { value: "all", label: EXTERNAL_IMPORT_COPY.all, count: candidates().length },
              { value: "claude", label: EXTERNAL_IMPORT_COPY.claude, count: count("claude") },
              { value: "codex", label: EXTERNAL_IMPORT_COPY.codex, count: count("codex") },
            ]}
          />
          <Show when={loadFailed()}>
            <InlineNotice tone="error">{EXTERNAL_IMPORT_COPY.loadFailed}</InlineNotice>
          </Show>
          <Show when={failed()}>
            <InlineNotice tone="error">{failed() === "consent" ? EXTERNAL_IMPORT_COPY.consentRequired : EXTERNAL_IMPORT_COPY.importFailed}</InlineNotice>
          </Show>
          <Show when={!loading() && !loadFailed() && candidates().length === 0}>
            <p class="codepuppy-ext-external-import-empty">{EXTERNAL_IMPORT_COPY.empty}</p>
          </Show>
          <Show when={candidates().length > 0}>
            <DataTable
              label={EXTERNAL_IMPORT_COPY.title}
              dense
              title={
                <span data-import-select-all="">
                  <Checkbox
                    label={EXTERNAL_IMPORT_COPY.selectAll}
                    checked={allVisibleSelected()}
                    indeterminate={!allVisibleSelected() && someVisibleSelected()}
                    disabled={selectable().length === 0}
                    onChange={toggleAll}
                  />
                </span>
              }
              columns={columns}
              rows={rows()}
              rowKey={(row) => row.candidateId}
            />
          </Show>
        </div>
      </Sheet>
    </Show>
  )
}
