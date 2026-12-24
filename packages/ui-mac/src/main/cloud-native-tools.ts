// #1897(DESIGN-desktop-cloud-standardization §4 第 6、9 项,§5 第 11、12 项;ADR-055):原生云工具在 main 的执行面。
// ext 只交「哪个工具、什么入参、哪个会话的哪次调用」;凭据(按用途的 platform_access)、目的地、上行守卫与落盘全在这里。
// 失败一律是模型可见的 CloudToolFailureV1:ApiErrorV1 的码与正文原样,本机未登录为 not-authenticated。
import fs from "node:fs"
import path from "node:path"
import { decodeContract, decodeJsonContract, type RoutePurpose } from "@codepuppy/contracts-consumer"
import type { CloudToolFailureV1 } from "../../../schema/src/codepuppy-cloud-tools"
import type { CloudCallContext, CloudCallReply, CloudCallRequest, CloudCallTool } from "../../../ext/host/shared/cloud-native-bridge"
import { CODEPUPPY_PATHS } from "../../../ext/host/shared/codepuppy-config"
import { PROJECT_HIDDEN_DIR } from "../../../ext/host/shared/project-hidden-dir"
import type { CloudJobEnvelope } from "../preload/types"
import { guardCloudEnvelope } from "./cloud-envelope-guard"
import type { CloudFailure, MainCloudHttpClient } from "./main-cloud-http-client"
import type { ArtifactDownloadOutcome, ArtifactFinalizer } from "./codepuppy-artifact-download"

export type CloudNativeDeps = {
  /** 当前云能力就绪态(codepuppy-auth cloudAccessState)。 */
  access: () => "ready" | "recovering" | "logged-out"
  endpoints: () => { platform?: string; cloud?: string }
  /** MainCloudHttpClient.request 的窄面(带 ApiErrorV1 详情)。 */
  request: <T>(
    purpose: RoutePurpose,
    url: string,
    init: { method: string; body?: unknown; idempotent?: boolean; timeoutMs: number; signal?: AbortSignal },
    decode: (text: string) => T,
  ) => Promise<T | CloudFailure>
  /** 产物流式下载与 SHA-256 校验(downloadCloudArtifactTo)。 */
  download: (input: { artifact: unknown; targetPath: string; signal?: AbortSignal }, finalize: ArtifactFinalizer) => Promise<ArtifactDownloadOutcome>
  /** 受理即跟踪(CloudRunTracker.track,带发起会话)。 */
  track: (input: { directory: string; runId: string; origin: { sessionID: string; messageID?: string; partID?: string } }) => void
  /** `.codepuppy/runs/<id>/artifacts/<name>` 的受控路径;解析不出 ⇒ null。 */
  runArtifactPath: (directory: string, runId: string, name: string) => string | null
  log: (line: string) => void
}

/** CloudNativeDeps.request 的生产实现:按用途取 `platform_access`、JSON 体、拒绝时带 ApiErrorV1 详情。 */
export function viaMainCloudHttp(client: () => Pick<MainCloudHttpClient, "request">): CloudNativeDeps["request"] {
  return (purpose, url, init, decode) =>
    client().request(
      { tokenDomain: "platform_access", purpose },
      url,
      {
        method: init.method,
        headers: init.body !== undefined ? { "content-type": "application/json" } : undefined,
        body: init.body !== undefined ? JSON.stringify(init.body) : undefined,
        idempotent: init.idempotent,
        timeoutMs: init.timeoutMs,
        signal: init.signal,
        label: "cloud-native-tools",
        apiErrorDetail: true,
      },
      decode,
    )
}

const SYNC_TIMEOUT_MS = 90_000
const IMAGE_TIMEOUT_MS = 180_000
const JOB_TIMEOUT_MS = 15_000

const failure = (code: string, message: string, next: CloudToolFailureV1["next"] = "none", extra: Partial<CloudToolFailureV1> = {}): CloudToolFailureV1 => ({
  ok: false,
  code,
  message,
  next,
  ...extra,
})

