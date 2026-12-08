// #2000(样张 #hub-stage-enabled 的「调用记录」页):时间 · 工具 · 结果 · 用时,最新的在上;读法在 connector-calls.ts。
import { createResource, createSignal, Match, Switch } from "solid-js"
import type { EngineApi } from "../../shared/engine-types"
import { Button, DataTable, EmptyState, InlineNotice, Skeleton, StatusIndicator } from "../design-system"
import { t } from "../i18n"
import { callDuration, callTime, CONNECTOR_CALL_BATCH, readConnectorCalls, type ConnectorCall } from "./connector-calls"

const RESULT = { success: "success", error: "error", running: "running" } as const
const resultWord = (result: ConnectorCall["result"]) =>
  result === "success" ? t("codepuppy.ext.callSucceeded") : result === "error" ? t("codepuppy.ext.callFailed") : t("codepuppy.ext.callRunning")

export function ConnectorCallLog(props: { engine: () => EngineApi | undefined; origins: readonly string[]; active: boolean }) {
  const [limit, setLimit] = createSignal(CONNECTOR_CALL_BATCH)
  const [attempt, setAttempt] = createSignal(0)
  const [log] = createResource(
    () => {
      const api = props.active ? props.engine() : undefined
      return api ? { api, origins: props.origins, limit: limit(), attempt: attempt() } : undefined
    },
    // 读不出来不抛:失败也是一个值,页面说原因并给「重试」。
    (input) => readConnectorCalls(input.api, new Set(input.origins), input.limit).catch(() => undefined),
  )
  const result = () => (log.loading && !log.latest ? undefined : log.latest)
  const failed = () => props.active && (!props.engine() || (log.state === "ready" && log.latest === undefined))
  const rows = () => (result()?.calls ?? []).map((call) => ({ key: call.id, at: call.at, tool: call.tool, result: call.result, ms: call.ms ?? null }))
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
