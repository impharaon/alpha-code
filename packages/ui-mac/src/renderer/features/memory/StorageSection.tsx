// 本机存储里的可回收缓存(样张 #settings-memory-storage「可回收的缓存」):重新检查、立即回收,宽限期与提醒数字直接给出。
// 已安装的扩展不受影响(回收只动没有任何安装引用、且过了宽限期的缓存)。
import { Show, createSignal, onCleanup } from "solid-js"
import { Button, InlineNotice, KeyValueCard, SettingGroup, StatusIndicator, type Status } from "../../design-system"
import { storageService, type ExtensionStorageResult, type ExtensionStorageSnapshot } from "../../services/storage"

const POLL_MS = 200
const CODE: Record<ExtensionStorageResult["code"], { status: Status; text: string }> = {
  ok: { status: "success", text: "正常" },
  busy: { status: "warning", text: "扩展正在安装或更新,稍后再试" },
  "fail-closed": { status: "warning", text: "检查到异常,这次没有回收任何内容" },
  "worker-failed": { status: "error", text: "检查没有完成" },
}

export function StorageSection() {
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
  const run = (kind: "inspect" | "collect") => {
    setSnapshot({ state: kind === "inspect" ? "checking" : "collecting", result: null })
    void (kind === "inspect" ? storageService.inspect() : storageService.collect()).then(
      (result) => setSnapshot({ state: "ready", result }),
      () => setSnapshot({ state: "ready", result: { code: "worker-failed", blobsTotal: 0, sweepableCount: 0, sweptCount: 0, keptByGrace: 0, warningCount: 0 } }),
    )
  }
  const result = () => {
    const value = snapshot()
    return value.state === "ready" ? value.result : undefined
  }
  return (
    <SettingGroup
      title="可回收的缓存"
      actions={
        <>
          <Button variant="ghost" size="sm" loading={snapshot().state === "checking"} disabled={busy()} onClick={() => run("inspect")}>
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
    >
      <Show when={result()} fallback={<InlineNotice tone="neutral">{busy() ? "正在检查…" : "还没检查过;已安装的扩展不受影响"}</InlineNotice>}>
        {(value) => (
          <>
            <StatusIndicator status={CODE[value().code].status} label={CODE[value().code].text} variant="pill" />
            <KeyValueCard
              columns={5}
              items={[
                { label: "缓存项目", value: <span class="cp-num">{value().blobsTotal.toLocaleString("zh-CN")}</span> },
                { label: "可安全回收", value: <span class="cp-num">{value().sweepableCount.toLocaleString("zh-CN")}</span> },
                { label: "已回收", value: <span class="cp-num">{value().sweptCount.toLocaleString("zh-CN")}</span> },
                { label: "宽限期内保留", value: <span class="cp-num">{value().keptByGrace.toLocaleString("zh-CN")}</span> },
                { label: "提醒", value: <span class="cp-num">{value().warningCount.toLocaleString("zh-CN")}</span> },
              ]}
            />
          </>
        )}
      </Show>
    </SettingGroup>
  )
}
