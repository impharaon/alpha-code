// #727 —— Cloud job 客户端的 action 选择闸门。
//
// 为什么这是闸门而不是文本断言:alpha-web 按 purpose **分别**签发 token
// (codepuppy-auth.ts `platform_access_tokens`,五个 purpose 缺一不可),alpha-platform 再按
// `claims.purpose !== request.action → 403`(gateway lib/action-authorization.ts)判权。
// 所以「客户端选错 action」不是风格问题:有效登录用户会在该端点结构性吃 403。
// 下面的假服务端施行的正是同一条规则,断言落在**可观察结果**上(拿到列表 / 吃 403),
// 不是落在源码里出现过哪个字符串。
//
// mock.module 会污染同进程其它测试文件 ⇒ 真断言放这里,由 subprocess-cases.test.ts
// 在隔离子进程里跑(subprocess-cases.test.ts 同款)。

import { describe, expect, mock, test } from "bun:test"
import type { RoutePurpose } from "@codepuppy/contracts-consumer"
import type { CloudJobCancelResult } from "../preload/types"

const BASE = "https://cloud.invalid"
let activeBase = BASE
const JOB = "job_test_0001"

// 假 token 把 purpose 编进字符串,让假服务端能施行 claims.purpose === action。
const tokenFor = (purpose: RoutePurpose) => `tok.${purpose}`
const purposeOf = (bearer: string): string => bearer.replace(/^Bearer tok\./, "")

/** 每次 getAccessToken 请求的 purpose(按调用序)。用于判「有没有多要 / 要了通配」。 */
const requested: RoutePurpose[] = []
/** 每次出网请求的 (path, bearer, body)。body 用于断言重试的每一发带的是**同一个**幂等键。 */
const wire: Array<{ path: string; origin: string; bearer: string; body?: string; headers?: Record<string, string> }> = []
/** #400 注入的瞬态失败队列:每元素消费一次 —— "network" 抛(超时/断连形态),数字回该 HTTP 状态,
 *  对象回该状态 + 指定 body(#940:平台分类拒绝形态 `{ error, code }`)。 */
const transientFailures: Array<"network" | "reset" | "dns" | number | { status: number; body: string }> = []
/** #400 cancel 端点响应体(测试可换,验证 decode 闸真的在跑)。默认 = platform#255 契约形状。 */
const CANCEL_OK: CloudJobCancelResult = { schema_version: 1, job_id: JOB, status: "cancelling", accepted: true }
let cancelBody = JSON.stringify(CANCEL_OK)

/** alpha-code#1686:主进程身份(`getAuthIdentityTag`)的可变桩;`duringFetch` 让用例在请求在途时换人。 */
let identityTag: string | undefined = "identity-a"
let duringFetch: (() => void) | undefined
mock.module("./codepuppy-auth", () => ({
  getAccessToken: (purpose: RoutePurpose) => {
    requested.push(purpose)
    return tokenFor(purpose)
  },
  getAuthIdentityTag: () => identityTag,
}))
mock.module("./codepuppy-endpoints", () => ({
  resolveEndpoints: () => ({ cloud: activeBase, platform: "https://platform.invalid" }),
}))
/** #1551 AC7:main 侧 warn 日志行(按调用序)。 */
const warns: string[] = []
mock.module("./logging", () => ({
  getLogger: () => ({
    log: () => {},
    warn: (...args: unknown[]) => {
      warns.push(args.map(String).join(" "))
    },
    error: () => {},
  }),
}))
mock.module("./codepuppy-contract-health", () => ({
  reportContractFailure: () => {},
}))

/** artifact 内容下载走独立传输契约(codepuppy-artifact-download),不经 authed。 */
const downloads: Array<{ token: string; base: string }> = []
/** `#970`:下一次 downloadArtifactToFile 的返回值。默认成功;失败信封的用例就地改再还原。 */
const DOWNLOAD_OK = { ok: true, path: "/tmp/unused", bytes: 0 }
let downloadOutcome: unknown = DOWNLOAD_OK
// 日志格式与错误码提取用真实现(#1551 AC7 判的就是它们进了日志);只替换真正出网的下载器。
const { artifactDownloadFailureLog, errorCauseCode, sanitizeTransportError } = await import("./codepuppy-artifact-download")
mock.module("./codepuppy-artifact-download", () => ({
  artifactDownloadFailureLog,
  errorCauseCode,
  sanitizeTransportError,
  downloadArtifactToFile: async (_req: unknown, opts: { token: string; base: string }) => {
    downloads.push({ token: opts.token, base: opts.base })
    return downloadOutcome
  },
}))

