// 定制中心的云能力表单(#1897 起唯一一个:原 CloudDispatchBox 并入,DESIGN §4 v1 已定)。两种条目:
//   · REQ-235 C1:签名目录里的 `cloud@1` 描述(带 `fields`)—— 按描述画表单,组 input,走既有 `cloud-dispatch` IPC;
//   · 旧式管线条目(无 `fields`):code-review 的 diff / 显式文件上传(main 持有选择、读取与同意),其余一个文本框。
// 派发带上结果目录,受理即由主进程跟踪到产物落盘;界面只读交付态(cloud-job-lifecycle.ts)。
// 表单形状只来自 main 解码过的安全视图(`CatalogPackageViewV1.cloud`);label / help / upstreamData
// 只作文本节点(I4);fixed 不渲染、不可改,派发时从签名载荷并入(I5)。任务生命周期(订阅、终态、
// 落盘、取消)与 legacy 云条目共用 cloud-job-lifecycle.ts。客户端门控只是体验,不是安全边界 ——
// 服务端按同一张注册表再判一次(I1)。

import { For, onCleanup, Show } from "solid-js"
import { createStore } from "solid-js/store"
import { t } from "../i18n"
import { CopyButton } from "../codepuppy-ui/CopyButton"
import { pushToast } from "../codepuppy-ui/Toast"
import type { CloudJobEnvelope, CloudUploadResult, UploadPreview } from "../../preload/types"
import type { CloudPipelineSpec } from "./catalog-types"
import { UploadConsentDialog } from "./upload-consent-dialog"
import type { CloudBehaviorV1, CloudFieldV1 } from "@codepuppy/kernel"
import { failureCopy } from "./cloud-failure-copy"
import { createCloudJobLifecycle, dispatchError, type CloudJobState } from "./cloud-job-lifecycle"
import { CloudPreflightArea, createCloudPreflight } from "./cloud-preflight"
import { markAccountSummaryStale } from "../account-summary"
import { Button, Textarea } from "../design-system"

/** §4.6 / R9:契约字段的载荷键 —— 去掉 `input.` 前缀(官方样例 `input.code` → `code`),没有前缀的照原样用。 */
const payloadKey = (field: string) => (field.startsWith("input.") ? field.slice("input.".length) : field)
/** 载荷键的中文说法;字典里没有的键,标签就是键名本身(客户端不按字段名猜控件)。 */
const FIELD_LABEL_KEYS = {
  question: "codepuppy.ext.cloudQuestion",
  code: "codepuppy.ext.cloudCode",
  topic: "codepuppy.ext.cloudTopic",
  type: "codepuppy.ext.cloudDocType",
} as const
const fieldLabel = (key: string) => (key in FIELD_LABEL_KEYS ? t(FIELD_LABEL_KEYS[key as keyof typeof FIELD_LABEL_KEYS]) : key)


/** 定制中心云条目的唯一表单入口:有 `cloud`(cloud@1 描述)画描述表单,有 `spec` 画旧式管线条目。 */
export function CloudFormBox(
  props: ({ cloud: CloudBehaviorV1; spec?: undefined; entryId?: undefined } | { spec: CloudPipelineSpec; entryId?: string; cloud?: undefined }) & {
    ready: boolean
    recovering?: boolean
  },
) {
  return (
    <Show when={props.cloud} fallback={<PipelineEntryForm entryId={props.entryId} spec={props.spec!} ready={props.ready} recovering={props.recovering} />}>
      {(cloud) => <DescribedForm cloud={cloud()} ready={props.ready} recovering={props.recovering} />}
    </Show>
  )
}