/** 平台拒绝 → CloudToolFailureV1;未登录指向 codepuppy_access,额度类指向 cloud_account_status。 */
export function cloudFailure(result: CloudFailure): CloudToolFailureV1 {
  const code = result.error === "unauthorized" ? "not-authenticated" : result.error
  const next: CloudToolFailureV1["next"] =
    code === "not-authenticated"
      ? "codepuppy_access"
      : result.status === 402 || code.startsWith("account_")
        ? "cloud_account_status"
        : "none"
  return failure(code, result.message ?? code, next, {
    ...(result.retryable !== undefined ? { retryable: result.retryable } : {}),
    ...(result.requestId ? { request_id: result.requestId } : {}),
    ...(result.allowance ? { allowance: result.allowance } : {}),
  })
}

const isFailure = (value: unknown): value is CloudFailure =>
  !!value && typeof value === "object" && typeof (value as { error?: unknown }).error === "string" && !("decoded" in (value as object))

/** `output_path` 必须解析到会话项目根之内:拒绝 `..`、绝对路径与符号链接逃逸。 */
export function resolveProjectOutput(directory: string, relative: string): string | null {
  if (!relative || path.isAbsolute(relative) || relative.split(/[\\/]/).includes("..")) return null
  const root = (() => {
    try {
      return fs.realpathSync(directory)
    } catch {
      return null
    }
  })()
  if (!root) return null
  const target = path.resolve(root, relative)
  let probe = path.dirname(target)
  while (!fs.existsSync(probe)) probe = path.dirname(probe)
  const real = fs.realpathSync(probe)
  if (real !== root && !real.startsWith(root + path.sep)) return null
  if (fs.existsSync(target) && fs.lstatSync(target).isSymbolicLink()) return null
  return target
}

/**
 * 写盘那一刻再核一次(AC-10、D-18):远端生图要等几十秒,这期间项目里的某一级目录可能被换成指向项目外的符号链接。
 * 目标最深的已存在祖先的实路径必须仍在项目根的实路径之内,目标本身不是符号链接。`mkdir` 之前、下载写 `.part` 之前、
 * 改名落最终名之前各核一次;不成立就具名拒绝,不写任何东西。
 */
const lstatOrNull = (file: string) => {
  try {
    return fs.lstatSync(file)
  } catch {
    return null
  }
}
export function stillInsideProject(directory: string, target: string): boolean {
  try {
    const root = fs.realpathSync(directory)
    let probe = path.dirname(target)
    // lstat 而不是 existsSync:悬空的符号链接也算「存在」,交给下面的 realpath 去拒(它解析不出就判出界)。
    while (!lstatOrNull(probe)) {
      const parent = path.dirname(probe)
      if (parent === probe) return false
      probe = parent
    }
    const real = fs.realpathSync(probe)
    if (real !== root && !real.startsWith(root + path.sep)) return false
  } catch {
    return false
  }
  return lstatOrNull(target)?.isSymbolicLink() !== true
}

