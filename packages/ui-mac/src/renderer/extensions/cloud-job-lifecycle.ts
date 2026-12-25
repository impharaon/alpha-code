// Cloud job lifecycle of CloudFormBox (both the catalog-described form and the legacy pipeline entry, REQ-235,
// baseline §2.4 / R1-7): subscription, terminal handling, the three-way cancel and the dispatch error mapping.
// #1897:落盘不再由界面做 —— 主进程在受理那一刻就把 run 交给 tracker(与原生 `cloud_dispatch` 同一个),这里只读
// tracker 广播的交付态(`cloud-run-state`):`saved` ⇒ 完成并列出本机产物;`failed` ⇒ 「没能存到本机」。

import { onCleanup } from "solid-js"
import { t } from "../i18n"
import type { CloudDispatchResult, CloudJobEnvelope, CloudRunState } from "../../preload/types"
import { PROJECT_HIDDEN_DIR } from "../../../../ext/host/shared/project-hidden-dir"
import { failureCodeFromEvent, failureCopy } from "./cloud-failure-copy"
import type { NetFailureLayer } from "@opencode/schema/codepuppy-net-failure"
import { netFailureCopy } from "../codepuppy-ui/net-failure-copy"

export type CloudJobPhase = "idle" | "dispatching" | "running" | "done" | "failed"
// #400(REQ-109 AC4 桌面半场)取消子状态。"cancelling" 只在拿到服务端可判定结果
// (CloudJobCancelResultV1)之后进入;它是「已受理未终结」,**不是** cancelled —— 终态永远由
// SSE 的 job.cancelled/completed/failed 驱动 finish,本地绝不乐观改写。
export type CloudCancelState = "none" | "requesting" | "cancelling" | "rejected"

export type CloudJobState = {
  phase: CloudJobPhase
  err: string
  errAction: NonNullable<ReturnType<typeof failureCopy>>["action"]
  jobId: string
  step: string
  cancel: CloudCancelState
  savedDir: string
  transparent: boolean
  result: string
  files: string[]
}

// [#918] 云端拒收带分类码(main 的 codepuppy-cloud-jobs 只透传 `code` 槽)。两条会真实发生在
// 用户面前的,给出诚实说明而不是把一个裸码贴在错误行里 —— 前者告诉用户「要的限制强制不了」,
// 后者告诉用户「作业没送出去,因为送出去也是白跑」。其它码只影响显示，保留原始返回值供诊断。
// REQ-235:目录描述的能力与平台注册表不同步时(签名目录比注册表新或旧),平台拒收为
// `unknown_pipeline_kind` / `pipeline_input_invalid` —— 用户能做的只有刷新或更新,照实说。
// `#1572`:`network` 且 main 认得出卡在哪一层(`netLayer`)时说那一层;认不出保持原文案。
export function dispatchError(
  code: string,
  fallback: Parameters<typeof t>[0] = "codepuppy.ext.cloudUnknownSend",
  netLayer?: NetFailureLayer,
): string {
  const failure = failureCopy(code)
  if (failure) return failure.text
  if (code === "no-cloud-endpoint") return t("codepuppy.ext.cloudErrEndpoint")
  if (code === "network") return netLayer ? netFailureCopy(netLayer) : t("codepuppy.ext.cloudErrNetwork")
  if (code === "denied_paths_unenforceable_for_execution_form") return t("codepuppy.ext.cloudErrDeniedPaths")
  if (code === "tools-not-declared") return t("codepuppy.ext.cloudErrToolsUndeclared")
  if (code === "pipeline_input_invalid" || code === "unknown_pipeline_kind") return t("codepuppy.ext.cloudErrRequirementsChanged")
  if (code.startsWith("envelope-too-large:")) return t("codepuppy.ext.cloudEnvelopeLarge")
  if (code.startsWith("secrets-detected:")) return t("codepuppy.ext.cloudSecretsDetected", { fields: code.slice("secrets-detected: ".length).split(" —— ")[0] })
  return t(fallback)
}

