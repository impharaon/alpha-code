// #2000(样张 #hub-stage-enabled 的「调用记录」页):时间 · 工具 · 结果 · 用时,最新的在上;读法在 connector-calls.ts。
import { createEffect, createMemo, createResource, createSignal, Match, onCleanup, Switch } from "solid-js"
import type { EngineApi } from "../../shared/engine-types"
import { Button, DataTable, EmptyState, InlineNotice, Skeleton, StatusIndicator } from "../design-system"
import { t } from "../i18n"
import { callDuration, callTime, CONNECTOR_CALL_BATCH, connectorCallReader, type ConnectorCall } from "./connector-calls"

const RESULT = { success: "success", error: "error", running: "running" } as const
const resultWord = (result: ConnectorCall["result"]) =>
  result === "success" ? t("codepuppy.ext.callSucceeded") : result === "error" ? t("codepuppy.ext.callFailed") : t("codepuppy.ext.callRunning")

export function ConnectorCallLog(props: {
  engine: () => EngineApi | undefined
  /** 装在哪个目录(详情页所在的项目);只读这个目录里的对话。 */
  directory?: string
  origins: readonly string[]
  active: boolean
  /** 工具的显示名(服务端给了 title 就用它);不给 = 原名。 */
  toolName?: (origin: string, name: string) => string
}) {
  const [limit, setLimit] = createSignal(CONNECTOR_CALL_BATCH)
  const [attempt, setAttempt] = createSignal(0)
  // 每次进这一页(或点「重试」)换一个读取器,从最新的读起;「显示更多」用同一个,接着往前读。
  const reader = createMemo(() => {
    attempt()
    const api = props.active ? props.engine() : undefined
    return api ? connectorCallReader(api, { directory: props.directory, origins: new Set(props.origins) }) : undefined
  })
  // 离开这一页、关掉详情 ⇒ 正在读的那一次立刻停。
  let reading: AbortController | undefined
  const stop = () => {
    reading?.abort()
    reading = undefined
  }
  onCleanup(stop)
  createEffect(() => {
    if (!props.active) stop()
  })
  const [log] = createResource(
    () => {
      const current = reader()
      return current ? { reader: current, limit: limit() } : undefined
    },
    // 读不出来不抛:失败也是一个值,页面说原因并给「重试」。
    async (input) => {
      stop()
      const own = (reading = new AbortController())
      try {
        const read = await input.reader.read({ newest: input.limit }, own.signal)
        return { calls: read.calls.slice(0, input.limit), more: read.calls.length > input.limit || !read.complete }
      } catch {
        return undefined
      } finally {
        if (reading === own) reading = undefined
      }
    },
  )
  const result = () => (log.loading && !log.latest ? undefined : log.latest)
  const failed = () => props.active && (!props.engine() || (log.state === "ready" && log.latest === undefined))
  const rows = () => (result()?.calls ?? []).map((call) => ({ key: call.id, at: call.at, tool: props.toolName?.(call.origin, call.tool) ?? call.tool, result: call.result, ms: call.ms ?? null }))
  return (
    <div data-detail-tab="calls">
      <Switch>
        <Match when={failed()}>
          <InlineNotice tone="error" actions={<Button size="xs" variant="secondary" data-calls-retry onClick={() => setAttempt((value) => value + 1)}>{t("codepuppy.common.retry")}</Button>}>
            {t("codepuppy.ext.callsUnreadable")}
          </InlineNotice>
        </Match>
        <Match when={!result()}>
          <Skeleton lines={3} />
        </Match>
        <Match when={rows().length === 0}>
          <EmptyState icon="clock" title={t("codepuppy.ext.callsEmpty")} />
        </Match>
        <Match when={rows().length > 0}>
          <DataTable
            label={t("codepuppy.ext.calls")}
            dense
            rows={rows()}
            rowKey={(row) => row.key}
            columns={[
              { key: "at", label: t("codepuppy.ext.callColumnTime"), render: (row) => <span class="num" data-call-time>{callTime(row.at)}</span> },
              { key: "tool", label: t("codepuppy.ext.callColumnTool"), render: (row) => <span data-call-tool>{row.tool}</span> },
              {
                key: "result",
                label: t("codepuppy.ext.callColumnResult"),
                render: (row) => (
                  <span data-call-result>
                    <StatusIndicator status={RESULT[row.result as ConnectorCall["result"]]} label={resultWord(row.result as ConnectorCall["result"])} />
                  </span>
                ),
              },
              { key: "ms", label: t("codepuppy.ext.callColumnDuration"), align: "right", render: (row) => <span data-call-duration>{callDuration(row.ms ?? undefined)}</span> },
            ]}
            footer={
              <>
                <span>{t("codepuppy.ext.callsRecent", { count: rows().length })}</span>
                {result()?.more ? (
                  <span class="acts">
                    <Button size="xs" variant="ghost" data-calls-more loading={log.loading} onClick={() => setLimit((value) => value + CONNECTOR_CALL_BATCH)}>
                      {t("codepuppy.ext.callsMore")}
                    </Button>
                  </span>
                ) : null}
              </>
            }
          />
        </Match>
      </Switch>
    </div>
  )
}
