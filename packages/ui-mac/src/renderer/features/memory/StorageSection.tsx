// 本机存储(样张 #settings-memory-storage「本机存储」):标题行写总占用;卡里先是按类分段的占用条(会话记录、扩展与组件、缓存、备份),
// 下面一行「可回收的缓存」:说有多少可回收,重新检查、立即回收。已安装的扩展不受影响(回收只动没有任何安装引用、且过了宽限期的缓存)。
import { Show, createResource, createSignal, onCleanup } from "solid-js"
import { Button, SettingGroup, SettingRow, StackedMeter } from "../../design-system"
import { storageService, type ExtensionStorageResult, type ExtensionStorageSnapshot, type StorageUsageCategory } from "../../services/storage"
import { formatBytes } from "../activity"

const POLL_MS = 200
const CATEGORY: Record<StorageUsageCategory, string> = { sessions: "会话记录", extensions: "扩展与组件", cache: "缓存", backups: "备份" }
const UNAFFECTED = "已安装的扩展不受影响"
const count = (value: number) => value.toLocaleString("zh-CN")

/** 「可回收的缓存」一行的说明:一句话说清现在的结果。 */
function cacheSummary(snapshot: ExtensionStorageSnapshot): string {
  if (snapshot.state === "checking") return "正在检查…"
  if (snapshot.state === "collecting") return "正在回收…"
  const result = snapshot.state === "ready" ? snapshot.result : undefined
  if (!result) return `还没检查过 · ${UNAFFECTED}`
  if (result.code === "busy") return "扩展正在安装或更新,稍后再试"
  if (result.code === "fail-closed") return "检查到异常,这次没有回收任何内容"
  if (result.code === "worker-failed") return "检查没有完成,可以再试一次"
  const parts = [result.sweptCount > 0 ? `已回收 ${count(result.sweptCount)} 个` : `${count(result.sweepableCount)} 个可回收`, `共 ${count(result.blobsTotal)} 个`]
  if (result.keptByGrace > 0) parts.push(`${count(result.keptByGrace)} 个刚用过,先留着`)
  if (result.warningCount > 0) parts.push(`${count(result.warningCount)} 条提醒`)
  return `${parts.join(" · ")} · ${UNAFFECTED}`
}

export function StorageSection() {
  const [usage, { refetch: remeasure }] = createResource(() => storageService.usage().catch(() => undefined))
  const [snapshot, setSnapshot] = createSignal<ExtensionStorageSnapshot>({ state: "not-run", result: null })
  let timer: ReturnType<typeof setTimeout> | undefined
  onCleanup(() => timer && clearTimeout(timer))
  const busy = () => snapshot().state === "checking" || snapshot().state === "collecting"
  const poll = () =>
    void storageService.snapshot().then((value) => {
      setSnapshot(value)
      if (value.state === "checking" || value.state === "collecting") timer = setTimeout(poll, POLL_MS)
    })
  poll()
  const failed: ExtensionStorageResult = { code: "worker-failed", blobsTotal: 0, sweepableCount: 0, sweptCount: 0, keptByGrace: 0, warningCount: 0 }
  const run = (kind: "inspect" | "collect") => {
    setSnapshot({ state: kind === "inspect" ? "checking" : "collecting", result: null })
    void (kind === "inspect" ? storageService.inspect() : storageService.collect()).then(
      (result) => {
        setSnapshot({ state: "ready", result })
        if (kind === "collect") void remeasure()
      },
      () => setSnapshot({ state: "ready", result: failed }),
    )
  }
  const result = () => {
    const value = snapshot()
    return value.state === "ready" ? value.result : undefined
  }
  return (
    <SettingGroup title="本机存储" actions={<Show when={usage()}>{(value) => <span class="cp-num" data-storage-total>{formatBytes(value().total)}</span>}</Show>}>
      <Show when={usage()}>
        {(value) => (
          <div class="cp-storage__usage">
            <StackedMeter
              label="本机存储占用"
              total={value().total}
              segments={value().categories.map((category) => ({ label: CATEGORY[category.id], value: category.bytes }))}
              format={formatBytes}
              legend="columns"
            />
          </div>
        )}
      </Show>
      <SettingRow
        title="可回收的缓存"
        description={<span class="cp-num">{cacheSummary(snapshot())}</span>}
        control={
          <>
            <Button variant="ghost" size="sm" icon="refresh" loading={snapshot().state === "checking"} disabled={busy()} onClick={() => run("inspect")}>
              重新检查
            </Button>
            <Button
              variant="secondary"
              size="sm"
              loading={snapshot().state === "collecting"}
              disabledReason={busy() ? undefined : !result() ? { message: "先检查一次" } : result()!.code !== "ok" || result()!.sweepableCount === 0 ? { message: "没有可回收的缓存" } : undefined}
              disabled={busy()}
              onClick={() => run("collect")}
            >
              立即回收
            </Button>
          </>
        }
      />
    </SettingGroup>
  )
}
