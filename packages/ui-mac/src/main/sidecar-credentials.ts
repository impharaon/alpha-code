// DESIGN-stored-credentials-fence §4.2:主进程 ↔ sidecar 的凭据消息(既有窄通道)与两侧的小件。
//   main → sidecar:`credentials`(无 id = 续期推送 T2;有 id = 回复拉取,带表或带错误)
//   sidecar → main:`credentials.request`(拉取 P)、`credentials.unavailable`(这个 id 的拉取 10 秒没等到回复)
//   secrets 设计 v3.6 §4.3.2 增补(T2a):main → sidecar 带 `revision` 的 `credentials`(写盘后有回执的整表推送),sidecar → main
//   `credentials.published`(这张表已发布)。
// sidecar.ts 顶层取 parentPort、测试 import 不了,所以合同与请求方、应答方住在这里;两侧与真引擎测试的「main」辅助方跑的是同一份代码。
// 不碰文件系统、不带 electron;任何一行日志都不含值。
import { parseCodePuppyCredentials, publishCodePuppyCredentials, type CodePuppyCredentials } from "@opencode/util/codepuppy-credentials"

/** 拉取等待上限(设计 §4.1:代码常量,不是配置)。 */
export const CREDENTIALS_PULL_TIMEOUT_MS = 10_000

export type CredentialsMessage =
  | { type: "credentials"; credentials: CodePuppyCredentials }
  | { type: "credentials"; id: number; credentials: CodePuppyCredentials }
  | { type: "credentials"; id: number; error: string }
  | { type: "credentials"; revision: number; credentials: CodePuppyCredentials }
export type CredentialsRequest = { type: "credentials.request"; id: number }
export type CredentialsPublished = { type: "credentials.published"; revision: number }
export type CredentialsUnavailable = { type: "credentials.unavailable"; id: number }

const record = (value: unknown): value is Record<string, unknown> => !!value && typeof value === "object" && !Array.isArray(value)
const validId = (id: unknown): id is number => typeof id === "number" && Number.isSafeInteger(id) && id > 0

/** main → sidecar 的 `credentials`;形状不对 ⇒ undefined(调用方记一行、丢弃)。表经 parseCodePuppyCredentials 校验。 */
export function parseCredentialsMessage(value: unknown): CredentialsMessage | undefined {
  if (!record(value) || value.type !== "credentials") return
  const keys = Object.keys(value).sort().join(",")
  try {
    if (keys === "credentials,type") return { type: "credentials", credentials: parseCodePuppyCredentials(value.credentials) }
    if (keys === "credentials,id,type" && validId(value.id)) return { type: "credentials", id: value.id, credentials: parseCodePuppyCredentials(value.credentials) }
    if (keys === "credentials,revision,type" && validId(value.revision)) return { type: "credentials", revision: value.revision, credentials: parseCodePuppyCredentials(value.credentials) }
  } catch {
    return
  }
  if (keys === "error,id,type" && validId(value.id) && typeof value.error === "string") return { type: "credentials", id: value.id, error: value.error }
  return
}

/** sidecar → main 的两条;别的一律 undefined(交还接收链)。 */
export function parseCredentialsSidecarMessage(value: unknown): CredentialsRequest | CredentialsUnavailable | undefined {
  if (!record(value) || !validId(value.id) || Object.keys(value).length !== 2) return
  if (value.type === "credentials.request") return { type: "credentials.request", id: value.id }
  if (value.type === "credentials.unavailable") return { type: "credentials.unavailable", id: value.id }
  return
}

/**
 * sidecar 侧请求方:每次 pull 各发一个 `credentials.request`,只认自己那个 id 的回复。主进程回错误 ⇒ 以错误结束;10 秒没有回复 ⇒ 以错误结束并发
 * `credentials.unavailable`;close()(这一代在结束)⇒ 在途的都以错误结束。迟到的回复不发布、只记一行:它的拉取已结束,或者比它新的请求的回复已经
 * 先到(主进程按收到的顺序同步建表,先到的那份更新;发布旧的会让表倒退)—— 后一种让这次拉取以错误结束,这次装载不代入。
 */
