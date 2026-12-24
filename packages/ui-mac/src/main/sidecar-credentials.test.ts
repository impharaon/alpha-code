// DESIGN-stored-credentials-fence §4.2:主进程 ↔ sidecar 凭据消息的合同、sidecar 侧请求方与 main 侧应答。值都是一眼可辨的假值。
import { describe, expect, test, vi } from "bun:test"
import { __resetCodePuppyCredentialsForTests, codepuppyCredential } from "@opencode/util/codepuppy-credentials"
import {
  CREDENTIALS_PULL_TIMEOUT_MS,
  answerCredentialsMessage,
  attachCredentialPublication,
  createCredentialRecovery,
  createCredentialRequester,
  credentialStoreWritten,
  credentialsPublished,
  parseCredentialsMessage,
  parseCredentialsSidecarMessage,
  publishAcknowledged,
  type CredentialsMessage,
} from "../../../ext/host/main/sidecar-credentials"

const TABLE = { "/u/codepuppy-secrets/CODEPUPPY_API_KEY": { value: "FAKE-A", use: { kind: "inline" as const } } }

describe("合同", () => {
  test("main → sidecar:推送、回复表、回复错误三种形状;其余(坏表、多键、坏 id)⇒ undefined", () => {
    expect(parseCredentialsMessage({ type: "credentials", credentials: TABLE })).toEqual({ type: "credentials", credentials: TABLE })
    expect(parseCredentialsMessage({ type: "credentials", id: 2, credentials: {} })).toEqual({ type: "credentials", id: 2, credentials: {} })
    expect(parseCredentialsMessage({ type: "credentials", id: 2, error: "x" })).toEqual({ type: "credentials", id: 2, error: "x" })
    for (const bad of [
      { type: "credentials" },
      { type: "credentials", credentials: { "relative": { value: "FAKE-A", use: { kind: "inline" } } } },
      { type: "credentials", id: 0, credentials: {} },
      { type: "credentials", id: 1.5, credentials: {} },
      { type: "credentials", id: 2, credentials: {}, error: "x" },
      { type: "credentials", credentials: {}, extra: 1 },
      { type: "other", credentials: {} },
      { type: "credentials", revision: 0, credentials: {} },
      { type: "credentials", revision: 2.5, credentials: {} },
      { type: "credentials", revision: 2, id: 2, credentials: {} },
    ])
      expect(parseCredentialsMessage(bad)).toBeUndefined()
    // secrets design v3.6 §4.3.2: the acknowledged whole-table push
    expect(parseCredentialsMessage({ type: "credentials", revision: 3, credentials: TABLE })).toEqual({ type: "credentials", revision: 3, credentials: TABLE })
  })

  test("sidecar → main:request / unavailable;别的交还接收链", () => {
    expect(parseCredentialsSidecarMessage({ type: "credentials.request", id: 1 })).toEqual({ type: "credentials.request", id: 1 })
    expect(parseCredentialsSidecarMessage({ type: "credentials.unavailable", id: 1 })).toEqual({ type: "credentials.unavailable", id: 1 })
    for (const other of [{ type: "write-probe-result", id: 1 }, { type: "credentials.request", id: "1" }, { type: "credentials.request", id: 1, x: 1 }, null])
      expect(parseCredentialsSidecarMessage(other)).toBeUndefined()
  })
})