// alpha-platform gateway 的 action 要求(packages/gateway/src/routes/cloud-jobs.ts):
//   POST   /v1/cloud/jobs               → cloud.dispatch
//   GET    /v1/cloud/jobs/:id           → cloud.read
//   POST   /v1/cloud/jobs/:id/cancel    → cloud.dispatch
//   GET    /v1/cloud/jobs/:id/artifacts → artifact.read
//   GET    /v1/cloud/account-status     → account.read(alpha-code#1686 / platform#582)
const REQUIRED_ACTION: Array<[RegExp, RoutePurpose]> = [
  [/^\/v1\/tools\/video\/models$/, "cloud.read"],
  [/^\/v1\/cloud\/account-status$/, "account.read"],
  [/^\/v1\/cloud\/jobs\/[^/]+\/artifacts$/, "artifact.read"],
  [/^\/v1\/cloud\/jobs\/[^/]+\/cancel$/, "cloud.dispatch"],
  [/^\/v1\/cloud\/jobs\/[^/]+$/, "cloud.read"],
  [/^\/v1\/cloud\/jobs$/, "cloud.dispatch"],
]

const artifactListBody = JSON.stringify({
  schema_version: 1,
  job_id: JOB,
  status: "completed",
  artifacts: [],
  artifact_ids: [],
  result: null,
})

// alpha-code#1686:预检的 200 体是平台随契约发布的 producer fixture(真路由采集),不手写。
const accountStatusFixture = (await Bun.file(
  new URL("../../../codepuppy-contracts-consumer/vendor/alpha-platform/contracts/v1/fixtures/producer/account-status.json", import.meta.url),
).json()) as { value: Record<string, unknown> }
let accountStatusBody = JSON.stringify(accountStatusFixture.value)

const videoModels = JSON.stringify((await Bun.file(new URL("../../../codepuppy-contracts-consumer/vendor/alpha-platform/contracts/v1/fixtures/video-understanding/models-test-price.json", import.meta.url)).json()).value)

const bodyFor = (path: string): string =>
  path === "/v1/tools/video/models" ? videoModels :
  path === "/v1/cloud/account-status"
    ? accountStatusBody
    : path.endsWith("/artifacts")
    ? artifactListBody
    : path.endsWith("/cancel")
      ? cancelBody
      : path === "/v1/cloud/jobs"
        ? JSON.stringify({
            schema_version: 1,
            job_id: JOB,
            status: "queued",
            autonomy: "pipeline",
            kind: "code-review",
            urls: {
              status: `${BASE}/v1/cloud/jobs/${JOB}`,
              events: `${BASE}/v1/cloud/jobs/${JOB}/events`,
              result: `${BASE}/v1/cloud/jobs/${JOB}/artifacts`,
            },
          })
        : JSON.stringify({
            schema_version: 1,
            job_id: JOB,
            status: "completed",
            autonomy: "pipeline",
            progress: { phase: "completed" },
            artifact_ids: [],
            error: null,
          })

globalThis.fetch = (async (input: string | URL | Request, init?: RequestInit) => {
  const url = new URL(typeof input === "string" ? input : input.toString())
  const path = url.pathname
  const headers = (init?.headers as Record<string, string> | undefined) ?? {}
  const bearer = String(headers.authorization ?? "")
  wire.push({ path: path === "/v1/cloud/account-status" ? path + url.search : path, origin: url.origin, bearer, headers, ...(typeof init?.body === "string" ? { body: init.body } : {}) })
  duringFetch?.()
  const injected = transientFailures.shift()
  if (injected === "network") throw new TypeError("fetch failed (injected transient)")
  // #1551 AC7:Node/undici 的真实形状 —— TypeError("fetch failed") + cause.code。
  if (injected === "reset") throw new TypeError("fetch failed", { cause: Object.assign(new Error("socket hang up"), { code: "ECONNRESET" }) })
  // `#1572`:node 的 getaddrinfo 失败形状(code=ENOTFOUND,hostname 在 message 里)。
  if (injected === "dns") throw new TypeError("fetch failed", { cause: Object.assign(new Error(`getaddrinfo ENOTFOUND ${url.hostname}`), { code: "ENOTFOUND", syscall: "getaddrinfo" }) })
  if (typeof injected === "number") return new Response(JSON.stringify({ error: "injected" }), { status: injected })
  if (typeof injected === "object" && injected !== null) return new Response(injected.body, { status: injected.status })
  const required = REQUIRED_ACTION.find(([re]) => re.test(path))?.[1]
  if (!required) return new Response(JSON.stringify({ error: "not found" }), { status: 404 })
  if (!bearer.startsWith("Bearer ")) return new Response(JSON.stringify({ error: "unauthorized" }), { status: 401 })
  // 服务端判权的全部内容:token 的 purpose 必须**等于**该端点的 action。通配不存在。
  if (purposeOf(bearer) !== required) return new Response(JSON.stringify({ error: "forbidden" }), { status: 403 })
  return new Response(bodyFor(path), { status: 200 })
}) as typeof fetch