/** Must be created inside a component: it registers the subscription cleanup on the owner. */
export function createCloudJobLifecycle(input: {
  state: CloudJobState
  patch: (patch: Partial<CloudJobState>) => void
  pipelineKind: () => string
}) {
  const state = input.state
  const setState = input.patch
  let unlisten: (() => void) | undefined
  let unlistenRun: (() => void) | undefined

  onCleanup(() => {
    unlisten?.()
    unlistenRun?.()
    if (state.jobId) void window.api.cloud.unsubscribe(state.jobId)
  })

  /** 交付落定(主进程 tracker 的 `saved` / `failed`)。 */
  const settleDelivery = async (directory: string, id: string, run: CloudRunState) => {
    if (run.delivery.status === "failed") {
      unlistenRun?.()
      setState({ phase: "failed", err: t("codepuppy.ext.cloudSaveFailed"), errAction: null })
      return
    }
    if (run.delivery.status !== "saved") return
    unlistenRun?.()
    const listed = await window.api.runArtifacts.list(directory, id).catch(() => undefined)
    const savedDir = `${directory.replace(/[\\/]+$/, "")}/${PROJECT_HIDDEN_DIR}/runs/${id}`
    setState({ savedDir, phase: "done", errAction: null })
    if (input.pipelineKind() !== "code-review" && listed?.ok)
      setState({ files: listed.entries.map((entry) => entry.local.savedPath).filter((file) => file.startsWith("artifacts/")) })
  }

  const finish = async (directory: string, id: string, terminal: string, _contract: CloudJobEnvelope, code?: string) => {
    if (input.pipelineKind() !== "code-review" && terminal === "job.completed") {
      const status = await window.api.cloud.status(id)
      if (!("job_id" in status)) {
        setState({ phase: "failed", err: dispatchError(status.error), errAction: failureCopy(status.error)?.action ?? null })
        return
      }
      const result = status.result
      const text = result && typeof result === "object"
        ? ("finalAnswer" in result ? result.finalAnswer : "docs" in result ? result.docs : undefined)
        : result
      setState({ result: typeof text === "string" ? text : "" })
    }
    if (terminal !== "job.completed") {
      const reason = code ?? failureCodeFromEvent({ data: await window.api.cloud.status(id) })
      const failure = failureCopy(reason ?? "")
      setState({ phase: "failed", err: failure?.text ?? t("codepuppy.ext.cloudRunFailed"), errAction: failure?.action ?? null })
      return
    }
    // #1551 AC2:列表 / 下载 / 登记任一失败,任务虽已完成也不报「完成」—— 交付态由 tracker 判,这里只读。
    unlistenRun?.()
    unlistenRun = window.api.cloud.onRunState((run) => {
      if (run.directory === directory && run.runId === id) void settleDelivery(directory, id, run)
    })
    const snapshot = await window.api.cloud.getRunState(directory, id)
    if (snapshot) await settleDelivery(directory, id, snapshot)
    else void window.api.cloud.trackRun(directory, id)
  }

  const beginJob = async (
    directory: string,
    job: CloudDispatchResult,
    contract: CloudJobEnvelope,
    transparent: boolean,
  ) => {
    setState({
      phase: "running",
      jobId: job.job_id,
      step: "queued",
      cancel: "none",
      transparent,
      err: "",
      errAction: null,
      savedDir: "",
      result: "",
      files: [],
    })
    unlisten?.()
    unlisten = window.api.cloud.onEvent((payload) => {
      if (payload.jobId !== job.job_id) return
      const messageType =
        payload.data && typeof payload.data === "object" && "type" in payload.data
          ? payload.data.type
          : undefined
      const name = payload.event === "message" && typeof messageType === "string" ? messageType : payload.event
      if (name && name !== "job.snapshot") setState({ step: name })
      if (["job.completed", "job.failed", "job.cancelled"].includes(name)) {
        void finish(directory, job.job_id, name, contract, failureCodeFromEvent(payload))
      }
    })
    await window.api.cloud.subscribe(job.job_id)
  }

  // #400:取消请求。可判定结果三分:①受理/已在取消途中 → 显示「正在取消」,等 SSE 终态;
  // ②服务端明确拒绝(accepted=false 且不在取消途中,即已终态)→ 行内说明,不改运行显示;
  // ③传输/契约失败 → 行内错误,取消入口保持可用。任何分支都不把本地状态改成 cancelled。
  const cancelJob = async () => {
    if (!state.jobId || state.cancel === "requesting" || state.cancel === "cancelling") return
    setState({ cancel: "requesting", err: "", errAction: null })
    const result = await window.api.cloud.cancel(state.jobId)
    if ("error" in result) {
      setState({ cancel: "none", err: dispatchError(result.error, "codepuppy.ext.cloudUnknownCancel"), errAction: failureCopy(result.error)?.action ?? null })
      return
    }
    if (result.accepted || result.status === "cancelling" || result.status === "cancelled") {
      setState({ cancel: "cancelling" })
      return
    }
    setState({ cancel: "rejected", err: t("codepuppy.ext.cloudCancelRejected") })
  }

  return { beginJob, cancelJob }
}