describe("sidecar 侧请求方", () => {
  test("每次 pull 各发一个请求、只认自己那个 id(不合并、不复用在途回复);已结束的 id 再来的回复不发布", async () => {
    const posted: Array<{ type: string; id: number }> = []
    const logged: string[] = []
    const requester = createCredentialRequester((message) => void posted.push(message), (line) => void logged.push(line))
    const first = requester.pull()
    const second = requester.pull()
    expect(posted).toEqual([{ type: "credentials.request", id: 1 }, { type: "credentials.request", id: 2 }])
    const newer = { "/u/codepuppy-secrets/X": { value: "FAKE-new", use: { kind: "inline" as const } } }
    requester.receive({ type: "credentials", id: 1, credentials: TABLE })
    requester.receive({ type: "credentials", id: 2, credentials: newer })
    expect(await first).toEqual(TABLE)
    expect(await second).toEqual(newer)
    requester.receive({ type: "credentials", id: 1, credentials: newer })
    expect(logged).toEqual(["Code Puppy credentials: reply 1 arrived after its pull ended — not published"])
  })

  test("比它新的请求的回复已经先到 ⇒ 旧回复不发布,那次拉取以错误结束(表不倒退)", async () => {
    const logged: string[] = []
    const requester = createCredentialRequester(() => {}, (line) => void logged.push(line))
    const first = requester.pull()
    const second = requester.pull()
    const newer = { "/u/codepuppy-secrets/X": { value: "FAKE-new", use: { kind: "inline" as const } } }
    requester.receive({ type: "credentials", id: 2, credentials: newer })
    requester.receive({ type: "credentials", id: 1, credentials: TABLE })
    expect(await second).toEqual(newer)
    await expect(first).rejects.toThrow("superseded by a newer reply")
    expect(logged).toEqual(["Code Puppy credentials: reply 1 arrived after the reply to a newer pull — not published"])
  })

  test("主进程回错误 ⇒ 以错误结束,不带值", async () => {
    const requester = createCredentialRequester(() => {}, () => {})
    const pulling = requester.pull()
    requester.receive({ type: "credentials", id: 1, error: "credential table unavailable" })
    await expect(pulling).rejects.toThrow("Code Puppy credentials: the main process could not read the credential table")
  })

  test("close() ⇒ 在途的以错误结束,之后的 pull 立刻以错误结束;发送抛 ⇒ 以错误结束", async () => {
    const requester = createCredentialRequester(() => {}, () => {})
    const pulling = requester.pull()
    requester.close("sidecar stopping")
    await expect(pulling).rejects.toThrow("channel closed (sidecar stopping)")
    await expect(requester.pull()).rejects.toThrow("channel closed (sidecar stopping)")
    const broken = createCredentialRequester(() => {
      throw new Error("port gone")
    }, () => {})
    await expect(broken.pull()).rejects.toThrow("the request could not be sent")
  })

  test(`${CREDENTIALS_PULL_TIMEOUT_MS} ms 没有回复 ⇒ 以错误结束并发 credentials.unavailable;之后迟到的回复不发布`, async () => {
    const posted: Array<{ type: string; id: number }> = []
    const requester = createCredentialRequester((message) => void posted.push(message), () => {})
    const started = Date.now()
    await expect(requester.pull()).rejects.toThrow("no reply from the main process")
    expect(Date.now() - started).toBeGreaterThanOrEqual(CREDENTIALS_PULL_TIMEOUT_MS - 50)
    expect(posted).toEqual([{ type: "credentials.request", id: 1 }, { type: "credentials.unavailable", id: 1 }])
  }, CREDENTIALS_PULL_TIMEOUT_MS + 5_000)
})

// ② 审查第 8 条(核实):sidecar 主线程被阻塞超过 10 秒后,Node 的事件循环先跑到期的计时器、再处理已经排在端口上的消息(本机实测:node 先计时器、
// bun 先消息)。计时器先让一次路(setImmediate)再判超时,已到的回复就先被处理,不会误发 credentials.unavailable、误触发重启。
test("超时的计时器先跑、已排在端口上的回复紧随其后 ⇒ 回复照常收下,不发 credentials.unavailable", async () => {
  vi.useFakeTimers()
  try {
    const posted: Array<{ type: string; id: number }> = []
    let deliver: () => void = () => {}
    const requester = createCredentialRequester((message) => {
      posted.push(message)
      if (message.type === "credentials.request") deliver = () => requester.receive({ type: "credentials", id: message.id, credentials: TABLE })
    }, () => {})
    const pulling = requester.pull()
    vi.advanceTimersByTime(CREDENTIALS_PULL_TIMEOUT_MS) // Node's order after a long block: the due timer runs first …
    deliver() // … then the reply that was already queued on the port
    vi.runAllTimers()
    expect(await pulling).toEqual(TABLE)
    expect(posted).toEqual([{ type: "credentials.request", id: 1 }])
  } finally {
    vi.useRealTimers()
  }
})