const jobs = await import("./codepuppy-cloud-jobs")

const lastWire = () => wire[wire.length - 1]!

test("artifact list is authorized with artifact.read and returns the list instead of a 403", async () => {
  requested.length = 0
  wire.length = 0

  const result = await jobs.listCloudArtifacts(JOB)

  // ① 可观察结果:拿到列表,而不是客户端选错 action 造成的结构性 403。
  //    退回 "cloud.read" ⇒ 假服务端 403 ⇒ 这里变成 { error: "http-403" }。
  expect(result).toEqual({
    schema_version: 1,
    job_id: JOB,
    status: "completed",
    artifacts: [],
    artifact_ids: [],
    result: null,
  })
  // ② 线上真正携带的是 artifact.read 那张 token。
  expect(lastWire().path).toBe(`/v1/cloud/jobs/${JOB}/artifacts`)
  expect(lastWire().bearer).toBe(`Bearer ${tokenFor("artifact.read")}`)
  // ③ 最小权限:只取了这一个 purpose —— 没有 fallback 重试、没有额外多要一张。
  expect(requested).toEqual(["artifact.read"])
})

test("artifact.read stays scoped: status and cancel keep their own approved actions", async () => {
  requested.length = 0
  wire.length = 0

  // 「把 artifact list 修对」不得靠把所有 Cloud 调用一起升成 artifact.read /通配。
  expect(await jobs.getCloudJobStatus(JOB)).toMatchObject({ job_id: JOB })
  expect(lastWire().bearer).toBe(`Bearer ${tokenFor("cloud.read")}`)

  expect(await jobs.cancelCloudJob(JOB)).toEqual(CANCEL_OK)
  expect(lastWire().bearer).toBe(`Bearer ${tokenFor("cloud.dispatch")}`)

  expect(requested).toEqual(["cloud.read", "cloud.dispatch"])
})

test("artifact bytes keep their separate transport contract, still on artifact.read", async () => {
  requested.length = 0
  wire.length = 0
  downloads.length = 0

  const outcome = await jobs.downloadCloudArtifactTo(
    { jobId: JOB, artifactId: "art_job_test_0001_1_0000abcd" } as never,
    (() => ({ ok: true })) as never,
  )

  expect(outcome).toMatchObject({ ok: true })
  // 内容下载不经 authed 的 JSON 通道(零 wire 记录),但同样只用 artifact.read。
  expect(wire).toEqual([])
  expect(requested).toEqual(["artifact.read"])
  expect(downloads).toEqual([{ token: tokenFor("artifact.read"), base: BASE }])
})

// `#970`:downloadCloudArtifactTo 是 main → renderer 链上 IPC handler 之下的**第二跳**,
// 今天是 `return outcome`,但它自己有三条早退臂(token / base),正是最容易长出
// 「规整返回形状 / 只挑白名单字段」的地方。两端与 IPC 那一跳各自绿也测不到它 ⇒ 两个方向都钉:
// 既不许吞掉 `cancelled: true`(用户按的取消会被显示成失败),也不许凭空补上它
// (平台伪造的 cancelled 分类码会被显示成「你取消了」)。
test("`#970` 失败信封逐字穿过 downloadCloudArtifactTo:结构槽既不被吞掉也不被补上", async () => {
  const call = () =>
    jobs.downloadCloudArtifactTo(
      { jobId: JOB, artifactId: "art_job_test_0001_1_0000abcd" } as never,
      (() => ({ ok: true })) as never,
    )
  try {
    downloadOutcome = { ok: false, error: "cancelled", cancelled: true }
    expect(await call()).toEqual({ ok: false, error: "cancelled", cancelled: true } as never)

    downloadOutcome = { ok: false, error: "cancelled" }
    const forged = await call()
    expect(forged).toEqual({ ok: false, error: "cancelled" } as never)
    // toEqual 对「键在、值是 undefined」不敏感 ⇒ 单独钉键的不存在。
    expect("cancelled" in (forged as object)).toBe(false)
  } finally {
    downloadOutcome = DOWNLOAD_OK
  }
})

