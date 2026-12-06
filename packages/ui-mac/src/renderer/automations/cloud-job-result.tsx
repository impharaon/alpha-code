// 云定时任务一次运行的结果(DESIGN-v033-plugins-preview-office §4.9,`#1951`)。云作业的结果按作业 id 落进目标项目的 run 目录
// (codepuppy-cloud-schedules.ts 的 saveCloudRun),所以它是一个 runId = jobId 的运行产物 run,不是一段会话。
// 侧栏两部分:状态一行(cloud.status)与交付清单(与「本次产出」同一份 run 读取,云清单读不到可重试)。
// 「打开」交给始终挂着的窗口登记的打开方式,进对应项目右栏的唯一预览位(ADR-058 决定 1),这里不另建预览面。
import { createResource, For, Show, type JSX } from "solid-js"
import type { CloudJobPublicStatus, CloudJobStatus, CloudResult } from "../../preload/types"
import { Button, DirectoryRow, InlineNotice, mapStatus, Sheet, StatusIndicator, type Status } from "../design-system"
import { artifactTarget, CARD_STATUS, loadRun, openable } from "../features/preview"
import { formatBytes } from "../codepuppy-ui/artifact-workbench/workbench-core"
import { t } from "../i18n"
import { runArtifactOpener } from "./automation-state"

const JOB_STATUS: Record<CloudJobPublicStatus, Status> = {
  queued: "pending",
  running: "running",
  blocked: "warning",
  cancelling: "running",
  completed: "success",
  failed: "error",
  cancelled: "cancelled",
}

export function CloudJobResultSheet(props: {
  open: boolean
  onOpenChange: (open: boolean) => void
  /** 任务的 target.projectDir。 */
  directory: string
  /** 同时是该结果 run 的 runId。 */
  jobId: string
  /** 任务名 + 运行时间。 */
  title: string
}): JSX.Element {
  const key = () => (props.open ? { directory: props.directory, jobId: props.jobId } : undefined)
  const [status] = createResource(key, ({ jobId }) => window.api.cloud.status(jobId).catch((error: unknown) => ({ error: String(error) }) as CloudResult<CloudJobStatus>))
  const [run, { refetch }] = createResource(key, ({ directory, jobId }) => loadRun(directory, jobId))
  const jobStatus = () => {
    const value = status()
    // 读失败是 `{ error }`;读到的状态自带 schema_version(状态本身也有一个可空的 error 字段,不能拿它来分辨)。
    return value && "schema_version" in value ? value.status : undefined
  }
  const open = (card: Parameters<typeof artifactTarget>[1]) => {
    const target = artifactTarget(props.jobId, card)
    runArtifactOpener()?.({ directory: props.directory, target })
  }
  return (
    <Sheet open={props.open} onOpenChange={props.onOpenChange} title={props.title}>
      <div class="codepuppy-auto-result" data-cloud-job-result={props.jobId}>
        <p class="codepuppy-auto-result-title">{props.title}</p>
        <div data-cloud-job-status="">
          <Show when={!status.loading}>
            <Show when={jobStatus()} fallback={<InlineNotice tone="warning">{t("codepuppy.auto.resultStatusUnavailable")}</InlineNotice>}>
              {(value) => <StatusIndicator status={mapStatus(value(), JOB_STATUS)} variant="pill" />}
            </Show>
          </Show>
        </div>
        <h4 class="codepuppy-auto-result-h">{t("codepuppy.auto.resultDeliverables")}</h4>
        <Show when={run()}>
          {(group) => (
            <>
              <Show when={group().failure ?? group().cloudFailure}>
                <InlineNotice
                  tone="warning"
                  actions={
                    <Button size="xs" variant="ghost" onClick={() => void refetch()}>
                      {t("codepuppy.ext.retry")}
                    </Button>
                  }
                >
                  {t("codepuppy.auto.resultListFailed")}
                </InlineNotice>
              </Show>
              <Show when={group().cards.length === 0 && !group().failure && !group().cloudFailure}>
                <p class="codepuppy-auto-result-empty">{t("codepuppy.auto.resultEmpty")}</p>
              </Show>
              <div role="list" aria-label={t("codepuppy.auto.resultDeliverables")}>
                <For each={group().cards}>
                  {(card) => (
                    <div data-run-deliverable={card.key}>
                      <DirectoryRow
                        name={card.name}
                        description={card.bytes !== null ? formatBytes(card.bytes) : undefined}
                        badge={<StatusIndicator status={CARD_STATUS[card.state].status} label={CARD_STATUS[card.state].label} variant="pill" />}
                        action={
                          <>
                            <Show when={openable(card)}>
                              <Button size="xs" variant="ghost" onClick={() => open(card)}>
                                {t("codepuppy.auto.resultOpen")}
                              </Button>
                            </Show>
                            <Show when={card.savedPath && card.descriptor}>
                              <Button size="xs" variant="ghost" onClick={() => void window.api.runArtifacts.openExternal(props.directory, props.jobId, card.descriptor!.id)}>
                                {t("codepuppy.auto.resultOpenExternal")}
                              </Button>
                            </Show>
                          </>
                        }
                      />
                    </div>
                  )}
                </For>
              </div>
            </>
          )}
        </Show>
      </div>
    </Sheet>
  )
}
