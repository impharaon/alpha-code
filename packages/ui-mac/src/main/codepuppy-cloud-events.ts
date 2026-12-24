// alpha cloud job progress (ADR-016 阶段二 SSE)—— MAIN-ONLY 流式消费者。
// main 进程 fetch-stream `GET {cloud}/v1/cloud/jobs/{id}/events`(SSE),解析事件帧 → 推给 renderer(IPC)。
// B 端 SSE 是**有界**的(~55s 关闭以避 Worker 时限);收到非终态关闭即带 Last-Event-ID 自动重连续读,
// 直到终态事件(job.completed/failed/cancelled)或调用方取消。bearer 只在 main(不进 renderer)。
// ⚠️ 禁区:不碰 opencode 的 server-sdk.tsx —— 这是 alpha 自有的 sidecar-HTTP 进度通道。
//
// REQ-003(收编 C23)加固:
//   - 重连退避:指数 + 抖动(backoffMs),**只对失败/空转关闭退避**——收到过事件的正常有界关闭立即
//     重连(B 的 55s 分页语义);修 C23「空转 200 关闭 → 无退避紧凑重连风暴」;
//   - Last-Event-ID:原样字符串透传(修 C23「非数字 id 被 Number() 丢失」);
//   - 终态判定:event: 名缺失时从 data.type 兜底(terminalEventName,修 C23「终态帧漏判」);
//   - 悬挂检测:90s 无字节 → abort 重连(B 有界 55s,90s 静默 = 连接僵死;验收④);
//   - subs 泄漏:cloud-ipc 经 isTerminalCloudEvent 在终态时清账(修 NEW-2/3)。
//
// `#1894` 流级恢复:
//   - `job.stream_error`(网关遇到超限帧 `frame_too_large` / `sse_frame_too_large` 时发,无 id,随即关流)
//     不是进度:不转给 renderer、不清零 failures,只读一次 `GET /v1/cloud/jobs/:id` 的状态 —— 终态即停,
//     非终态转一条 `job.snapshot` 后按退避重连(此前它被当成事件立即续读,形成 0ms 重连风暴);
//   - `/events` 回 401/403/404/410 是最终答复:一条 `error` 事件后停,不重试;
//   - 转给 renderer 的帧 data 与状态都过 scrubInlineContent(状态另经 CloudJobStatusV1 严格解码)。

import { resolveEndpoints } from "./codepuppy-endpoints"
import { getAccessToken } from "./codepuppy-auth"
import { getLogger } from "./logging"
import { mainOutboundFetch } from "./main-outbound"
import { CODEPUPPY_PATHS } from "../../../ext/host/shared/codepuppy-config"
import { scrubInlineContent } from "../shared/cloud-artifact-descriptor"
import { getCloudJobStatus } from "./codepuppy-cloud-jobs"
import type { CloudJobEvent } from "../preload/types"

export { backoffMs, isTerminalCloudEvent, parseFrame, terminalEventName } from "./codepuppy-cloud-events-core"
import { backoffMs, parseFrame, terminalEventName } from "./codepuppy-cloud-events-core"

const IDLE_TIMEOUT_MS = 90_000
/** `/events` answers that retrying cannot change. */
const FINAL_HTTP_STATUS = new Set([401, 403, 404, 410])
const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms))

// 订阅一个 job 的进度事件。sink 收到每个事件;返回 unsubscribe。终态或取消后自动停。
export function subscribeCloudJobEvents(jobId: string, sink: (ev: CloudJobEvent) => void): () => void {
  let stopped = false
  let lastId: string | null = null // C23 修:原样字符串(Number() 会丢非数字 id)
  let failures = 0 // 连续「失败或空转关闭」计数;收到任何事件即清零

  async function loop() {
    while (!stopped) {
      const base = resolveEndpoints().cloud
      let token: string | undefined
      try {
        token = getAccessToken("cloud.read")
      } catch {
        sink({ event: "error", data: { reason: "contract-incompatible" } })
        return
      }
      if (!token || !base) {
        sink({ event: "error", data: { reason: "not-authenticated" } })
        return
      }
      let reader: ReadableStreamDefaultReader<Uint8Array> | null = null
      const ctrl = new AbortController()
      let idleTimer: NodeJS.Timeout | undefined
      const bumpIdle = () => {
        clearTimeout(idleTimer)
        idleTimer = setTimeout(() => ctrl.abort(), IDLE_TIMEOUT_MS)
      }
      let gotEvent = false
      try {
        bumpIdle()
        // #1898:与 main 其它出网同一条传输(全路径代理继承);组合根没装时它就是全局 fetch。
        const res = await mainOutboundFetch(`${base}${CODEPUPPY_PATHS.cloudJobs}/${encodeURIComponent(jobId)}/events`, {
          headers: { authorization: `Bearer ${token}`, ...(lastId ? { "last-event-id": lastId } : {}) },
          signal: ctrl.signal,
        })
        if (FINAL_HTTP_STATUS.has(res.status)) {
          sink({ event: "error", data: { status: res.status } })
          return
        }
        if (!res.ok || !res.body) {
          failures++
          await sleep(backoffMs(failures))
          continue
        }
        reader = res.body.getReader()
        const dec = new TextDecoder()
        let buf = ""
        let terminal = false
        let streamError = false
        read: for (;;) {
          const { done, value } = await reader.read()
          if (done) break
          bumpIdle()
          buf += dec.decode(value, { stream: true })
          let idx: number
          while ((idx = buf.indexOf("\n\n")) >= 0) {
            const frame = buf.slice(0, idx)
            buf = buf.slice(idx + 2)
            const ev = parseFrame(frame)
            if (!ev) continue
            if (ev.event === "job.stream_error") {
              streamError = true
              break read
            }
            gotEvent = true
            failures = 0
            if (ev.id) lastId = ev.id
            sink({ event: ev.event, data: scrubInlineContent(ev.data), id: ev.id })
            if (terminalEventName(ev)) terminal = true
          }
          if (stopped) break
        }
        if (terminal || stopped) return
        if (streamError) {
          // The stream cannot carry the next frame; the job status says where the job is now.
          const status = await getCloudJobStatus(jobId)
          if (stopped) return
          // A job status itself carries `error: string | null`; only the failure arm lacks `job_id`.
          if ("job_id" in status && status.job_id === jobId) {
            const name = `job.${status.status}`
            if (terminalEventName({ event: name, data: status })) {
              sink({ event: name, data: status })
              return
            }
            sink({ event: "job.snapshot", data: status })
          }
          failures++
          await sleep(backoffMs(failures))
          continue
        }
        // 有界关闭且未终态:收到过事件 = B 的 55s 分页,立即续读;空转关闭 = 异常,退避防风暴(C23)。
        if (!gotEvent) {
          failures++
          await sleep(backoffMs(failures))
        }
      } catch (error) {
        if (stopped) return
        failures++
        getLogger().warn(
          `codepuppy-cloud-events: stream ${ctrl.signal.aborted ? "idle-timeout(90s no bytes)" : "error"}, reconnect in backoff (attempt ${failures})`,
          error,
        )
        await sleep(backoffMs(failures))
      } finally {
        clearTimeout(idleTimer)
        try {
          await reader?.cancel()
        } catch {
          /* ignore */
        }
      }
    }
  }
  void loop()
  return () => {
    stopped = true
  }
}