// ---- #400(REQ-109 / platform#255):取消是服务端可判定结果,不是本地乐观覆盖 ----

test("cancel fails closed on the pre-#255 unversioned body — an unversioned blob is not a cancel fact", async () => {
  wire.length = 0
  cancelBody = JSON.stringify({ job_id: JOB, status: "cancelled" })
  try {
    // 错误实现(裸 JSON.parse)在这里会把「任务已停」报给用户;decode 闸把它变成分类错误。
    expect(await jobs.cancelCloudJob(JOB)).toEqual({ error: "contract-incompatible" })
  } finally {
    cancelBody = JSON.stringify(CANCEL_OK)
  }
})

// ---- #400(REQ-109 AC1/AC5 桌面半场):有界重试 × 结构性稳定的幂等键 ----

const DISPATCH_ENVELOPE = { autonomy: "pipeline", kind: "code-review", input: { diff: "+const x = 1" } } as const
const dispatchKeys = () =>
  wire
    .filter((w) => w.path === "/v1/cloud/jobs" && w.body)
    .map((w) => (JSON.parse(w.body!) as { idempotency_key: string }).idempotency_key)

test("transient failures: dispatch retries bounded, and every retry of ONE intent carries the SAME key", async () => {
  wire.length = 0
  transientFailures.push("network", 503)

  const result = await jobs.dispatchCloudJob(DISPATCH_ENVELOPE)

  expect(result).toMatchObject({ job_id: JOB, status: "queued" })
  const keys = dispatchKeys()
  // 三次真实出网(1 发 + 2 重试),第 N 次重试的键与第一发逐字相同 —— 服务端才可能按键判重。
  expect(keys.length).toBe(3)
  expect(keys[0]).toMatch(/^[A-Za-z0-9._-]{8,128}$/)
  expect(new Set(keys).size).toBe(1)
})

test("the retry ceiling is hard: persistent 503 stops at exactly 3 attempts with a classified error", async () => {
  wire.length = 0
  transientFailures.push(503, 503, 503)

  expect(await jobs.dispatchCloudJob(DISPATCH_ENVELOPE)).toEqual({ error: "http-503" })
  expect(dispatchKeys().length).toBe(3)
})

test("non-transient answers are not retried: a 400 comes back after exactly one attempt", async () => {
  wire.length = 0
  transientFailures.push(400)

  expect(await jobs.dispatchCloudJob(DISPATCH_ENVELOPE)).toEqual({ error: "http-400" })
  expect(dispatchKeys().length).toBe(1)
})

test("a NEW intent mints a NEW key: two independent dispatches never share identity", async () => {
  wire.length = 0

  expect(await jobs.dispatchCloudJob(DISPATCH_ENVELOPE)).toMatchObject({ job_id: JOB })
  expect(await jobs.dispatchCloudJob(DISPATCH_ENVELOPE)).toMatchObject({ job_id: JOB })

  const keys = dispatchKeys()
  expect(keys.length).toBe(2)
  expect(keys[0]).not.toBe(keys[1])
})

// ---- #940(#918 的同类第二实例):显式上传派发不得把平台的分类拒绝压成裸数字 ----

const UPLOAD_INPUT = {
  accessToken: "tok.cloud.dispatch",
  body: { autonomy: "pipeline", kind: "code-review", idempotency_key: "upload.key.0001", input: {} } as never,
  uploadConsent: "consent.jws.stub",
}

test("上传派发撞上分类拒绝 ⇒ 用户拿到的是平台的 code,不是 http-400", async () => {
  wire.length = 0
  transientFailures.push({ status: 400, body: JSON.stringify({ error: "upload rejected", code: "upload_reserved_input" }) })

  // 错误实现(#940 之前的裸拼)在这里给出 { error: "http-400" } —— 一个用户无从下手的数字。
  expect(await jobs.dispatchExplicitCloudUpload(UPLOAD_INPUT)).toEqual({ error: "upload_reserved_input" })
  // 400 是判权/契约回答,不重试:恰好一次出网。
  expect(wire.length).toBe(1)
})