function DescribedForm(props: { cloud: CloudBehaviorV1; ready: boolean; recovering?: boolean }) {
  const [state, setState] = createStore<CloudJobState & { values: Record<string, string> }>({
    phase: "idle",
    err: "",
    errAction: null,
    jobId: "",
    step: "",
    cancel: "none",
    savedDir: "",
    transparent: false,
    result: "",
    files: [],
    values: Object.fromEntries(
      props.cloud.fields.map((field) => [field.name, field.control === "select" ? (field.default ?? "") : ""]),
    ),
  })
  const lifecycle = createCloudJobLifecycle({
    state,
    patch: (patch) => setState(patch),
    pipelineKind: () => props.cloud.pipelineKind,
  })
  const busy = () => state.phase === "dispatching" || state.phase === "running"
  // #1686:提交前预检(只作提示,不参与下面的 disabled 判据)。
  const preflight = createCloudPreflight({ task: () => props.cloud.pipelineKind, ready: () => props.ready })
  // 文本按服务端口径 trim 后计(注册表 minChars 是 trim 后的长度);select 原样。
  const valueOf = (field: CloudFieldV1) =>
    field.control === "select" ? (state.values[field.name] ?? "") : (state.values[field.name] ?? "").trim()
  const satisfied = (field: CloudFieldV1) => {
    const value = valueOf(field)
    if (!value) return !field.required
    if (field.control === "select") return field.options.some((option) => option.value === value)
    return value.length >= (field.minChars ?? 0) && value.length <= field.maxChars
  }

  const run = async () => {
    // 键集恰是 fixed ∪ fields 的 name;没填的可选字段不发(空串会撞注册表的长度/枚举约束)。
    const input = {
      ...Object.fromEntries(props.cloud.fixed.map((entry) => [entry.name, entry.value])),
      ...Object.fromEntries(
        props.cloud.fields.flatMap((field) => {
          const value = valueOf(field)
          return value ? [[field.name, value]] : []
        }),
      ),
    }
    setState({ phase: "dispatching", err: "", errAction: null, savedDir: "", result: "", files: [] })
    preflight.releaseVerdict()
    const picked = await window.api.openDirectoryPicker({ title: t("codepuppy.ext.cloudPickResults") })
    const directory = Array.isArray(picked) ? picked[0] : picked
    if (!directory) {
      setState({ phase: "idle" })
      return
    }
    // 不带 budget:信封里可选,服务端缺省并按策略 clamp。
    const envelope: CloudJobEnvelope = {
      autonomy: "pipeline",
      kind: props.cloud.pipelineKind,
      input,
      constraints: { network: "restricted" },
    }
    const result = await window.api.cloud.dispatch(envelope, directory)
    preflight.refresh()
    if ("error" in result) {
      // R1 M4:派发的拒绝原句是这一刻的结论,预检结论让位,直到改输入或再次提交。
      preflight.suppressVerdict()
      setState({ phase: "failed", err: dispatchError(result.error, undefined, result.netLayer), errAction: failureCopy(result.error)?.action ?? null })
      return
    }
    await lifecycle.beginJob(directory, result, envelope, false)
  }

  return (
    <div class="codepuppy-ext-dsub" data-cloud-form={props.cloud.pipelineKind}>
      <div class="codepuppy-ext-dsub-t">{t("codepuppy.ext.cloudDispatchTitle")}</div>
      <p class="codepuppy-ext-dnote">{t("codepuppy.ext.cloudInputHint")}</p>
      <div class="codepuppy-ext-dsub">
        <div class="codepuppy-ext-dsub-t">{t("codepuppy.ext.cloudUpstream")}</div>
        <ul class="codepuppy-ext-dlist" data-cloud-upstream="">
          <For each={props.cloud.upstreamData}>{(line) => <li>{line}</li>}</For>
        </ul>
      </div>
      <Show when={preflight.showsLegacyHold()}>
        <p class="codepuppy-ext-dnote" data-cloud-hold="">
          {t("codepuppy.ext.cloudHold", { usd: props.cloud.holdUsd.toFixed(2) })}
        </p>
      </Show>
      <div class="codepuppy-ext-cloudrun">
        <For each={props.cloud.fields}>
          {(field) => (
            <label style={{ width: "100%" }} data-cloud-field={field.name}>
              <span data-cloud-field-label="">
                {field.label}
                {field.required ? " *" : ""}
              </span>
              <Show when={field.help}>{(help) => <span class="codepuppy-ext-meta" data-cloud-field-help="">{help()}</span>}</Show>
              {field.control === "select" ? (
                <select
                  aria-label={field.label}
                  disabled={!props.ready || busy()}
                  onChange={(event) => {
                    setState("values", field.name, event.currentTarget.value)
                    preflight.releaseVerdict()
                  }}
                >
                  {/* 没有预选项时留一个空选项:必填 ⇒ 用户必须自己选;可选 ⇒ 空 = 不发这个键。 */}
                  <Show when={!field.default}>
                    <option value="" selected={!state.values[field.name]} />
                  </Show>
                  <For each={field.options}>
                    {(option) => (
                      <option value={option.value} selected={state.values[field.name] === option.value}>
                        {option.label}
                      </option>
                    )}
                  </For>
                </select>
              ) : field.control === "textarea" ? (
                <textarea
                  class="codepuppy-ext-ddoc"
                  style={{ width: "100%" }}
                  rows={6}
                  aria-label={field.label}
                  maxlength={field.maxChars}
                  value={state.values[field.name] ?? ""}
                  disabled={!props.ready || busy()}
                  onInput={(event) => {
                    setState("values", field.name, event.currentTarget.value)
                    preflight.releaseVerdict()
                  }}
                />
              ) : (
                <input
                  type="text"
                  style={{ width: "100%" }}
                  aria-label={field.label}
                  maxlength={field.maxChars}
                  value={state.values[field.name] ?? ""}
                  disabled={!props.ready || busy()}
                  onInput={(event) => {
                    setState("values", field.name, event.currentTarget.value)
                    preflight.releaseVerdict()
                  }}
                />
              )}
            </label>
          )}
        </For>
        <CloudPreflightArea preflight={preflight} busy={busy()} />
        {/* #1686 定案 B:主按钮视觉上在按钮行最右(CSS order),DOM 与键盘顺序仍是主按钮在前(R1 m5)。 */}
        <button
          class="codepuppy-ext-add"
          data-variant="primary"
          data-cloud-form-submit=""
          disabled={!props.ready || busy() || !props.cloud.fields.every(satisfied)}
          onClick={() => void run()}
        >
          {t(state.phase === "dispatching" ? "codepuppy.ext.cloudDispatching" : state.phase === "running" ? "codepuppy.ext.cloudRunning" : "codepuppy.ext.cloudStart")}
        </button>
        <Show when={!props.ready}>
          <span class="codepuppy-ext-meta">
            {props.recovering ? t("codepuppy.ext.cloudRecoveringNote") : t("codepuppy.ext.cloudNeedPlatformNote")}
          </span>
        </Show>
        <Show when={state.phase === "running"}>
          <span class="codepuppy-ext-meta" data-live="">{t(state.step === "queued" ? "codepuppy.ext.cloudQueued" : state.step === "job.completed" ? "codepuppy.ext.cloudCompleted" : state.step === "job.failed" ? "codepuppy.ext.cloudFailed" : state.step === "job.cancelled" ? "codepuppy.ext.cloudCancelled" : "codepuppy.ext.cloudProgress")}</span>
        </Show>
        <Show when={state.phase === "running" && state.cancel !== "cancelling"}>
          <button
            class="codepuppy-ext-add"
            data-cancel-job=""
            disabled={state.cancel === "requesting"}
            onClick={() => void lifecycle.cancelJob()}
          >
            {t("codepuppy.ext.cloudCancel")}
          </button>
        </Show>
        <Show when={state.phase === "running" && state.cancel === "cancelling"}>
          <span class="codepuppy-ext-meta" data-live="" data-cancelling="">{t("codepuppy.ext.cloudCancelling")}</span>
        </Show>
      </div>
      <Show when={state.phase === "done"}>
        <p class="codepuppy-ext-dnote" data-ok="">
          ✓ {t("codepuppy.ext.cloudDone")} · <code class="codepuppy-ext-dcode">{state.savedDir}</code>
        </p>
      </Show>
      <Show when={state.result}>
        <pre class="codepuppy-ext-ddoc" data-cloud-result="">{state.result}</pre>
        <CopyButton label={t("codepuppy.wb.copy")} text={() => state.result} dataAttr="data-copy-cloud-result" />
      </Show>
      <For each={state.files}>
        {(file) => <button class="codepuppy-ext-add" data-cloud-file="" onClick={() => void window.api.openPath(`${state.savedDir}/${file}`)}>{file}</button>}
      </For>
      <Show when={state.err}>
        <p class="codepuppy-ext-card-err">{state.err}</p>
        <Show when={state.errAction}>
          {(action) => (
            <button class="codepuppy-ext-add" data-cloud-error-action="" onClick={() => {
              const target = action()
              if (target === "login") {
                void window.api.auth.start()
                return
              }
              markAccountSummaryStale() // #1739
              void window.api.cloud.openBillingPage(target)
            }}>
              {t(action() === "login" ? "codepuppy.ext.cloudGoLogin" : action() === "recharge" ? "codepuppy.ext.cloudGoRecharge" : "codepuppy.ext.cloudOpenOverflow")}
            </button>
          )}
        </Show>
      </Show>
      <Show when={state.phase === "failed" && state.savedDir}>
        <p class="codepuppy-ext-dnote">
          {t("codepuppy.ext.cloudSaved")} <code class="codepuppy-ext-dcode">{state.savedDir}</code>
        </p>
      </Show>
    </div>
  )
}