export function createCloudNativeTools(deps: CloudNativeDeps) {
  /**
   * 在途调用按「连接 + 请求号」记:交互 / 自动化两台 sidecar 各有自己从 1 起的请求号,
   * 只按号记会让一台的 cancel(1) 打断另一台的 1 号调用。连接对象由宿主给(hub-view 用该连接的 post),
   * 连接断开后随 WeakMap 一起回收。
   */
  const inflight = new WeakMap<object, Map<number, AbortController>>()
  // 平台拒绝的 HTTP 状态只随桥回复给 ext(识图钩子按它分类),不进模型可见的失败体。
  const statusOf = new WeakMap<CloudToolFailureV1, number>()

  const platformUrl = (route: string) => {
    const base = deps.endpoints().platform
    return base ? `${base}${route}` : undefined
  }
  const cloudUrl = (route: string) => {
    const base = deps.endpoints().cloud
    return base ? `${base}${route}` : undefined
  }

  async function sync<T>(purpose: RoutePurpose, url: string | undefined, init: { method: string; body?: unknown; timeoutMs: number; idempotent?: boolean }, decode: (text: string) => T, signal: AbortSignal) {
    if (!url) return failure("no-cloud-endpoint", "no cloud endpoint is configured")
    const result = await deps.request(purpose, url, { ...init, signal }, (text) => ({ decoded: decode(text) }))
    if (!isFailure(result)) return (result as { decoded: T }).decoded
    const mapped = cloudFailure(result)
    if (result.status) statusOf.set(mapped, result.status)
    return mapped
  }

  const validate = <T>(run: () => T): T | CloudToolFailureV1 => {
    try {
      return run()
    } catch (error) {
      return failure("invalid-input", error instanceof Error ? error.message : String(error))
    }
  }
  const failed = (value: unknown): value is CloudToolFailureV1 => !!value && typeof value === "object" && (value as { ok?: unknown }).ok === false

  async function imageGenerate(call: CloudCallContext, input: unknown, signal: AbortSignal) {
    const raw = (input ?? {}) as { prompt?: unknown; output_path?: unknown }
    if (raw.output_path !== undefined && typeof raw.output_path !== "string") return failure("invalid-input", "output_path must be a string")
    const body = validate(() => decodeContract("ImageGenerationInputV1", { prompt: raw.prompt }, "cloud-http"))
    if (failed(body)) return body
    const output = raw.output_path ? resolveProjectOutput(call.directory, raw.output_path) : undefined
    if (output === null) return failure("output-path-outside-project", "output_path must stay inside the session project", "none")
    const generated = await sync(
      "model.invoke",
      platformUrl("/v1/tools/image_generate"),
      { method: "POST", body, timeoutMs: IMAGE_TIMEOUT_MS },
      (text) => decodeJsonContract("ImageGenerationResultV1", text, "cloud-http"),
      signal,
    )
    if (failed(generated)) return generated
    const artifact = generated.artifacts[0]!
    const target = output ?? deps.runArtifactPath(call.directory, artifact.id, "image.png")
    if (!target) return failure("output-path-unavailable", `the project has no writable ${PROJECT_HIDDEN_DIR} directory`)
    const escaped = () => failure("output-path-outside-project", "the destination left the session project while the image was being generated; nothing was written", "none")
    if (!stillInsideProject(call.directory, target)) return escaped()
    fs.mkdirSync(path.dirname(target), { recursive: true })
    if (!stillInsideProject(call.directory, target)) return escaped()
    let movedOut = false
    const outcome = await deps.download({ artifact, targetPath: target, signal }, ({ partPath, targetPath }) => {
      if (!stillInsideProject(call.directory, targetPath)) {
        movedOut = true
        return { ok: false, error: "staging-changed", detail: "the destination left the session project" }
      }
      try {
        fs.renameSync(partPath, targetPath)
        return { ok: true }
      } catch (error) {
        return { ok: false, error: "disk", detail: error instanceof Error ? error.message : String(error) }
      }
    })
    if (movedOut) return escaped()
    if (!outcome.ok) return failure(outcome.error, `the generated image could not be saved: ${outcome.error}`)
    return { saved_path: outcome.path, width: generated.width, height: generated.height, sha256: outcome.sha256 }
  }

  async function dispatch(call: CloudCallContext, input: unknown, signal: AbortSignal) {
    const envelope = (input ?? {}) as CloudJobEnvelope
    if ((envelope as { kind?: unknown }).kind === "image-generation")
      return failure("image_generation_is_sync", "image generation is not a cloud task; call cloud_image_generate instead")
    const guarded = guardCloudEnvelope(envelope)
    if (!guarded.ok) return failure(guarded.error, guarded.error)
    const accepted = await sync(
      "cloud.dispatch",
      cloudUrl(CODEPUPPY_PATHS.cloudJobs),
      { method: "POST", body: guarded.envelope, timeoutMs: JOB_TIMEOUT_MS, idempotent: true },
      (text) => decodeJsonContract("CloudJobAcceptedV1", text, "cloud-http"),
      signal,
    )
    if (failed(accepted)) return accepted
    deps.track({ directory: call.directory, runId: accepted.job_id, origin: { sessionID: call.sessionID, messageID: call.messageID, partID: call.callID } })
    return accepted
  }

  const jobId = (input: unknown) => {
    const id = (input as { job_id?: unknown } | undefined)?.job_id
    return typeof id === "string" && /^[A-Za-z0-9._-]{1,128}$/.test(id) ? id : undefined
  }

  async function run(request: CloudCallRequest, signal: AbortSignal): Promise<unknown> {
    if (deps.access() !== "ready")
      return failure("not-authenticated", "Code Puppy is not signed in, or the sign-in is still recovering.", "codepuppy_access")
    const { tool, input, call } = request
    switch (tool satisfies CloudCallTool) {
      case "cloud_web_search": {
        const body = validate(() => decodeContract("WebSearchRequestV1", input, "cloud-http"))
        if (failed(body)) return body
        return sync("model.invoke", platformUrl("/v1/tools/web_search"), { method: "POST", body, timeoutMs: SYNC_TIMEOUT_MS }, (text) => decodeJsonContract("WebSearchResultV1", text, "cloud-http"), signal)
      }
      case "cloud_web_fetch": {
        const body = validate(() => decodeContract("WebFetchRequestV1", input, "cloud-http"))
        if (failed(body)) return body
        return sync("model.invoke", platformUrl("/v1/tools/web_fetch"), { method: "POST", body, timeoutMs: SYNC_TIMEOUT_MS }, (text) => decodeJsonContract("WebFetchResultV1", text, "cloud-http"), signal)
      }
      case "cloud_vision": {
        const body = validate(() => decodeContract("VisionRequestV1", input, "cloud-http"))
        if (failed(body)) return body
        return sync("model.invoke", platformUrl("/v1/tools/vision"), { method: "POST", body, timeoutMs: SYNC_TIMEOUT_MS }, (text) => decodeJsonContract("VisionResultV1", text, "cloud-http"), signal)
      }
      case "cloud_decide": {
        const body = validate(() => decodeContract("DecideRequestV1", input, "cloud-http"))
        if (failed(body)) return body
        return sync("model.invoke", platformUrl("/v1/tools/decide"), { method: "POST", body, timeoutMs: SYNC_TIMEOUT_MS }, (text) => decodeJsonContract("DecideResultV1", text, "cloud-http"), signal)
      }
      case "cloud_image_generate":
        return imageGenerate(call, input, signal)
      case "cloud_account_status": {
        const task = (input as { task?: unknown } | undefined)?.task
        if (task !== undefined && (typeof task !== "string" || task.length > 128)) return failure("invalid-input", "task must be a short string")
        const query = task ? `?task=${encodeURIComponent(task)}` : ""
        return sync("account.read", cloudUrl(`${CODEPUPPY_PATHS.cloudAccountStatus}${query}`), { method: "GET", timeoutMs: JOB_TIMEOUT_MS }, (text) => decodeJsonContract("AccountStatusV1", text, "cloud-http"), signal)
      }
      case "cloud_dispatch":
        return dispatch(call, input, signal)
      case "cloud_status": {
        const id = jobId(input)
        if (!id) return failure("invalid-input", "job_id is required")
        return sync("cloud.read", cloudUrl(`${CODEPUPPY_PATHS.cloudJobs}/${encodeURIComponent(id)}`), { method: "GET", timeoutMs: JOB_TIMEOUT_MS }, (text) => decodeJsonContract("CloudJobStatusV1", text, "cloud-http"), signal)
      }
      case "cloud_cancel": {
        const id = jobId(input)
        if (!id) return failure("invalid-input", "job_id is required")
        return sync("cloud.dispatch", cloudUrl(`${CODEPUPPY_PATHS.cloudJobs}/${encodeURIComponent(id)}/cancel`), { method: "POST", timeoutMs: JOB_TIMEOUT_MS, idempotent: true }, (text) => decodeJsonContract("CloudJobCancelResultV1", text, "cloud-http"), signal)
      }
    }
  }

  return {
    async call(request: CloudCallRequest, connection: object): Promise<CloudCallReply> {
      const ctrl = new AbortController()
      let calls = inflight.get(connection)
      if (!calls) inflight.set(connection, (calls = new Map()))
      calls.set(request.id, ctrl)
      try {
        const output = await run(request, ctrl.signal)
        if (failed(output)) {
          const status = statusOf.get(output)
          return { type: "codepuppy.cloud.call.reply", id: request.id, ok: false, failure: output, ...(status ? { status } : {}) }
        }
        return { type: "codepuppy.cloud.call.reply", id: request.id, ok: true, output }
      } catch (error) {
        deps.log(`cloud-native-tools: ${request.tool} threw: ${error instanceof Error ? error.name : "error"}`)
        return { type: "codepuppy.cloud.call.reply", id: request.id, ok: false, failure: failure("cloud_failed", "the cloud call failed in the app") }
      } finally {
        if (calls.get(request.id) === ctrl) calls.delete(request.id)
      }
    },
    cancel(id: number, connection: object) {
      inflight.get(connection)?.get(id)?.abort()
    },
  }
}