// alpha-web#283 AC6:同意凭据只走新请求头 —— 平台(alpha-platform#568)只认 x-codepuppy-upload-consent,旧头不并发。
test("上传派发的同意凭据走 x-codepuppy-upload-consent,不再带旧品牌请求头", async () => {
  wire.length = 0
  await jobs.dispatchExplicitCloudUpload(UPLOAD_INPUT)
  expect(wire.length).toBe(1)
  expect(lastWire().headers?.["x-codepuppy-upload-consent"]).toBe(UPLOAD_INPUT.uploadConsent)
  expect(Object.keys(lastWire().headers ?? {}).filter((name) => name.startsWith("x-alpha-"))).toEqual([])
})

test("对照臂:平台 400 无 code(或形状不认识)⇒ 保持 http-400,不猜", async () => {
  wire.length = 0
  transientFailures.push({ status: 400, body: JSON.stringify({ error: "invalid request body" }) })

  expect(await jobs.dispatchExplicitCloudUpload(UPLOAD_INPUT)).toEqual({ error: "http-400" })
  expect(wire.length).toBe(1)
})

// ---- #1551 AC7:失败日志带上真因(阶段 / detail / 已收字节 / 底层 cause 码),且不带 token 与 URL query ----

// `#1572` AC5/AC6:请求出口认出卡在哪一层 ⇒ 结果带 `netLayer`(`error` 仍是 network),日志带层名,不带 token 与 URL 查询。
test("#1572 请求出口的网络失败带 netLayer:dns,日志只多层名、不带 token 与查询串", async () => {
  warns.length = 0
  transientFailures.push("dns")
  expect(await jobs.getCloudJobStatus(JOB)).toEqual({ error: "network", netLayer: "dns" })
  const line = warns.find((w) => w.includes("fetch failed"))
  expect(line).toContain("layer=dns")
  expect(line).not.toContain("tok.")
  expect(line).not.toContain("?")
})

test("#1551 状态请求的网络失败日志带底层 cause 码,不带 token", async () => {
  warns.length = 0
  transientFailures.push("reset")

  expect(await jobs.getCloudJobStatus(JOB)).toEqual({ error: "network" })
  const line = warns.find((w) => w.includes("fetch failed"))
  // base 上这一行只有 `codepuppy-cloud-jobs: fetch failed` + 原始 error 对象,没有 cause 码。
  expect(line).toContain("cause=ECONNRESET")
  expect(line).not.toContain("tok.")
})

test("#1551 下载失败日志行含阶段、净化后的 detail 与已收字节,不含 token 与 URL query", async () => {
  warns.length = 0
  try {
    downloadOutcome = {
      ok: false,
      error: "network",
      detail: "socket closed (Bearer tok.artifact.read) at https://cloud.invalid/v1/cloud/artifacts/a/content?sig=SECRETQUERY",
      stage: "body",
      bytes: 1024,
    }
    await jobs.downloadCloudArtifactTo({ jobId: JOB } as never, (() => ({ ok: true })) as never)
  } finally {
    downloadOutcome = DOWNLOAD_OK
  }
  const line = warns.find((w) => w.includes("artifact download failed"))
  expect(line).toContain("(network)")
  expect(line).toContain("stage=body")
  expect(line).toContain("received=1024")
  expect(line).toContain("socket closed")
  expect(line).not.toContain("tok.artifact.read")
  expect(line).not.toContain("SECRETQUERY")
})