// DESIGN-v033-core-reliability §4.6(修订 DESIGN-stored-credentials-fence §4.2 的恢复路径):拉取超时 / 读表失败不再重启引擎,改走恢复。
describe("main 侧应答", () => {
  const deps = (table: () => typeof TABLE) => {
    const posted: CredentialsMessage[] = []
    const recoveries: string[] = []
    const logged: string[] = []
    return { posted, recoveries, logged, deps: { table, post: (message: CredentialsMessage) => void posted.push(message), recover: (reason: "pull-timeout" | "table-unreadable") => void recoveries.push(reason), log: (line: string) => void logged.push(line) } }
  }
  test("request ⇒ 同步回复整表;unavailable ⇒ 恢复(pull-timeout),不重启;别的消息不处理", () => {
    const d = deps(() => TABLE)
    expect(answerCredentialsMessage({ type: "credentials.request", id: 4 }, d.deps)).toBe(true)
    expect(d.posted).toEqual([{ type: "credentials", id: 4, credentials: TABLE }])
    expect(answerCredentialsMessage({ type: "credentials.unavailable", id: 5 }, d.deps)).toBe(true)
    expect(d.recoveries).toEqual(["pull-timeout"])
    expect(d.logged.join("\n")).not.toContain("restart")
    expect(answerCredentialsMessage({ type: "write-probe-result", id: 1 }, d.deps)).toBe(false)
  })
  test("建表抛 ⇒ 回 error(不含值、不含路径)并恢复(table-unreadable),不重启", () => {
    const d = deps(() => {
      throw new Error("ENOTDIR: /u/codepuppy-mcp-secrets")
    })
    expect(answerCredentialsMessage({ type: "credentials.request", id: 6 }, d.deps)).toBe(true)
    expect(d.posted).toEqual([{ type: "credentials", id: 6, error: "credential table unavailable" }])
    expect(d.recoveries).toEqual(["table-unreadable"])
  })
})