type ConsentState = { requestId: string; preview: UploadPreview }

function uploadError(code: Extract<CloudUploadResult, { status: "failed" }>["error"]) {
  if (code === "not-authenticated") return t("codepuppy.ext.cloudErrAuth")
  if (code === "upload-file-limit") return t("codepuppy.cloud.consent.errFileLimit")
  if (code === "upload-size-limit") return t("codepuppy.cloud.consent.errSizeLimit")
  if (code === "upload-control-limit") return t("codepuppy.cloud.consent.errControlLimit")
  if (code === "upload-not-text") return t("codepuppy.cloud.consent.errText")
  if (code === "upload-consent-issuance-failed" || code === "upload-consent-invalid") {
    return t("codepuppy.cloud.consent.errToken")
  }
  // [#940] 本地准入面的其余码 = 范围问题。判据是**结构**的,不手抄名单:本地准入码全是
  // `upload-` 前缀 kebab(UploadErrorCode,codepuppy-upload-manifest.ts),而平台分类码的文法
  // /^[a-z][a-z0-9_]{2,63}$/(platform-error-code.ts)不含连字符 —— 两个域在这个前缀上
  // 不相交,新增本地准入码自动落回这里,不会静默漏出一份手抄清单。
  if (code.startsWith("upload-")) return t("codepuppy.cloud.consent.errScope")
  // 派发腿不再坍缩成 "upload-dispatch-failed":到这里的是平台分类码(upload_reserved_input …)
  // 或 unauthorized / network / http-<status> 回退,与 dispatch 面同一呈现纪律 ——
  // 已知码说明原因，未知结果提示先核对任务状态。
  return dispatchError(code, "codepuppy.ext.cloudUnknownUpload")
}

