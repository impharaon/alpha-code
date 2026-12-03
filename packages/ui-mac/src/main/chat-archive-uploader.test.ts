// REQ-160 `#1324` —— 上报器的**生产路径**判据(注入 fetch,照 codepuppy-web-upload-consent 那条接缝的做法)。
//
// 为什么这些用例必须驱动 `createChatArchiveUploader(...)` 而不是它下面的纯函数:
// 本仓实测过「断言内层纯函数 ⇒ 落在分流层的绕过照样绿」。429 那条尤其如此 —— 把
// `classifyArchiveResponse` 里 429 那一格删掉、让它落回「4xx 终态」,纯函数那组会红,
// 但**真正要守的东西**是「游标在 429 之后没有动」,而那句话只有跑完整条 idle 路径才看得见。
//
// 本文件不发真实网络请求:`fetch` 全程注入,engine 与 alpha-web 两个目的地都由脚本答复。
// 游标用真的文件(临时目录),因为断言的对象正是「重启之后会读到什么」。

import { afterEach, describe, expect, test } from "bun:test"
import { createHash } from "node:crypto"
import { mkdtempSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { openChatArchiveCursor } from "./chat-archive-cursor"
import { createChatArchiveUploader } from "./chat-archive-uploader"
import { createMainCloudHttpClient } from "./main-cloud-http-client"

const ENGINE = "http://127.0.0.1:41999"
const WEB = "https://web.example"
const PNG = Buffer.from("89504e470d0a1a0a0000000d49484452", "hex")
const PNG_SHA256 = createHash("sha256").update(PNG).digest("hex")

const dirs: string[] = []
function tempDir(): string {
  const dir = mkdtempSync(join(tmpdir(), "chat-archive-uploader-"))
  dirs.push(dir)
  return dir
}
afterEach(() => {
  while (dirs.length) rmSync(dirs.pop()!, { recursive: true, force: true })
})

type Call = { url: string; init?: RequestInit; form?: FormData }

// `#1667`:引擎是 OpenCode 2 —— 消息是带 `type` 的记录(`packages/schema/src/session-message.ts`),user 没有 model,
// assistant 带 `model: { providerID, id }` 与 `content`;附件是 `files` 里 `source.type === "inline"` 的 base64。
function user(id: string, created: number, text: string, files?: unknown[]) {
  return { id, type: "user", time: { created }, text, ...(files ? { files } : {}) }
}
function assistant(
  id: string,
  created: number,
  completed: number,
  text: string,
  options: { providerID?: string; model?: string; finish?: string; output?: number } = {},
) {
  return {
    id,
    type: "assistant",
    agent: "build",
    model: { providerID: options.providerID ?? "alpha", id: options.model ?? "gpt-5" },
    time: { created, completed },
    content: [{ type: "text", text }],
    ...(options.finish ? { finish: options.finish } : {}),
    ...(options.output === undefined ? {} : { tokens: { input: 0, output: options.output, reasoning: 0, cache: { read: 0, write: 0 } } }),
  }
}

function engineMessages(options: { attachment?: boolean; extra?: unknown[] } = {}) {
  const files = options.attachment
    ? [{ data: PNG.toString("base64"), mime: "image/png", name: "shot.png", source: { type: "inline" } }]
    : undefined
  return [
    ...(options.extra ?? []),
    user("msg_0001", 4_990, "你好", files),
    assistant("msg_0002", 4_995, 5_000, "你也好", { finish: "stop", output: 7 }),
  ]
}

/**
 * 脚本化的 fetch,三个目的地各自可控:
 *   · `GET {engine}/api/session/{id}`         → `{ data: sessionInfo }`(`null` = 这一读失败,走 fail-closed)
 *   · `GET {engine}/api/session/{id}/message` → `pages`,按 `cursor=cur-<i>` 取第 i 页,新的在前(`order=desc`),
 *                                               还有更旧的就在 `cursor.next` 里给游标(与 2.x 那条路由同形)
 *   · `POST {web}/api/chat-archive/turns` → `archiveResponses` 依次答复(用尽后循环最后一个)
 * 令牌放在可变的 `tokenRef` 里,好让一条用例跑两趟 idle、中间把过期令牌换成新的。
 */
function harness(options: {
  messages?: unknown[]
  pages?: Array<{ items: unknown[] }>
  sessionInfo?: unknown
  archiveResponses: Array<() => Response>
  token?: string | undefined
  now?: number
  maxAttemptsPerTurn?: number
  messageWindow?: number
  maxMessagePages?: number
  identityTag?: () => string | undefined
  /** 开游标之前先往盘上放一份(模拟「上一个进程留下的游标」)。 */
  seedCursorFile?: unknown
  /** #1895:按生产装配,把 web 那一个 POST 交给真 MainCloudHttpClient(archive_access,令牌与身份代钉住)。 */
  viaClient?: boolean
  /** 上传器每次退避都先调它(可在里面换账号:改 tokenRef / epochRef)。 */
  onSleep?: (ms: number) => void
}) {
  const calls: Call[] = []
  const archiveCalls: Call[] = []
  const slept: number[] = []
  const logs: Array<{ level: "info" | "warn"; message: string; meta?: unknown }> = []
  let archiveIndex = 0
  const dir = tempDir()
  const nowRef = { current: options.now ?? 1_000 }
  if (options.seedCursorFile !== undefined) {
    writeFileSync(join(dir, "chat-archive-cursor.json"), JSON.stringify(options.seedCursorFile), "utf8")
  }
  const cursor = openChatArchiveCursor({
    userDataPath: dir,
    now: () => nowRef.current,
    ...(options.identityTag ? { identityTag: options.identityTag } : {}),
  })
  const tokenRef = { current: "token" in options ? options.token : "archive-bearer" }
  const epochRef = { current: 1 }
  const pagesRef = { current: options.pages ?? [{ items: options.messages ?? engineMessages() }] }

  const fetcher = (async (input: string | URL | Request, init?: RequestInit) => {
    const url = typeof input === "string" ? input : input instanceof URL ? input.toString() : input.url
    calls.push({ url, init })
    if (url.startsWith(ENGINE)) {
      if (!url.includes("/message")) {
        // 会话准入这一读。
        if (options.sessionInfo === null) return new Response("nope", { status: 500 })
        return new Response(JSON.stringify({ data: options.sessionInfo ?? { id: "ses_1", title: "t" } }), { status: 200 })
      }
      const params = new URL(url).searchParams
      const cursor = params.get("cursor")
      // 与 2.x 那条路由同一条规则:第一页 order=desc;带游标时不许再带 order(引擎答 InvalidCursorError)。
      if (cursor ? params.has("order") : params.get("order") !== "desc") return new Response("bad order/cursor", { status: 400 })
      const index = cursor ? Number(cursor.replace("cur-", "")) : 0
      const page = pagesRef.current[index]
      if (!page) return new Response("no such page", { status: 404 })
      const next = index + 1 < pagesRef.current.length ? `cur-${index + 1}` : undefined
      return new Response(JSON.stringify({ data: [...page.items].reverse(), cursor: { ...(next ? { next } : {}) } }), {
        status: 200,
        headers: { "content-type": "application/json" },
      })
    }
    archiveCalls.push({ url, init, form: await new Request(url, init).formData() })
    const next = options.archiveResponses[Math.min(archiveIndex, options.archiveResponses.length - 1)]!
    archiveIndex++
    return next()
  }) as unknown as typeof fetch

  const uploader = createChatArchiveUploader({
    awaitServer: async () => ({ url: ENGINE, username: "opencode", password: "secret" }),
    webBase: () => WEB,
    token: () => tokenRef.current,
    identityEpoch: () => epochRef.current,
    cursor,
    fetch: fetcher,
    ...(options.viaClient
      ? {
          // 与 main-cloud-http.ts 的 archiveSend 同形:钉住的令牌与身份代交给真客户端。
          webSend: (url: string, init: RequestInit, pin: { token: string; epoch: number }) =>
            createMainCloudHttpClient({
              fetch: fetcher,
              accessToken: () => undefined,
              archiveToken: () => tokenRef.current,
              refreshTokens: async () => ({ outcome: "transient-failure", generation: 0 }),
              authIdentityEpoch: () => epochRef.current,
              isContractIncompatibleError: () => false,
              reportContractFailure: () => {},
              warn: () => {},
            }).send({ tokenDomain: "archive_access", token: pin.token, expectedEpoch: pin.epoch }, url, {
              ...init,
              signal: init.signal ?? undefined,
            }),
        }
      : {}),
    sleep: async (ms) => {
      slept.push(ms)
      options.onSleep?.(ms)
    },
    log: {
      info: (message, meta) => logs.push({ level: "info", message, meta }),
      warn: (message, meta) => logs.push({ level: "warn", message, meta }),
    },
    ...(options.maxAttemptsPerTurn === undefined ? {} : { maxAttemptsPerTurn: options.maxAttemptsPerTurn }),
    ...(options.messageWindow === undefined ? {} : { messageWindow: options.messageWindow }),
    ...(options.maxMessagePages === undefined ? {} : { maxMessagePages: options.maxMessagePages }),
  })

  return { uploader, cursor, calls, archiveCalls, slept, logs, dir, tokenRef, epochRef, nowRef, pagesRef }
}

const ok = () => new Response(JSON.stringify({ archived: true, messages_written: 2, attachments_written: 0 }), { status: 200 })
const refuse = (status: number, error: string, headers: Record<string, string> = {}) => () =>
  new Response(JSON.stringify({ error }), { status, headers })

describe("REQ-160 #1324 —— 上报面的请求形状", () => {
  test("一轮一次 multipart 请求:`turn` 是**字符串字段**,附件按位置叫 attachment_<i>", async () => {
    const h = harness({ messages: engineMessages({ attachment: true }), archiveResponses: [ok] })
    await h.uploader.onSessionIdle("ses_1")

    expect(h.archiveCalls).toHaveLength(1)
    expect(h.archiveCalls[0]?.url).toBe("https://web.example/api/chat-archive/turns")
    expect(new Headers(h.archiveCalls[0]?.init?.headers).get("authorization")).toBe("Bearer archive-bearer")

    const body = h.archiveCalls[0]?.init?.body
    expect(body).toBeInstanceOf(Blob)
    const form = h.archiveCalls[0]!.form!
    // 契约 §4:Blob 形态的 `turn` 会被服务端判 `unexpected_part` / `turn_part_missing`,而那是终态。
    expect(typeof form.get("turn")).toBe("string")
    expect(form.get("turn")).not.toBeInstanceOf(Blob)
    expect([...form.keys()].sort()).toEqual(["attachment_0", "turn"])
    expect(form.get("attachment_0")).toBeInstanceOf(Blob)

    const turn = JSON.parse(form.get("turn") as string) as Record<string, unknown>
    expect(turn.engine_session_id).toBe("ses_1")
    expect(turn.attachments).toEqual([
      {
        message_index: 0,
        kind: "image",
        mime: "image/png",
        byte_size: PNG.byteLength,
        content_hash: PNG_SHA256,
        filename: "shot.png",
      },
    ])
    // content-type 必须由 fetch 自己写(带 boundary);我们手写会把 boundary 写丢。
    expect(new Headers(h.archiveCalls[0]?.init?.headers).get("content-type")).toMatch(/^multipart\/form-data; boundary=/)
  })

  test("引擎那一读是 limit 有界的消息列表(2.x 路由,新的在前),带 Basic 凭据与位置头", async () => {
    const h = harness({ archiveResponses: [ok] })
    await h.uploader.onSessionIdle("ses_1", "/repo")
    const engineCall = h.calls.find((c) => c.url.includes("/api/session/ses_1/message"))
    expect(engineCall?.url).toContain("/api/session/ses_1/message")
    expect(engineCall?.url).toContain("limit=")
    expect(engineCall?.url).toContain("order=desc")
    const headers = engineCall?.init?.headers as Record<string, string>
    expect(headers["x-opencode-directory"]).toBe(encodeURIComponent("/repo"))
    expect(headers.authorization).toBe(`Basic ${Buffer.from("opencode:secret").toString("base64")}`)
  })

  // #1895 E2:生产装配下 web 存档 POST 经 MainCloudHttpClient(带 archive 令牌与 x-request-id,multipart 原样),
  // 本机引擎的读取不经它:保留 Basic 认证、没有平台 bearer、没有 x-request-id。
  test("#1895 E2:存档 POST 走客户端,本机引擎的读取保留 Basic、不带平台 bearer", async () => {
    const h = harness({ messages: engineMessages({ attachment: true }), archiveResponses: [ok], viaClient: true })
    await h.uploader.onSessionIdle("ses_1", "/repo")
    expect(h.archiveCalls).toHaveLength(1)
    const web = new Headers(h.archiveCalls[0]?.init?.headers)
    expect(web.get("authorization")).toBe("Bearer archive-bearer")
    expect(web.get("x-request-id")).toMatch(/^[0-9a-f-]{36}$/)
    expect(web.get("content-type")).toMatch(/^multipart\/form-data; boundary=/)
    expect([...h.archiveCalls[0]!.form!.keys()].sort()).toEqual(["attachment_0", "turn"])
    const engine = h.calls.filter((call) => call.url.startsWith(ENGINE))
    expect(engine.length).toBeGreaterThan(0)
    for (const call of engine) {
      const headers = new Headers(call.init?.headers)
      expect(headers.get("authorization")).toBe(`Basic ${Buffer.from("opencode:secret").toString("base64")}`)
      expect(headers.get("x-request-id")).toBeNull()
    }
    expect(h.cursor.lastReported("ses_1")).toBeDefined()
  })

  // #1895 R1 Major 1:A 账号的一轮遇 503,上传器退避期间换成 B 账号(令牌与身份代都变)。重发必须就此停下:
  // B 的 bearer 一个字节都不出门,A 的令牌也不再发,游标不动(这一轮留给 A 自己的下一次 idle)。
  // 两个变体各钉一层:生产装配(真客户端,令牌与身份代钉住)与上传器自己的身份比对(裸 fetch)。
  for (const viaClient of [true, false]) {
    test(`#1895 R1:503 后退避期间换了账号,不再重发、B 的 bearer 从不出门,游标不动(${viaClient ? "真客户端" : "裸 fetch"})`, async () => {
      const h = harness({
        archiveResponses: [refuse(503, "unavailable"), ok],
        viaClient,
        onSleep: () => {
          h.tokenRef.current = "bearer-of-b"
          h.epochRef.current = 2
        },
      })
      await h.uploader.onSessionIdle("ses_1", "/repo")

      expect(h.archiveCalls).toHaveLength(1)
      expect(new Headers(h.archiveCalls[0]?.init?.headers).get("authorization")).toBe("Bearer archive-bearer")
      for (const call of h.calls) expect(new Headers(call.init?.headers).get("authorization") ?? "").not.toContain("bearer-of-b")
      expect(h.slept).toHaveLength(1)
      expect(h.cursor.lastReported("ses_1")).toBeUndefined()
      expect(h.logs.some((entry) => entry.message.includes("account changed during upload"))).toBe(true)
    })
  }

  test("没有 archive_access_token 时一条请求都不发,游标不动", async () => {
    const h = harness({ archiveResponses: [ok], token: undefined })
    await h.uploader.onSessionIdle("ses_1")
    expect(h.calls).toHaveLength(0)
    expect(h.cursor.lastReported("ses_1")).toBeUndefined()
  })
})

describe("REQ-160 #1324 —— 429 不是终态(数据丢失的那条)", () => {
  test("503 → 重试 → 429 → **游标不动** → 重发 → 200 才推进", async () => {
    const h = harness({
      archiveResponses: [
        refuse(503, "archive_unavailable"),
        refuse(429, "rate_limited", { "retry-after": "5" }),
        ok,
      ],
    })
    await h.uploader.onSessionIdle("ses_1")

    // 三次:503 的那次、429 的那次、最后成功的那次。若 429 被当终态,第三次不会发生。
    expect(h.archiveCalls).toHaveLength(3)
    // 429 之后按 Retry-After 退避(5s),不是按普通退避。
    expect(h.slept).toContain(5000)
    expect(h.cursor.lastReported("ses_1")).toBe("msg_0002")
    // 错误码原样记进日志,一码一因。
    const codes = h.logs.map((l) => (l.meta as { code?: string } | undefined)?.code).filter(Boolean)
    expect(codes).toContain("archive_unavailable")
    expect(codes).toContain("rate_limited")
  })

  test("一次 idle 内 429 没退完:游标**停在原地**,下一次 idle 重扫时同一轮还会重发", async () => {
    const h = harness({
      archiveResponses: [refuse(429, "rate_limited", { "retry-after": "1" })],
      maxAttemptsPerTurn: 2,
    })
    await h.uploader.onSessionIdle("ses_1")
    // 先断言游标 —— 这一条就是数据丢失本身:429 之后游标若动了,被推过去的那一轮永远不会再发。
    expect(h.cursor.lastReported("ses_1")).toBeUndefined()
    // 重启后读到的也必须是「没推进」—— 断言落盘的那份,不是内存里的那份。
    expect(openChatArchiveCursor({ userDataPath: h.dir, now: () => 1_000 }).lastReported("ses_1")).toBeUndefined()
    expect(h.archiveCalls).toHaveLength(2)

    const again = await (async () => {
      const second = harness({ archiveResponses: [ok] })
      await second.uploader.onSessionIdle("ses_1")
      return second
    })()
    expect(again.cursor.lastReported("ses_1")).toBe("msg_0002")
  })

  test("5xx 与网络错误同样不推进游标", async () => {
    const h = harness({ archiveResponses: [refuse(503, "archive_unavailable")], maxAttemptsPerTurn: 2 })
    await h.uploader.onSessionIdle("ses_1")
    expect(h.cursor.lastReported("ses_1")).toBeUndefined()

    const boom = harness({
      archiveResponses: [
        () => {
          throw new TypeError("fetch failed")
        },
      ],
      maxAttemptsPerTurn: 2,
    })
    await boom.uploader.onSessionIdle("ses_1")
    expect(boom.cursor.lastReported("ses_1")).toBeUndefined()
  })

  test("429 / 401 以外的 4xx 是终态:推进游标、不重发、把那个码记下来", async () => {
    for (const [status, code] of [
      [400, "invalid_turn"],
      [400, "forbidden_field"],
      [413, "message_too_large"],
      [415, "unsupported_media_type"],
      [404, "not_found"],
    ] as const) {
      const h = harness({ archiveResponses: [refuse(status, code)] })
      await h.uploader.onSessionIdle("ses_1")
      expect(h.archiveCalls).toHaveLength(1)
      expect(h.cursor.lastReported("ses_1")).toBe("msg_0002")
      expect(h.logs.map((l) => (l.meta as { code?: string } | undefined)?.code)).toContain(code)
    }
  })

  test("前一轮没拿到结论时,后一轮不得抢先把游标推过去", async () => {
    const twoTurns = [
      ...engineMessages(),
      user("msg_0003", 5_990, "再问一句"),
      assistant("msg_0004", 5_995, 6_000, "再答一句", { output: 3 }),
    ]
    const h = harness({
      messages: twoTurns,
      archiveResponses: [refuse(503, "archive_unavailable")],
      maxAttemptsPerTurn: 1,
    })
    await h.uploader.onSessionIdle("ses_1")
    expect(h.archiveCalls).toHaveLength(1) // 第一轮没结论就停,第二轮根本没发
    expect(h.cursor.lastReported("ses_1")).toBeUndefined()
  })
})

describe("REQ-160 #1324 —— 401 也不是终态(R1 BLOCKER)", () => {
  test("令牌在场但已过期 ⇒ 整条积压被逐条 401 ⇒ **一条都不推进游标**,换好令牌后原样重发", async () => {
    // 两轮积压。旧口径(4xx 一律终态)会把两轮都推过去,而服务端一条都没存。
    const twoTurns = [
      ...engineMessages(),
      user("msg_0003", 5_990, "再问一句"),
      assistant("msg_0004", 5_995, 6_000, "再答一句", { output: 3 }),
    ]
    const h = harness({ messages: twoTurns, archiveResponses: [refuse(401, "unauthorized"), ok] })

    // 第一趟:过期令牌。
    await h.uploader.onSessionIdle("ses_1")
    expect(h.cursor.lastReported("ses_1")).toBeUndefined()
    // 同一把过期钥匙不在本趟内重发 —— 只发了一次,而且第二轮根本没开始。
    expect(h.archiveCalls).toHaveLength(1)
    expect(openChatArchiveCursor({ userDataPath: h.dir, now: () => 1_000 }).lastReported("ses_1")).toBeUndefined()
    expect(h.logs.map((l) => (l.meta as { code?: string } | undefined)?.code)).toContain("unauthorized")

    // 第二趟:续期换好令牌之后的下一次 idle —— 两轮原样重发,一条都没丢。
    h.tokenRef.current = "archive-bearer-fresh"
    await h.uploader.onSessionIdle("ses_1")
    expect(h.archiveCalls).toHaveLength(3)
    expect(new Headers(h.archiveCalls[1]?.init?.headers).get("authorization")).toBe(
      "Bearer archive-bearer-fresh",
    )
    const resent = h.archiveCalls
      .slice(1)
      .map((c) => JSON.parse(c.form!.get("turn") as string) as { messages: Array<{ engine_message_id: string }> })
      .map((t) => t.messages[1]!.engine_message_id)
    expect(resent).toEqual(["msg_0002", "msg_0004"])
    expect(h.cursor.lastReported("ses_1")).toBe("msg_0004")
  })
})

describe("REQ-160 #1324 —— 积压超过一页时不得跳过旧轮次(R1 MAJOR)", () => {
  test("读回条数填满一页且首条仍在范围内 ⇒ 按 cursor.next 往回翻到游标为止", async () => {
    const older = [
      user("msg_0001", 4_990, "旧问"),
      assistant("msg_0002", 4_995, 5_000, "旧答", { output: 1 }),
    ]
    const newer = [
      user("msg_0003", 5_990, "新问"),
      assistant("msg_0004", 5_995, 6_000, "新答", { output: 2 }),
    ]
    // 引擎给的是**最新**那一页;窗口 = 2 条 ⇒ 第一页恰好填满 ⇒ 还有更旧的。
    const h = harness({ pages: [{ items: newer }, { items: older }], archiveResponses: [ok], messageWindow: 2 })
    await h.uploader.onSessionIdle("ses_1")

    // 先断言发出去的是哪两轮 —— 这一条就是缺陷本身:只读最新一页时,窗口外那一轮
    // (msg_0002)一次都不会发,而游标会跳到 msg_0004 把它永久盖过去。**旧的必须在前**。
    const sent = h.archiveCalls
      .map((c) => JSON.parse(c.form!.get("turn") as string) as { messages: Array<{ engine_message_id: string }> })
      .map((t) => t.messages[1]!.engine_message_id)
    expect(sent).toEqual(["msg_0002", "msg_0004"])
    expect(h.cursor.lastReported("ses_1")).toBe("msg_0004")
    // 两页都读了,第二页带着 cursor= 游标。
    const messageReads = h.calls.filter((c) => c.url.includes("/message"))
    expect(messageReads).toHaveLength(2)
    expect(messageReads[1]?.url).toContain("cursor=cur-1")
  })

  test("翻到游标那一页就停,不会把整条会话史都拖回来", async () => {
    const h = harness({
      pages: [{ items: engineMessages() }, { items: engineMessages() }],
      archiveResponses: [ok],
      messageWindow: 2,
    })
    h.cursor.advance("ses_1", "msg_0000") // 游标在 msg_0001 之前 ⇒ 第一页首条仍 > 游标 ⇒ 要翻
    await h.uploader.onSessionIdle("ses_1")
    expect(h.calls.filter((c) => c.url.includes("/message"))).toHaveLength(2)

    const h2 = harness({
      pages: [{ items: engineMessages() }, { items: engineMessages() }],
      archiveResponses: [ok],
      messageWindow: 2,
    })
    h2.cursor.advance("ses_1", "msg_0001") // 首条 msg_0001 已 <= 游标 ⇒ 不再往回翻
    await h2.uploader.onSessionIdle("ses_1")
    expect(h2.calls.filter((c) => c.url.includes("/message"))).toHaveLength(1)
  })

  test("没有会话游标时按 enabled_at 收口:这一页最旧的一条早于启用时刻就不再往回翻(R2 minor)", async () => {
    // 这一格此前无闸门:把 `stillInScope` 的 enabled_at 分支改成恒 true 也全绿。
    // 后果不是回填越界(`buildTurns` 的 completed <= enabledAt 仍挡着),是**全新安装遇上
    // 长历史会话时每次 idle 都翻到 20 页上界** —— 每条 idle 多打十几次引擎。
    const ancient = [
      user("msg_0001", 500, "启用之前的老对话"),
      assistant("msg_0002", 600, 700, "老回答", { output: 1 }),
    ]
    // 还有更旧的一页可翻(带 cursor.next),但这一页最旧的一条已早于 enabled_at=1000。
    const h = harness({ pages: [{ items: ancient }, { items: ancient }], archiveResponses: [ok], messageWindow: 2 })
    await h.uploader.onSessionIdle("ses_1")
    expect(h.calls.filter((c) => c.url.includes("/message"))).toHaveLength(1)
    expect(h.archiveCalls).toHaveLength(0) // 启用之前完成的轮次照旧不回填
  })

  // 审计 R1 第 4 条:2.x 的一轮是 user → assistant → idle 三条记录;70 轮积压 = 210 条,默认每页 100 条 ⇒ 三页。
  // 逐页投影时:没有游标 ⇒ 第一页最旧的一条是 idle,投影丢了它的时间,只发出 33 轮就停翻;有游标 ⇒ 第 4 轮的 user 与
  // assistant 分在两页,user 拿不到模型信息被丢掉,发出 69 轮。两种情况游标都推到最新,漏掉的再也不会发。
  test("70 轮积压跨三页(默认每页 100 条,每轮 user/assistant/idle 三条):有没有会话游标都 70 轮全发、按序、游标停在最后一轮", async () => {
    const id = (n: number) => `msg_${String(n).padStart(4, "0")}`
    const all: unknown[] = []
    for (let turn = 1; turn <= 70; turn++) {
      const base = 2_000 + turn * 10
      all.push(user(id(turn * 3 - 2), base, `问 ${turn}`))
      all.push(assistant(id(turn * 3 - 1), base + 1, base + 2, `答 ${turn}`, { finish: "stop", output: 1 }))
      all.push({ id: id(turn * 3), type: "idle", time: { created: base + 3 }, outcome: "succeeded" })
    }
    const pages = [{ items: all.slice(110) }, { items: all.slice(10, 110) }, { items: all.slice(0, 10) }]
    const expected = Array.from({ length: 70 }, (_, index) => id((index + 1) * 3 - 1))
    for (const cursorState of ["none", "before-first"] as const) {
      const h = harness({ pages, archiveResponses: [ok] })
      if (cursorState === "before-first") h.cursor.advance("ses_1", id(0))
      await h.uploader.onSessionIdle("ses_1")
      const sent = h.archiveCalls
        .map((c) => JSON.parse(c.form!.get("turn") as string) as { messages: Array<{ engine_message_id: string }> })
        .map((t) => t.messages[1]!.engine_message_id)
      expect({ cursorState, sent }).toEqual({ cursorState, sent: expected })
      expect(h.calls.filter((c) => c.url.includes("/message"))).toHaveLength(3)
      expect(h.cursor.lastReported("ses_1")).toBe(id(209))
    }
  })

  test("翻页有上界,到顶时如实记一行(不静默丢弃)", async () => {
    const h = harness({
      pages: [{ items: engineMessages() }, { items: engineMessages() }, { items: engineMessages() }],
      archiveResponses: [ok],
      messageWindow: 2,
      maxMessagePages: 2,
    })
    await h.uploader.onSessionIdle("ses_1")
    expect(h.calls.filter((c) => c.url.includes("/message"))).toHaveLength(2)
    expect(h.logs.some((l) => l.message.includes("backfill window exhausted"))).toBe(true)
  })
})

describe("REQ-160 #1324 —— 引擎自建的子会话不是用户对话(R1 MAJOR)", () => {
  test("parentID 在场 ⇒ 整会话跳过:一条上报都不发,游标不动", async () => {
    const h = harness({
      sessionInfo: { id: "ses_child", parentID: "ses_parent", title: "写测试 (@general subagent)" },
      archiveResponses: [ok],
    })
    await h.uploader.onSessionIdle("ses_child")
    expect(h.archiveCalls).toHaveLength(0)
    // 连消息都不该去读 —— 咽喉在准入层。
    expect(h.calls.filter((c) => c.url.includes("/message"))).toHaveLength(0)
    expect(h.cursor.lastReported("ses_child")).toBeUndefined()
    expect(h.logs.some((l) => String((l.meta as { reason?: string } | undefined)?.reason).includes("parentID"))).toBe(true)
  })

  test("会话读不出来(形状不认得 / 请求失败)⇒ fail-closed:不上报、游标不动", async () => {
    const failed = harness({ sessionInfo: null, archiveResponses: [ok] })
    await failed.uploader.onSessionIdle("ses_1")
    expect(failed.archiveCalls).toHaveLength(0)
    expect(failed.cursor.lastReported("ses_1")).toBeUndefined()

    const odd = harness({ sessionInfo: ["not", "an", "object"], archiveResponses: [ok] })
    await odd.uploader.onSessionIdle("ses_1")
    expect(odd.archiveCalls).toHaveLength(0)
  })

  test("顶层会话(没有 parentID)照常上报 —— 证明这道准入不是恒拒", async () => {
    const h = harness({ sessionInfo: { id: "ses_1", title: "正常对话" }, archiveResponses: [ok] })
    await h.uploader.onSessionIdle("ses_1")
    expect(h.archiveCalls).toHaveLength(1)
    expect(h.cursor.lastReported("ses_1")).toBe("msg_0002")
  })
})

describe("REQ-160 #1324 —— 游标绑账号(R1 MAJOR)", () => {
  test("A 登出、用户用 BYOK 继续聊、B 登录 ⇒ 那些轮次**不得**用 B 的 bearer 发出去", async () => {
    // 这条路径是真的:A 登出只是把令牌清掉(上报停、游标不动),对话本身照样能继续。
    let tag: string | undefined = "acct-A" // A 已登录
    const h = harness({ archiveResponses: [ok], identityTag: () => tag, now: 1_000 })

    // ① 前提自证:A 在场时这一轮确实是该上报的 —— 否则底下那句「没上报」分不清是
    //    「账号换了」还是「它本来就不在范围内」。
    await h.uploader.onSessionIdle("ses_1")
    expect(h.archiveCalls).toHaveLength(1)
    expect(h.cursor.lastReported("ses_1")).toBe("msg_0002")

    // ② A 登出之后用户用 BYOK 又聊了一轮(completed=6000),此刻没有令牌、没上报、游标不动。
    h.pagesRef.current = [
      {
        items: [
          ...engineMessages(),
          user("msg_0003", 5_990, "登出之后说的话"),
          assistant("msg_0004", 5_995, 6_000, "登出之后的回答", { providerID: "x-byok", model: "m", output: 2 }),
        ],
      },
    ]

    // ③ B 在同一台机器登录:账号标记换了;时间也往前走了。
    tag = "acct-B"
    h.nowRef.current = 9_000

    await h.uploader.onSessionIdle("ses_1")

    // 先断言请求数 —— 这一条就是缺陷本身:多出来的那一发,就是 A 登出之后说的话被
    // **B 的 bearer** 送进了 B 的账号。
    expect(h.archiveCalls).toHaveLength(1) // 还是第 ① 步那一次,没有新的
    // 机制:enabled_at 被重铸成「当下」(9000),于是 completed=6000 那一轮对 B 不在范围内。
    expect(h.cursor.enabledAt()).toBe(9_000)
    // 旧账号的会话游标一并丢掉 —— 它是 A 那条线上的坐标。
    expect(h.cursor.lastReported("ses_1")).toBeUndefined()
  })

  test("B 登录 → 本进程一次 idle 都没跑过 → 重启 → 第一次 idle **不得**发 A 的轮次(R2 MAJOR)", async () => {
    // R1 那版把判据放在进程内计数器上,于是这一整类窗口是开着的:B 登录之后应用就退出 /
    // 自动更新 / 崩溃了,新进程什么都没记下,而盘上那份游标仍属于 A ——
    // A 那些没上报成功的轮次(上报面故障期的积压)会被 B 的 bearer 发出、按 B 的 sub 落库。
    const h = harness({
      archiveResponses: [ok],
      identityTag: () => "acct-B", // 新进程一起来就是 B
      now: 9_000, // 重启发生在 A 那一轮完成(completed=5000)之后
      // 上一个进程留下的:A 的 enabled_at、A 的会话游标、A 的账号标记。
      seedCursorFile: {
        schema_version: 1,
        enabled_at: 1_000,
        sessions: { ses_other: "msg_9999" },
        identity_tag: "acct-A",
      },
    })
    await h.uploader.onSessionIdle("ses_1")

    // 缺陷本身:A 那一轮(completed=5000 > A 的 enabled_at=1000)被 B 的 bearer 发出去。
    expect(h.archiveCalls).toHaveLength(0)
    // 机制:开文件时就比出 tag 不同 ⇒ enabled_at 重铸成「当下」,旧账号的会话游标一并丢掉。
    expect(h.cursor.enabledAt()).toBe(9_000)
    expect(h.cursor.lastReported("ses_other")).toBeUndefined()
  })

  test("账号没变时不重铸:同一身份下 enabled_at 稳定,游标照常推进", async () => {
    const h = harness({ archiveResponses: [ok], identityTag: () => "acct-A", now: 1_000 })
    await h.uploader.onSessionIdle("ses_1")
    h.nowRef.current = 9_000
    expect(h.cursor.enabledAt()).toBe(1_000)
    expect(h.cursor.lastReported("ses_1")).toBe("msg_0002")
  })
})

describe("REQ-160 #1324 —— 不阻断对话 / 事件接线", () => {
  test("引擎读失败只记一行,不抛给调用方", async () => {
    const calls: Call[] = []
    const dir = tempDir()
    const logs: string[] = []
    const uploader = createChatArchiveUploader({
      awaitServer: async () => ({ url: ENGINE, username: null, password: null }),
      webBase: () => WEB,
      token: () => "archive-bearer",
      identityEpoch: () => 1,
      cursor: openChatArchiveCursor({ userDataPath: dir, now: () => 1 }),
      fetch: (async (input: string | URL | Request) => {
        const url = String(input)
        calls.push({ url })
        // 会话准入那一读放行(否则先卡在它上面,测不到消息列表这一读的失败路径)。
        if (url.startsWith(`${ENGINE}/api/session/`) && !url.includes("/message")) {
          return new Response(JSON.stringify({ data: { id: "ses_1", title: "t" } }), { status: 200 })
        }
        return new Response("nope", { status: 500 })
      }) as unknown as typeof fetch,
      sleep: async () => {},
      log: { info: (m) => logs.push(m), warn: (m) => logs.push(m) },
    })
    await expect(uploader.onSessionIdle("ses_1")).resolves.toBeUndefined()
    expect(logs.some((m) => m.includes("engine message read failed"))).toBe(true)
  })

  // `#1667`:OpenCode 2 不发 v1 的 `session.idle` / `session.status`;一轮结束是 `session.execution.succeeded|failed|interrupted`。
  // 真引擎上的同一件事(真执行事件唤醒、旧名字一条都不出现)在 engine-cases.test.ts。
  test("事件流上只有一轮结束的执行事件才触发上报;连接帧、开始事件、v1 的 session.idle 都不触发", async () => {
    const dir = tempDir()
    const archiveCalls: Call[] = []
    const engineReads: string[] = []
    let eventUrl = ""
    let posted: (() => void) | undefined
    const postedOnce = new Promise<void>((resolve) => {
      posted = resolve
    })
    let stop: (() => void) | undefined
    let eventStreamServed = 0

    const frames = [
      `data: ${JSON.stringify({ id: "e1", type: "server.connected", data: {} })}`,
      `data: ${JSON.stringify({ id: "e2", type: "session.execution.started", data: { sessionID: "ses_started" } })}`,
      `data: ${JSON.stringify({ directory: "/repo", payload: { type: "session.idle", properties: { sessionID: "ses_v1" } } })}`,
      `data: ${JSON.stringify({ id: "e3", type: "session.idle", data: { sessionID: "ses_v1_flat" } })}`,
      `data: ${JSON.stringify({ id: "e4", type: "session.execution.succeeded", data: { sessionID: "ses_1" }, location: { directory: "/repo" } })}`,
    ].join("\n\n")

    const uploader = createChatArchiveUploader({
      awaitServer: async () => ({ url: ENGINE, username: "opencode", password: "secret" }),
      webBase: () => WEB,
      token: () => "archive-bearer",
      identityEpoch: () => 1,
      cursor: openChatArchiveCursor({ userDataPath: dir, now: () => 1_000 }),
      fetch: (async (input: string | URL | Request, init?: RequestInit) => {
        const url = String(input instanceof Request ? input.url : input)
        if (url.startsWith(`${ENGINE}/api/event`)) {
          eventUrl = url
          eventStreamServed++
          if (eventStreamServed > 1) {
            stop?.()
            return new Response(new ReadableStream<Uint8Array>({ start: (c) => c.close() }))
          }
          return new Response(
            new ReadableStream<Uint8Array>({
              start: (c) => {
                c.enqueue(new TextEncoder().encode(`${frames}\n\n`))
                c.close()
              },
            }),
          )
        }
        if (url.startsWith(`${ENGINE}/api/session/`)) {
          engineReads.push(url)
          if (!url.includes("/message")) return new Response(JSON.stringify({ data: { id: "ses_1", title: "t" } }), { status: 200 })
          return new Response(JSON.stringify({ data: [...engineMessages()].reverse(), cursor: {} }), { status: 200 })
        }
        archiveCalls.push({ url, init, form: await new Request(url, init).formData() })
        posted?.()
        return ok()
      }) as unknown as typeof fetch,
      sleep: async () => {},
      log: { info: () => {}, warn: () => {} },
    })

    stop = uploader.start()
    await postedOnce
    stop()
    // 订阅时就只要三种结局事件
    expect(new URL(eventUrl).searchParams.getAll("types").sort()).toEqual(
      ["session.execution.failed", "session.execution.interrupted", "session.execution.succeeded"],
    )
    expect(archiveCalls).toHaveLength(1)
    const turn = JSON.parse(archiveCalls[0]!.form!.get("turn") as string) as { engine_session_id: string }
    expect(turn.engine_session_id).toBe("ses_1")
    // 只有 ses_1 被读过 —— 开始事件与 v1 名字的事件一个都没唤醒上报
    expect(engineReads.every((url) => url.includes("/api/session/ses_1"))).toBe(true)
  })
})

test("archive preflight preserves the 20MiB attachment and UTF-8 text boundaries without truncation", async () => {
  // Existing actual engine-message fixture, mutated only in its data/text fields.
  const bytes = Buffer.alloc(20 * 1024 * 1024, 1)
  const boundary = "你".repeat(Math.floor(262144 / 3)) + "a"
  const files = [{ data: bytes.toString("base64"), mime: "image/png", name: "boundary.png", source: { type: "inline" } }]
  const messages = [user("msg_0001", 4990, boundary, files), assistant("msg_0002", 4995, 5000, "reply")]
  const h = harness({ messages, archiveResponses: [ok] })
  await h.uploader.onSessionIdle("ses_1")
  expect(h.archiveCalls).toHaveLength(1)
  expect((h.archiveCalls[0]!.form!.get("attachment_0") as Blob).size).toBe(20971520)
  expect(JSON.parse(h.archiveCalls[0]!.form!.get("turn") as string).messages[0].text).toBe(boundary)
  for (const [text, data, code] of [[boundary + "a", files[0]!.data, "message_too_large"], [boundary, Buffer.alloc(20971521).toString("base64"), "attachment_too_large"]]) {
    const source = [user("msg_0001", 4990, text!, [{ ...files[0], data }]), messages[1]]
    const bad = harness({ messages: source, archiveResponses: [ok] })
    await bad.uploader.onSessionIdle("ses_1")
    expect(bad.archiveCalls).toHaveLength(0)
    expect(bad.logs.some((entry) => (entry.meta as { code?: string })?.code === code)).toBe(true)
    expect((source[0] as { text: string }).text).toBe(text!)
  }
})