export function createCredentialRequester(post: (message: CredentialsRequest | CredentialsUnavailable) => void, log: (line: string) => void = console.warn) {
  let next = 0
  let newest = 0
  let closed: string | undefined
  const pending = new Map<number, { resolve: (table: CodePuppyCredentials) => void; reject: (error: Error) => void; timer: ReturnType<typeof setTimeout> }>()
  const settle = (id: number) => {
    const entry = pending.get(id)
    if (entry) {
      clearTimeout(entry.timer)
      pending.delete(id)
    }
    return entry
  }
  return {
    pull(): Promise<CodePuppyCredentials> {
      if (closed !== undefined) return Promise.reject(new Error(`Code Puppy credentials: channel closed (${closed})`))
      const id = ++next
      return new Promise<CodePuppyCredentials>((resolve, reject) => {
        // After a long block of this thread Node runs the due timer before a reply already queued on the port: yield once (setImmediate runs
        // after the queued message) and only then decide (review item 8).
        const timer = setTimeout(() => setImmediate(() => {
          if (!settle(id)) return
          log(`Code Puppy credentials: pull ${id} had no reply within ${CREDENTIALS_PULL_TIMEOUT_MS} ms — this load uses no credential table`)
          reject(new Error("Code Puppy credentials: no reply from the main process"))
          try {
            post({ type: "credentials.unavailable", id })
          } catch {
            // the channel is gone; this generation is ending anyway
          }
        }), CREDENTIALS_PULL_TIMEOUT_MS)
        pending.set(id, { resolve, reject, timer })
        try {
          post({ type: "credentials.request", id })
        } catch {
          settle(id)
          reject(new Error("Code Puppy credentials: the request could not be sent"))
        }
      })
    },
    /** 回复拉取的那一种(带 id);推送由调用方直接发布。 */
    receive(message: Extract<CredentialsMessage, { id: number }>): void {
      const entry = settle(message.id)
      if (!entry) {
        log(`Code Puppy credentials: reply ${message.id} arrived after its pull ended — not published`)
        return
      }
      if ("error" in message) entry.reject(new Error("Code Puppy credentials: the main process could not read the credential table"))
      else if (message.id < newest) {
        log(`Code Puppy credentials: reply ${message.id} arrived after the reply to a newer pull — not published`)
        entry.reject(new Error("Code Puppy credentials: superseded by a newer reply"))
      } else {
        newest = message.id
        entry.resolve(message.credentials)
      }
    },
    close(reason: string): void {
      closed = reason
      for (const id of [...pending.keys()]) settle(id)?.reject(new Error(`Code Puppy credentials: channel closed (${reason})`))
    },
  }
}

export type CredentialRecoveryReason = "pull-timeout" | "table-unreadable"

/**
 * main 侧应答(server.ts 在 `child.on("message")` 上与写探针并列调用):`credentials.request` ⇒ 同步建表并回复(收到与回复之间没有 await),
 * 建表失败 ⇒ 回 `error` 并恢复(table-unreadable);`credentials.unavailable` ⇒ 恢复(pull-timeout)。不是这两条 ⇒ false(交还接收链)。
 * DESIGN-v033-core-reliability §4.6(修订 DESIGN-stored-credentials-fence §4.2):恢复 = 推当前整表(T2a,等回执)+ 一次非强制重载,不重启引擎。
 */
export function answerCredentialsMessage(
  message: unknown,
  deps: { table: () => CodePuppyCredentials; post: (message: CredentialsMessage) => void; recover: (reason: CredentialRecoveryReason) => void; log: (line: string) => void },
): boolean {
  const parsed = parseCredentialsSidecarMessage(message)
  if (!parsed) return false
  if (parsed.type === "credentials.unavailable") {
    deps.log(`Code Puppy credentials: the engine's pull ${parsed.id} timed out — pushing the current table and reloading (credential-recovery)`)
    deps.recover("pull-timeout")
    return true
  }
  let table: CodePuppyCredentials
  try {
    table = deps.table()
  } catch (error) {
    deps.log(`Code Puppy credentials: the credential table could not be read for pull ${parsed.id} — retrying, then reloading (credential-recovery): ${error instanceof Error ? error.message : String(error)}`)
    deps.post({ type: "credentials", id: parsed.id, error: "credential table unavailable" })
    deps.recover("table-unreadable")
    return true
  }
  deps.post({ type: "credentials", id: parsed.id, credentials: table })
  return true
}

// ── 写盘后有回执的整表推送(secrets 设计 v3.6 §4.3.2,fence 设计 §4.2 同步记录 T2a)──────────────────────────────────

/** sidecar 侧:发布整表,随即在同一处理函数里回执(中间没有 await;同插件 MCP 代理发布的先例)。 */
export function publishAcknowledged(message: Extract<CredentialsMessage, { revision: number }>, post: (reply: CredentialsPublished) => void): void {
  publishCodePuppyCredentials(message.credentials)
  post({ type: "credentials.published", revision: message.revision })
}

type Publication = { table: () => CodePuppyCredentials; post: (message: CredentialsMessage) => void }
const publications = new Set<Publication>()
let revisions = 0
const inFlight = new Map<number, { generation: Publication; done: PromiseWithResolvers<void> }>()
const settle = (generation: Publication, upTo = Number.POSITIVE_INFINITY) => {
  for (const [revision, entry] of inFlight)
    if (entry.generation === generation && revision <= upTo) {
      inFlight.delete(revision)
      entry.done.resolve()
    }
}

/**
 * main 侧,server.ts 每代 start 发出之后登记这一代的发送口(发送时现建整表);`receive` 接 `credentials.published`(别的消息 ⇒ false,交还接收链),
 * 回执 r 结清这一代 r 及之前的推送(端口先进先出,r 的整表含之前写下的一切);子进程退出时 `detach`,在途的随之收尾。
 * `push`(凭据恢复用):只给这一代推一次整表,回执到了 resolve;读表或发送失败 ⇒ reject(不记在途)。
 */