/** 旧式管线条目(签名目录里没有 `fields` 的云条目):code-review 走 diff / 显式文件上传;其余的文本字段
 *  全部由 `inputContract` 生成(§4.6 / R9),office-report 的格式由目录身份决定、不渲染成输入框。
 *  `#624`:`ready` 是**放行**判据(恢复中为 false);`recovering` 只改那句「为什么不能点」——
 *  恢复中说「需登录」是假话,用户已经登录了。 */
function PipelineEntryForm(props: { entryId?: string; spec: CloudPipelineSpec; ready: boolean; recovering?: boolean }) {
  const [state, setState] = createStore<CloudJobState & {
    diffSource: "worktree" | "last-commit" | null
    consent: ConsentState | null
    consentBusy: boolean
    values: Record<string, string>
  }>({
    phase: "idle",
    err: "",
    errAction: null,
    jobId: "",
    step: "",
    cancel: "none",
    diffSource: null,
    savedDir: "",
    transparent: false,
    consent: null,
    consentBusy: false,
    values: {},
    result: "",
    files: [],
  })
  let triggerButton: HTMLButtonElement | undefined
  const lifecycle = createCloudJobLifecycle({
    state,
    patch: (patch) => setState(patch),
    pipelineKind: () => props.spec.pipelineKind,
  })
  const beginJob = lifecycle.beginJob
  const cancelJob = lifecycle.cancelJob
  // #1686:提交前预检(只作提示,不参与任何 disabled 判据)。
  const preflight = createCloudPreflight({ task: () => props.spec.pipelineKind, ready: () => props.ready })

  onCleanup(() => {
    if (state.consent) void window.api.cloud.cancelUpload(state.consent.requestId)
  })

  const consumeUpload = async (result: CloudUploadResult) => {
    // 派发请求已返回(受理或拒绝);取消与待确认还没有派发。
    if (result.status !== "cancelled" && result.status !== "consent-required") preflight.refresh()
    if (result.status === "cancelled") {
      setState({ phase: "idle", consent: null, consentBusy: false })
      return
    }
    if (result.status === "failed") {
      preflight.suppressVerdict() // R1 M4:派发/上传的拒绝原句是这一刻的结论
      setState({ phase: "failed", err: uploadError(result.error), errAction: failureCopy(result.error)?.action ?? null, consent: null, consentBusy: false })
      return
    }
    if (result.status === "consent-required") {
      setState({ phase: "idle", consent: result, consentBusy: false })
      return
    }
    pushToast({ kind: "success", title: t("codepuppy.cloud.consent.toastSent") })
    // beginJob 曾在同一次 setState 里清掉 consent;它住进共享生命周期后,这两格归本组件自己清。
    setState({ consent: null, consentBusy: false })
    await beginJob(
      result.directory,
      result.job,
      { autonomy: "pipeline", kind: "code-review", input: {} },
      result.privacy === "clear",
    )
  }

  const runUpload = async () => {
    preflight.releaseVerdict()
    setState({ phase: "dispatching", err: "", errAction: null, savedDir: "", diffSource: null, transparent: false })
    await consumeUpload(await window.api.cloud.upload({ kind: "code-review" }))
  }

  const confirmUpload = async () => {
    if (!state.consent || state.consentBusy) return
    const requestId = state.consent.requestId
    setState("consentBusy", true)
    await consumeUpload(await window.api.cloud.confirmUpload(requestId))
  }

  const cancelUpload = () => {
    if (!state.consent || state.consentBusy) return
    const requestId = state.consent.requestId
    setState({ consent: null, consentBusy: false, phase: "idle" })
    void window.api.cloud.cancelUpload(requestId)
  }

  const runLegacyDiff = async () => {
    preflight.releaseVerdict()
    setState({ err: "", errAction: null, savedDir: "", diffSource: null, transparent: false })
    const picked = await window.api.openDirectoryPicker({ title: t("codepuppy.ext.cloudPickProject") })
    const directory = Array.isArray(picked) ? picked[0] : picked
    if (!directory) return
    setState("phase", "dispatching")
    const diff = await window.api.cloud.gitDiff(directory)
    if (!diff.ok) {
      setState({ err: diff.reason === "no-diff" ? t("codepuppy.ext.cloudNoDiff") : t("codepuppy.ext.cloudDiffReadFailed"), phase: "failed" })
      return
    }
    setState("diffSource", diff.source)
    const envelope: CloudJobEnvelope = {
      autonomy: "pipeline",
      kind: props.spec.pipelineKind,
      input: { diff: diff.diff },
      budget: props.spec.budgetDefaults,
      constraints: { network: "restricted" },
    }
    const result = await window.api.cloud.dispatch(envelope, directory)
    preflight.refresh()
    if ("error" in result) {
      preflight.suppressVerdict() // R1 M4
      setState({ err: dispatchError(result.error, undefined, result.netLayer), errAction: failureCopy(result.error)?.action ?? null, phase: "failed" })
      return
    }
    await beginJob(directory, result, envelope, false)
  }

  // Office uses three catalog identities, each with an explicit server format.
  const format = () => props.entryId === "cloud:word" ? "docx"
    : props.entryId === "cloud:excel" ? "xlsx"
    : props.entryId === "cloud:powerpoint" ? "pptx" : undefined
  const textFields = () =>
    props.spec.pipelineKind === "code-review"
      ? []
      : props.spec.inputContract
          .map((item) => ({ key: payloadKey(item.field), description: item.description, required: item.required === true }))
          .filter((item) => !(props.spec.pipelineKind === "office-report" && item.key === "format"))
  const valueOf = (key: string) => (state.values[key] ?? "").trim()
  const missing = () => textFields().find((field) => field.required && !valueOf(field.key))
  const runInput = async () => {
    // 可选字段留空就不出现在载荷里,平台用自己的默认值。
    const filled = Object.fromEntries(textFields().flatMap((field) => (valueOf(field.key) ? [[field.key, valueOf(field.key)]] : [])))
    const input = props.spec.pipelineKind === "office-report" ? { ...filled, format: format() } : filled
    setState({ phase: "dispatching", err: "", errAction: null, savedDir: "", result: "", files: [] })
    preflight.releaseVerdict()
    const picked = await window.api.openDirectoryPicker({ title: t("codepuppy.ext.cloudPickResults") })
    const directory = Array.isArray(picked) ? picked[0] : picked
    if (!directory) {
      setState("phase", "idle")
      return
    }
    const envelope: CloudJobEnvelope = {
      autonomy: "pipeline",
      kind: props.spec.pipelineKind,
      input,
      budget: props.spec.budgetDefaults,
      constraints: { network: "restricted" },
    }
    const result = await window.api.cloud.dispatch(envelope, directory)
    preflight.refresh()
    if ("error" in result) {
      preflight.suppressVerdict() // R1 M4
      setState({ phase: "failed", err: dispatchError(result.error, undefined, result.netLayer), errAction: failureCopy(result.error)?.action ?? null })
      return
    }
    await beginJob(directory, result, envelope, false)
  }

  const busy = () => state.phase === "dispatching" || state.phase === "running"

  return (
    <div class="codepuppy-ext-dsub">
      <div class="codepuppy-ext-dsub-t">{t("codepuppy.ext.cloudDispatchTitle")}</div>
      <p class="codepuppy-ext-dnote">{t(props.spec.pipelineKind === "code-review" ? "codepuppy.cloud.consent.uploadHint" : "codepuppy.ext.cloudInputHint")}</p>
      {/* 代码审查没有输入框:预检两块放在按钮行之前(批准稿 legacyBox);输入框分支放在输入框之后、按钮行之内。 */}
      <Show when={props.spec.pipelineKind === "code-review"}>
        <CloudPreflightArea preflight={preflight} busy={busy()} />
      </Show>
      <div class="codepuppy-ext-cloudrun">
        {/* #1686 定案 B:主按钮视觉上在按钮行最右、代码审查的「发送 Git 代码改动」紧挨在它左边(CSS order);
            DOM 与键盘顺序保持原样 —— 主按钮在前(R1 m5)。 */}
        <Show when={props.spec.pipelineKind === "code-review"}>
          <button
            ref={(element) => (triggerButton = element)}
            class="codepuppy-ext-add"
            data-variant="primary"
            disabled={!props.ready || busy()}
            onClick={() => void runUpload()}
          >
            {state.phase === "dispatching"
              ? t("codepuppy.ext.cloudDispatching")
              : state.phase === "running"
                ? t("codepuppy.ext.cloudRunning")
                : t("codepuppy.cloud.consent.uploadPick")}
          </button>
          <button class="codepuppy-ext-add" data-cloud-secondary="" disabled={!props.ready || busy()} onClick={() => void runLegacyDiff()}>
            {t("codepuppy.cloud.consent.legacyDiff")}
          </button>
        </Show>
        <Show when={props.spec.pipelineKind !== "code-review"}>
          <For each={textFields()}>
            {(field) => (
              // 每次输入都解除预检结论(与原来的原生输入框同一时机;值没变的输入事件也算)。
              <div data-cloud-text-field={field.key} style={{ width: "100%" }} onInput={() => preflight.releaseVerdict()}>
                <Textarea
                  label={fieldLabel(field.key)}
                  description={field.description}
                  required={field.required}
                  rows={field.required ? 6 : 2}
                  value={state.values[field.key] ?? ""}
                  disabled={!props.ready || busy()}
                  onChange={(value) => setState("values", field.key, value)}
                />
              </div>
            )}
          </For>
          <CloudPreflightArea preflight={preflight} busy={busy()} />
          <Button variant="primary" data-variant="primary" data-cloud-input=""
            disabled={!props.ready || busy() || (props.spec.pipelineKind === "office-report" && !format())}
            disabledReason={props.ready && !busy() && missing() ? { message: t("codepuppy.ext.cloudFieldRequired", { name: fieldLabel(missing()!.key) }) } : undefined}
            onClick={() => void runInput()}>
            {t(state.phase === "dispatching" ? "codepuppy.ext.cloudDispatching" : state.phase === "running" ? "codepuppy.ext.cloudRunning" : "codepuppy.ext.cloudStart")}
          </Button>
        </Show>
        <Show when={!props.ready}>
          <span class="codepuppy-ext-meta">
            {props.recovering ? t("codepuppy.ext.cloudRecoveringNote") : t("codepuppy.ext.cloudNeedPlatformNote")}
          </span>
        </Show>
        <Show when={state.transparent}>
          <span class="codepuppy-ext-meta" data-live="">{t("codepuppy.cloud.consent.silentPass")}</span>
        </Show>
        <Show when={state.diffSource}>
          <span class="codepuppy-ext-meta">
            {t("codepuppy.ext.cloudDiffSource")}:
            {state.diffSource === "worktree" ? t("codepuppy.ext.cloudDiffWorktree") : t("codepuppy.ext.cloudDiffLastCommit")}
          </span>
        </Show>
        <Show when={state.phase === "running"}>
          <span class="codepuppy-ext-meta" data-live="">{t(state.step === "queued" ? "codepuppy.ext.cloudQueued" : state.step === "job.completed" ? "codepuppy.ext.cloudCompleted" : state.step === "job.failed" ? "codepuppy.ext.cloudFailed" : state.step === "job.cancelled" ? "codepuppy.ext.cloudCancelled" : "codepuppy.ext.cloudProgress")}</span>
        </Show>
        <Show when={state.phase === "running" && state.cancel !== "cancelling"}>
          <button
            class="codepuppy-ext-add"
            data-cancel-job=""
            disabled={state.cancel === "requesting"}
            onClick={() => void cancelJob()}
          >
            {t("codepuppy.ext.cloudCancel")}
          </button>
        </Show>
        <Show when={state.phase === "running" && state.cancel === "cancelling"}>
          <span class="codepuppy-ext-meta" data-live="" data-cancelling="">{t("codepuppy.ext.cloudCancelling")}</span>
        </Show>
      </div>
      <Show when={state.phase === "done"}>
        <p class="codepuppy-ext-dnote" data-ok="">
          ✓ {t("codepuppy.ext.cloudDone")} · <code class="codepuppy-ext-dcode">{state.savedDir}</code>
        </p>
      </Show>
      <Show when={state.result}>
        <pre class="codepuppy-ext-ddoc" data-cloud-result="">{state.result}</pre>
        <CopyButton label={t("codepuppy.wb.copy")} text={() => state.result} dataAttr="data-copy-cloud-result" />
      </Show>
      <For each={state.files}>
        {(file) => <button class="codepuppy-ext-add" data-cloud-file="" onClick={() => void window.api.openPath(`${state.savedDir}/${file}`)}>{file}</button>}
      </For>
      <Show when={state.err}>
        <p class="codepuppy-ext-card-err">{state.err}</p>
        <Show when={state.errAction}>
          {(action) => (
            <button class="codepuppy-ext-add" data-cloud-error-action="" onClick={() => {
              const target = action()
              if (target === "login") {
                void window.api.auth.start()
                return
              }
              markAccountSummaryStale() // #1739
              void window.api.cloud.openBillingPage(target)
            }}>
              {t(action() === "login" ? "codepuppy.ext.cloudGoLogin" : action() === "recharge" ? "codepuppy.ext.cloudGoRecharge" : "codepuppy.ext.cloudOpenOverflow")}
            </button>
          )}
        </Show>
      </Show>
      <Show when={state.phase === "failed" && state.savedDir}>
        <p class="codepuppy-ext-dnote">
          {t("codepuppy.ext.cloudSaved")} <code class="codepuppy-ext-dcode">{state.savedDir}</code>
        </p>
      </Show>

      <UploadConsentDialog
        state={state.consent}
        busy={state.consentBusy}
        onCancel={cancelUpload}
        onConfirm={() => void confirmUpload()}
        restoreFocus={() => triggerButton}
      />
    </div>
  )
}