describe("凭据恢复(推表等回执,再请求非强制重载)", () => {
  const recovery = (push: () => Promise<void>) => {
    const reloads: string[] = []
    const waits: number[] = []
    const wakes: Array<() => void> = []
    const r = createCredentialRecovery({
      push,
      requestReload: (reason) => void reloads.push(reason),
      log: () => {},
      wait: (ms, wake) => { waits.push(ms); return new Promise<void>((resolve) => { wakes.push(resolve); wake.addEventListener("abort", () => resolve(), { once: true }) }) },
    })
    return { r, reloads, waits, next: () => wakes.shift()?.() }
  }
  const turns = async () => { for (let turn = 0; turn < 5; turn++) await new Promise<void>((resolve) => setImmediate(resolve)) }

  test("pull-timeout:推一次整表,回执到了才请求重载;在途时再来的合并成同一次", async () => {
    let ack!: () => void
    let pushes = 0
    const d = recovery(() => { pushes++; return new Promise<void>((resolve) => { ack = resolve }) })
    d.r.recover("pull-timeout")
    d.r.recover("pull-timeout")
    d.r.recover("table-unreadable")
    await turns()
    expect(pushes).toBe(1)
    expect(d.reloads).toEqual([])
    ack()
    await d.r.settled()
    expect(d.reloads).toEqual(["pull-timeout"])
    d.r.recover("pull-timeout")
    await turns()
    expect(pushes).toBe(2)
  })

  test("table-unreadable:读不出就按 1 秒起倍增、封顶拉取上限的退避重试,成功后才请求重载", async () => {
    let failures = 6
    const d = recovery(async () => { if (failures-- > 0) throw new Error("credential table unavailable") })
    d.r.recover("table-unreadable")
    for (let i = 0; i < 6; i++) { await turns(); d.next() }
    await d.r.settled()
    expect(d.waits).toEqual([1_000, 2_000, 4_000, 8_000, CREDENTIALS_PULL_TIMEOUT_MS, CREDENTIALS_PULL_TIMEOUT_MS])
    expect(d.reloads).toEqual(["table-unreadable"])
  })

  test("等待重试时有凭据写入 ⇒ 立即再试一次", async () => {
    let failures = 1
    const d = recovery(async () => { if (failures-- > 0) throw new Error("credential table unavailable") })
    d.r.recover("table-unreadable")
    await turns()
    expect(d.waits).toEqual([1_000])
    credentialStoreWritten()
    await d.r.settled()
    expect(d.reloads).toEqual(["table-unreadable"])
  })

  test("这一代结束(close)⇒ 不再重试、不请求重载", async () => {
    const d = recovery(async () => { throw new Error("credential table unavailable") })
    d.r.recover("table-unreadable")
    await turns()
    d.r.close()
    await d.r.settled()
    expect(d.reloads).toEqual([])
    d.r.recover("pull-timeout")
    await d.r.settled()
    expect(d.waits).toEqual([1_000])
  })

  test("只推这一代:push 带新 revision 发整表,回执结清;读表抛 ⇒ 以错误结束、不发、不记在途", async () => {
    const posted: CredentialsMessage[] = []
    const port = attachCredentialPublication({ table: () => TABLE, post: (message) => void posted.push(message) })
    let readable = true
    const flaky = attachCredentialPublication({ table: () => { if (!readable) throw new Error("ENOTDIR: /u/secret"); return TABLE }, post: (message) => void posted.push(message) })
    try {
      const pushed = port.push()
      expect(posted).toHaveLength(1)
      expect(port.receive({ type: "credentials.published", revision: (posted[0] as { revision: number }).revision })).toBe(true)
      await pushed
      readable = false
      await expect(flaky.push()).rejects.toThrow("credential table unavailable")
      expect(posted).toHaveLength(1)
      expect(await Promise.race([credentialsPublished().then(() => "done"), turns().then(() => "pending")])).toBe("done")
    } finally {
      port.detach()
      flaky.detach()
    }
  })
})