export function attachCredentialPublication(publication: Publication): { receive(message: unknown): boolean; detach(): void; push(): Promise<void> } {
  const generation = { ...publication }
  publications.add(generation)
  const detach = () => {
    publications.delete(generation)
    settle(generation)
  }
  return {
    push() {
      let credentials: CodePuppyCredentials
      try { credentials = generation.table() }
      catch { return Promise.reject(new Error("credential table unavailable")) }
      const revision = ++revisions
      const done = Promise.withResolvers<void>()
      inFlight.set(revision, { generation, done })
      try { generation.post({ type: "credentials", revision, credentials }) }
      catch {
        inFlight.delete(revision)
        detach()
        return Promise.reject(new Error("credential channel closed"))
      }
      return done.promise
    },
    receive(message) {
      if (!record(message) || message.type !== "credentials.published" || !validId(message.revision) || Object.keys(message).length !== 2) return false
      settle(generation, message.revision)
      return true
    },
    detach,
  }
}

/**
 * 表内存放点写入非空值之后同步调用:当前这一代在场 ⇒ 现建整表、带新 revision 发出并记入在途;不在场 ⇒ 不做事(下一代的 T1 含它);
 * 读表抛 ⇒ 这一代这次不发、不记在途,仍留在登记里(同 push();#1919 R1);发送抛 ⇒ 按该代已退出处理。从不抛,不让写入失败。
 */
export function credentialStoreWritten(): void {
  for (const generation of publications) {
    let credentials: CodePuppyCredentials
    try { credentials = generation.table() }
    catch { continue }
    const revision = ++revisions
    inFlight.set(revision, { generation, done: Promise.withResolvers<void>() })
    try { generation.post({ type: "credentials", revision, credentials }) }
    catch { publications.delete(generation); settle(generation) }
  }
  for (const wake of storeWrites) wake()
}

/** 在等待重试的凭据恢复:有新的写入就立即再试(DESIGN-v033-core-reliability §4.6)。 */
const storeWrites = new Set<() => void>()

const RECOVERY_FIRST_RETRY_MS = 1_000

/**
 * DESIGN-v033-core-reliability §4.6:每一代 sidecar 一个。`recover` ⇒ 推当前整表(`push`,等回执);读不出就按 1 秒起倍增、封顶
 * {@link CREDENTIALS_PULL_TIMEOUT_MS} 的退避重试(其间有凭据写入立即再试),直到成功或 `close`(这一代结束);成功之后才 `requestReload`。
 * 在途时再来的 recover 合并进这一次。不重启引擎;日志不含值。
 */
export function createCredentialRecovery(deps: {
  push: () => Promise<void>
  requestReload: (reason: CredentialRecoveryReason) => void
  log: (line: string) => void
  /** 等 ms 毫秒,或 wake 被触发时提前结束。 */
  wait?: (ms: number, wake: AbortSignal) => Promise<void>
}): { recover(reason: CredentialRecoveryReason): void; close(): void; settled(): Promise<void> } {
  const wait = deps.wait ?? ((ms, wake) => new Promise<void>((resolve) => {
    const timer = setTimeout(resolve, ms)
    wake.addEventListener("abort", () => { clearTimeout(timer); resolve() }, { once: true })
  }))
  let closed = false
  let running: Promise<void> | undefined
  let stop: AbortController | undefined
  return {
    recover(reason) {
      if (closed || running) return
      running = (async () => {
        for (let delay = RECOVERY_FIRST_RETRY_MS; !closed; delay = Math.min(delay * 2, CREDENTIALS_PULL_TIMEOUT_MS)) {
          try {
            await deps.push()
            if (closed) return
            deps.log(`Code Puppy credentials: current table published after ${reason} — requesting a credential-recovery reload`)
            deps.requestReload(reason)
            return
          } catch (error) {
            if (closed) return
            deps.log(`Code Puppy credentials: recovery after ${reason} could not publish the table (${error instanceof Error ? error.message : String(error)}) — retrying in ${Math.min(delay, CREDENTIALS_PULL_TIMEOUT_MS)} ms`)
          }
          stop = new AbortController()
          const wake = () => stop?.abort()
          storeWrites.add(wake)
          try { await wait(Math.min(delay, CREDENTIALS_PULL_TIMEOUT_MS), stop.signal) }
          finally { storeWrites.delete(wake) }
        }
      })().finally(() => { running = undefined })
    },
    close() {
      closed = true
      stop?.abort()
    },
    async settled() {
      while (running) await running
    },
  }
}

/** 等此刻之前发起的每次推送都收到回执,或它那一代已退出。没有在途 ⇒ 立即 resolve。不读存放点,不加超时。 */
export function credentialsPublished(): Promise<void> {
  return Promise.all([...inFlight.values()].map((entry) => entry.done.promise)).then(() => undefined)
}