describe("alpha-code#1686 form preflight: GET /v1/cloud/account-status", () => {
  test("uses the account.read token, sends only task, and decodes the pinned producer fixture", async () => {
    requested.length = 0
    wire.length = 0
    identityTag = "identity-a"
    const result = await jobs.getCloudAccountStatus("research")
    expect(result).toEqual(accountStatusFixture.value as never)
    expect(lastWire().path).toBe("/v1/cloud/account-status?task=research")
    expect(lastWire().bearer).toBe(`Bearer ${tokenFor("account.read")}`)
    expect(requested).toEqual(["account.read"])
  })

  test("the identity changing while the request is in flight discards the payload", async () => {
    identityTag = "identity-a"
    duringFetch = () => {
      identityTag = "identity-b"
    }
    try {
      expect(await jobs.getCloudAccountStatus("research")).toEqual({ error: "identity-changed" })
    } finally {
      duringFetch = undefined
    }
    // Logged out mid-flight is also a different identity: A's numbers never reach the renderer.
    identityTag = "identity-a"
    duringFetch = () => {
      identityTag = undefined
    }
    try {
      expect(await jobs.getCloudAccountStatus("research")).toEqual({ error: "identity-changed" })
    } finally {
      duringFetch = undefined
      identityTag = "identity-a"
    }
  })

  // #1895 (AC-03): AccountStatusV1 is a POSTEL_READ status read — an added field decodes; a removed required one is drift.
  test("refusals come back as their stable code through the existing throat; drift is contract-incompatible", async () => {
    transientFailures.push({ status: 400, body: JSON.stringify({ error: "retired", code: "pipeline_kind_retired" }) })
    expect(await jobs.getCloudAccountStatus("html-generate")).toEqual({ error: "pipeline_kind_retired" })
    transientFailures.push({ status: 503, body: JSON.stringify({ error: "down", code: "account_unavailable" }) })
    expect(await jobs.getCloudAccountStatus("research")).toEqual({ error: "account_unavailable" })
    transientFailures.push(404)
    expect(await jobs.getCloudAccountStatus("research")).toEqual({ error: "http-404" })
    accountStatusBody = JSON.stringify({ ...accountStatusFixture.value, quote_fen: 1 })
    expect(await jobs.getCloudAccountStatus("research")).not.toHaveProperty("error")
    const { account: _account, ...withoutAccount } = accountStatusFixture.value
    accountStatusBody = JSON.stringify(withoutAccount)
    try {
      expect(await jobs.getCloudAccountStatus("research")).toEqual({ error: "contract-incompatible" })
    } finally {
      accountStatusBody = JSON.stringify(accountStatusFixture.value)
    }
  })
})

// alpha-work#159 R1-01: only the destination changes between attempts of the same intent.
for (const upload of [false, true]) test(`relay route: ${upload ? "explicit upload" : "dispatch"} reselects the destination on retry without changing body, key or credential`, async () => {
  wire.length = 0
  transientFailures.push("network")
  duringFetch = () => { activeBase = "https://direct.invalid" }
  try {
    expect(await (upload ? jobs.dispatchExplicitCloudUpload(UPLOAD_INPUT) : jobs.dispatchCloudJob(DISPATCH_ENVELOPE))).toMatchObject({ job_id: JOB })
    expect(wire.map((item) => item.origin)).toEqual([BASE, "https://direct.invalid"])
    expect(wire[1]!.body).toBe(wire[0]!.body)
    expect(new Set(dispatchKeys()).size).toBe(1)
    expect(wire.map((item) => item.bearer)).toEqual(["Bearer tok.cloud.dispatch", "Bearer tok.cloud.dispatch"])
    if (upload) expect(wire[1]!.headers?.["x-codepuppy-upload-consent"]).toBe(UPLOAD_INPUT.uploadConsent)
  } finally {
    activeBase = BASE
    duringFetch = undefined
  }
})

test("video model budgets come from the authenticated platform projection", async () => {
  requested.length = 0
  expect(await jobs.getVideoModels()).toEqual(JSON.parse(videoModels))
  expect(requested).toEqual(["cloud.read"])
  expect(lastWire()).toMatchObject({origin: "https://platform.invalid", path: "/v1/tools/video/models", bearer: "Bearer tok.cloud.read"})
})

// #1895 E2:云任务的每个请求都经 MainCloudHttpClient 发出 —— 每次尝试带同一个逻辑请求的 x-request-id,
// 不同请求各自不同;摘掉接线(回到裸 fetch)时请求上没有这个头。
test("#1895 E2: every cloud job request goes through the main cloud HTTP client (x-request-id)", async () => {
  wire.length = 0
  transientFailures.push(503)
  expect(await jobs.dispatchCloudJob(DISPATCH_ENVELOPE)).toMatchObject({ job_id: JOB })
  expect(await jobs.getCloudJobStatus(JOB)).toMatchObject({ job_id: JOB })
  const ids = wire.map((item) => item.headers?.["x-request-id"])
  expect(ids).toHaveLength(3)
  expect(ids.every((id) => /^[0-9a-f-]{36}$/.test(String(id)))).toBe(true)
  // the dispatch's retry keeps its request id; the status read gets its own
  expect(ids[0]).toBe(ids[1])
  expect(ids[2]).not.toBe(ids[0])
})