// secrets design v3.6 §4.3.2: a value written to a store is registered once the sidecar acknowledged the table holding it.
describe("写盘后有回执的整表推送", () => {
  const settled = async (promise: Promise<unknown>) => {
    let done = false
    void promise.then(() => (done = true))
    for (let turn = 0; turn < 5; turn++) await new Promise<void>((resolve) => setImmediate(resolve))
    return done
  }
  const generation = (table = () => TABLE) => {
    const posted: CredentialsMessage[] = []
    const port = attachCredentialPublication({ table, post: (message) => void posted.push(message) })
    return { posted, port }
  }

  test("没有在场的一代 ⇒ 写盘什么都不发,等待立即结束", async () => {
    credentialStoreWritten()
    expect(await settled(credentialsPublished())).toBe(true)
  })

  test("在场的一代:每次写盘带新 revision 发现建的整表;等待直到回执,回执 r 结清 r 及之前的推送;别的消息交还接收链", async () => {
    const { posted, port } = generation()
    try {
      credentialStoreWritten()
      credentialStoreWritten()
      expect(posted.map((message) => ({ ...message, revision: undefined }))).toEqual([
        { type: "credentials", revision: undefined, credentials: TABLE },
        { type: "credentials", revision: undefined, credentials: TABLE },
      ])
      const [first, second] = posted.map((message) => (message as { revision: number }).revision)
      expect(second! > first! && first! > 0).toBe(true)
      const waiting = credentialsPublished()
      expect(await settled(waiting)).toBe(false)
      expect(port.receive({ type: "credentials.request", id: 1 })).toBe(false)
      expect(port.receive({ type: "credentials.published", revision: second, extra: 1 })).toBe(false)
      expect(port.receive({ type: "credentials.published", revision: second })).toBe(true)
      expect(await settled(waiting)).toBe(true)
    } finally {
      port.detach()
    }
  })

  test("那一代退出 ⇒ 在途的等待收尾;发送抛 ⇒ 按退出处理,之后的写盘不再发给它", async () => {
    const exiting = generation()
    credentialStoreWritten()
    const waiting = credentialsPublished()
    exiting.port.detach()
    expect(await settled(waiting)).toBe(true)
    let sends = 0
    const broken = attachCredentialPublication({ table: () => TABLE, post: () => { sends++; throw new Error("channel closed") } })
    try {
      credentialStoreWritten()
      expect(await settled(credentialsPublished())).toBe(true)
      credentialStoreWritten()
      expect(sends).toBe(1)
    } finally {
      broken.detach()
    }
  })

  // #1919 R1:读不出整表是这一次写盘的事,不是那一代退出 —— 同 push() 的口径:不发、不记在途,它留在登记里。
  test("读表抛 ⇒ 这次写盘不发、不记在途,这一代仍在:下一次写盘照常发给它", async () => {
    let readable = false
    const { posted, port } = generation(() => {
      if (!readable) throw new Error("ENOTDIR: /u/secret")
      return TABLE
    })
    try {
      credentialStoreWritten()
      expect(posted).toEqual([])
      expect(await settled(credentialsPublished())).toBe(true)
      readable = true
      credentialStoreWritten()
      expect(posted).toMatchObject([{ type: "credentials", credentials: TABLE }])
      expect(await settled(credentialsPublished())).toBe(false)
      expect(port.receive({ type: "credentials.published", revision: (posted[0] as { revision: number }).revision })).toBe(true)
      expect(await settled(credentialsPublished())).toBe(true)
    } finally {
      port.detach()
    }
  })

  test("sidecar 侧:先发布整表,再在同一处理函数里回执", () => {
    try {
      const replies: unknown[] = []
      publishAcknowledged({ type: "credentials", revision: 7, credentials: TABLE }, (reply) => {
        replies.push({ ...reply, published: codepuppyCredential("/u/codepuppy-secrets/CODEPUPPY_API_KEY") })
      })
      expect(replies).toEqual([{ type: "credentials.published", revision: 7, published: "FAKE-A" }])
    } finally {
      __resetCodePuppyCredentialsForTests()
    }
  })
})

// Integration: independent publications use the production ACK ledger, not a shared last-writer port.
test("credential writes multicast to both purposes and an exiting automation cannot settle interactive acknowledgements", async () => {
  const interactive: CredentialsMessage[] = [], automation: CredentialsMessage[] = []
  const first = attachCredentialPublication({ table: () => TABLE, post: message => { interactive.push(message) } })
  const second = attachCredentialPublication({ table: () => TABLE, post: message => { automation.push(message) } })
  try {
    credentialStoreWritten()
    expect(interactive).toHaveLength(1)
    expect(automation).toHaveLength(1)
    let done = false
    const waiting = credentialsPublished().then(() => { done = true })
    second.detach()
    await new Promise<void>(resolve => setImmediate(resolve))
    expect(done).toBe(false)
    first.receive({ type: "credentials.published", revision: (interactive[0] as { revision: number }).revision })
    await waiting
    credentialStoreWritten()
    expect(interactive).toHaveLength(2)
    expect(automation).toHaveLength(1)
  } finally { first.detach(); second.detach() }
})
