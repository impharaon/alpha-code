// cloud-main.harness — 测试用:main 一侧的云桥替身(#1897)。只替 parentPort 的另一端 —— ext 用的仍是生产的
// createHubBridge 与生产的消息解析;这里按生产的消息形状答复就绪态查询与云调用,并记下 ext 发出的每条消息。
// 先装再 activate(插件 setup 时从进程级状态取桥)。
import type { CloudAccessStateV1, CloudCallReply, CloudCallRequest, CloudRunReady } from "../../ui-mac/src/shared/cloud-native-bridge"
import { createHubBridge } from "./hub-bridge"
import { PROCESS_STATE_KEY, processState } from "./plugin"

export type FakeCloudAnswer =
  | { ok: true; output: unknown }
  | { ok: false; failure: Extract<CloudCallReply, { ok: false }>["failure"]; status?: number }

export type FakeCloudMain = {
  /** ext 发给 main 的每条消息(原样)。 */
  readonly sent: unknown[]
  /** 收到的云调用(原样)。 */
  readonly calls: CloudCallRequest[]
  /** 改就绪态并像 main 一样推给 ext(不带 id)。 */
  setAccess(state: CloudAccessStateV1, host?: string): void
  /** 云调用怎么答;缺省回 not-authenticated。 */
  answer(handler: (request: CloudCallRequest) => FakeCloudAnswer | Promise<FakeCloudAnswer>): void
  /** 像 main 一样推一次云任务回流。 */
  runReady(run: CloudRunReady["run"]): void
  restore(): void
}

export function installFakeCloudMain(initial: CloudAccessStateV1 = "ready", host?: string): FakeCloudMain {
  const state = processState()
  const holder = globalThis as { [PROCESS_STATE_KEY]?: typeof state }
  const listeners: Array<(event: { data: unknown }) => void> = []
  const sent: unknown[] = []
  const calls: CloudCallRequest[] = []
  let access = { state: initial, ...(host ? { host } : {}) }
  let handler: (request: CloudCallRequest) => FakeCloudAnswer | Promise<FakeCloudAnswer> = () => ({
    ok: false,
    failure: { ok: false, code: "not-authenticated", message: "not signed in", next: "codepuppy_access" },
  })
  const deliver = (data: unknown) => queueMicrotask(() => listeners.forEach((listener) => listener({ data })))
  const bridge = createHubBridge({
    postMessage: (message) => {
      sent.push(message)
      const value = message as { type?: string; id?: number }
      if (value.type === "codepuppy.cloud.access.get") deliver({ type: "codepuppy.cloud.access", id: value.id, ...access })
      if (value.type === "codepuppy.cloud.call") {
        const request = message as CloudCallRequest
        calls.push(request)
        void Promise.resolve(handler(request)).then((answer) => deliver({ type: "codepuppy.cloud.call.reply", id: request.id, ...answer }))
      }
    },
    on: (_, listener) => {
      listeners.push(listener)
    },
  })
  holder[PROCESS_STATE_KEY] = { ...state, hubBridge: bridge }
  return {
    sent,
    calls,
    setAccess(next, nextHost) {
      access = { state: next, ...(nextHost ? { host: nextHost } : {}) }
      deliver({ type: "codepuppy.cloud.access", ...access })
    },
    answer(next) {
      handler = next
    },
    runReady(run) {
      deliver({ type: "codepuppy.cloud.run-ready", run })
    },
    restore() {
      holder[PROCESS_STATE_KEY] = state
    },
  }
}
