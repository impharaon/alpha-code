import { describe, expect, spyOn, test } from "bun:test"
import {
  INITIAL_LOCATION_PREWARM_TIMEOUT_MS,
  initialLocationPrewarmRequest,
  initialModelPrewarmRequest,
  prewarmInitialLocation,
} from "../../../ext/host/main/sidecar-location-prewarm"

describe("sidecar initial location prewarm", () => {
  const pathOf = (input: string | URL | Request) => new URL(input instanceof Request ? input.url : String(input)).pathname
  /** The Location's plugin inventory once its activation landed (#2000 item 21: the prewarm waits for it). */
  const activated = () => Response.json({ data: [{ id: "codepuppy-ext" }] })

  test("bounds the ready gate by the #857 startup budget", () => {
    expect(INITIAL_LOCATION_PREWARM_TIMEOUT_MS).toBe(2_000)
  })

  test("targets the real governed-provider and model V2 handlers for the exact directory", () => {
    const requests = [
      initialLocationPrewarmRequest("/Users/example/Alpha", "synthetic-password")!,
      initialModelPrewarmRequest("/Users/example/Alpha", "synthetic-password")!,
    ]
    expect(requests.map((request) => new URL(request.url).pathname)).toEqual([
      "/api/provider/codepuppy-internal-catalog-ready",
      "/api/model",
    ])
    for (const request of requests) {
      expect(request.method).toBe("GET")
      expect(request.headers.get("authorization")).toBe(
        `Basic ${Buffer.from("opencode:synthetic-password").toString("base64")}`,
      )
      expect(new URL(request.url).searchParams.get("location[directory]")).toBe("/Users/example/Alpha")
    }
  })

  // #2000 item 21: the governed marker appears once the Location's plugin activation lands, and the single-provider handler
  // (upstream packages/server/src/handlers/provider.ts) does not wait for it. Asked on the Location's first request it answered
  // 404 in 8 of 8 packaged runs (20261218T033156 … 071100, ~50 ms after the Location booted), so the model catalog was never
  // prewarmed. The fake engine keeps that order: the plugin inventory (the activation proof the ext check reads) is empty and the
  // marker is 404 until the activation lands 120 ms in.
  describe("waits for the Location's plugin activation, inside the same budget", () => {
    const engine = (activateAfterMs: number | undefined, pluginStatus = 200) => {
      let activated = false
      if (activateAfterMs !== undefined) setTimeout(() => (activated = true), activateAfterMs)
      const answered: string[] = []
      const app = {
        request(input: string | URL | Request) {
          const path = new URL(input instanceof Request ? input.url : String(input)).pathname
          const response =
            path === "/api/plugin"
              ? pluginStatus === 200 ? Response.json({ data: activated ? [{ id: "codepuppy-ext" }] : [] }) : new Response("unavailable", { status: pluginStatus })
              : path === "/api/model"
                ? Response.json({ data: [] })
                : new Response(activated ? "{}" : "Provider not found", { status: activated ? 200 : 404 })
          answered.push(`${path} ${response.status}`)
          return response
        },
      }
      return { app, answered }
    }

    test("the marker is asked once the activation landed, and the model catalog is prewarmed", async () => {
      const { app, answered } = engine(120)
      const result = await prewarmInitialLocation(app, "/Users/example/Alpha", { password: "synthetic-password" })
      expect(result).toEqual({ outcome: "ready", status: 200, durationMs: expect.any(Number) })
      expect(answered.filter((line) => !line.startsWith("/api/plugin "))).toEqual(["/api/provider/codepuppy-internal-catalog-ready 200", "/api/model 200"])
    })

    test("an activation that does not land within the budget is the budget's outcome, and the marker is not asked", async () => {
      const { app, answered } = engine(undefined)
      const result = await prewarmInitialLocation(app, "/Users/example/Alpha", { password: "synthetic-password", timeoutMs: 150 })
      expect(result).toEqual({ outcome: "timed-out", durationMs: expect.any(Number) })
      expect(answered.filter((line) => !line.startsWith("/api/plugin "))).toEqual([])
    })

    test("an engine that cannot report its plugins is unavailable with that status, and the marker is not asked", async () => {
      const { app, answered } = engine(0, 503)
      const result = await prewarmInitialLocation(app, "/Users/example/Alpha", { password: "synthetic-password" })
      expect(result).toEqual({ outcome: "unavailable", status: 503, durationMs: expect.any(Number) })
      expect(answered).toEqual(["/api/plugin 503"])
    })

    // Codex review of 86e9357844 (Minor): the poll waited a fixed interval whatever was left of the budget, so with a 20 ms
    // budget its second request went out at about 50 ms and was answered.
    test("no request is sent once the budget is spent", async () => {
      const sentAt: number[] = []
      const startedAt = Date.now()
      const result = await prewarmInitialLocation(
        {
          request() {
            sentAt.push(Date.now() - startedAt)
            return Response.json({ data: [] })
          },
        },
        "/Users/example/Alpha",
        { password: "synthetic-password", timeoutMs: 20 },
      )
      expect(result).toEqual({ outcome: "timed-out", durationMs: expect.any(Number) })
      expect(sentAt.filter((at) => at > 20 + 3)).toEqual([])
    })

    // Codex review of 86e9357844 (Minor): the engine's HTTP handler answers a request whose signal was aborted with 499 rather
    // than throwing. When that abort is the prewarm's own budget, the outcome is the budget's (timed-out), whichever request
    // was in flight — not "unavailable 499".
    test("its own cancellation answered as 499 is the budget's outcome, whichever request was in flight", async () => {
      const cancelledAs499 = (input: string | URL | Request) =>
        new Promise<Response>((resolve) => {
          const signal = (input as Request).signal
          signal.addEventListener("abort", () => resolve(new Response(null, { status: 499 })), { once: true })
        })
      const inFlight = (hanging: string) => ({
        request(input: string | URL | Request) {
          const path = pathOf(input)
          if (path === hanging) return cancelledAs499(input)
          return path === "/api/plugin" ? activated() : Response.json({ data: [] })
        },
      })
      const outcomes = []
      for (const hanging of ["/api/plugin", "/api/provider/codepuppy-internal-catalog-ready", "/api/model"])
        outcomes.push([hanging, (await prewarmInitialLocation(inFlight(hanging), "/Users/example/Alpha", { password: "synthetic-password", timeoutMs: 50 })).outcome])
      expect(outcomes).toEqual([
        ["/api/plugin", "timed-out"],
        ["/api/provider/codepuppy-internal-catalog-ready", "timed-out"],
        ["/api/model", "timed-out"],
      ])
    })
  })

  test("rejects a relative directory before the server app is called", async () => {
    let calls = 0
    const result = await prewarmInitialLocation(
      {
        request() {
          calls++
          return new Response(null, { status: 200 })
        },
      },
      "relative/Alpha",
      { password: "synthetic-password" },
    )
    expect(result).toEqual({ outcome: "invalid-directory", durationMs: expect.any(Number) })
    expect(calls).toBe(0)
  })

  test("starts the in-process request without waiting for socket listen", async () => {
    let resolve!: (response: Response) => void
    const pending = new Promise<Response>((done) => (resolve = done))
    const paths: string[] = []
    const warming = prewarmInitialLocation(
      {
        request(input) {
          paths.push(pathOf(input))
          return paths.length === 1 ? pending : new Response("[]", { status: 200 })
        },
      },
      "/Users/example/Alpha",
      { password: "synthetic-password" },
    )
    expect(paths).toEqual(["/api/plugin"])
    resolve(activated())
    expect(await warming).toEqual({ outcome: "ready", status: 200, durationMs: expect.any(Number) })
    expect(paths).toEqual(["/api/plugin", "/api/provider/codepuppy-internal-catalog-ready", "/api/model"])
  })

  test("reports a non-ready marker response without retrying or failing open", async () => {
    let calls = 0
    let consumed = false
    const result = await prewarmInitialLocation(
      {
        request(input) {
          if (pathOf(input) === "/api/plugin") return activated()
          calls++
          const response = new Response("marker-not-ready", { status: 404 })
          const read = response.arrayBuffer.bind(response)
          response.arrayBuffer = async () => {
            consumed = true
            return read()
          }
          return response
        },
      },
      "/Users/example/Alpha",
      { password: "synthetic-password" },
    )
    expect(result).toEqual({ outcome: "unavailable", status: 404, durationMs: expect.any(Number) })
    expect(calls).toBe(1)
    expect(consumed).toBe(true)
  })

  test("reports a non-ready model response only after the governed marker succeeds", async () => {
    let calls = 0
    const result = await prewarmInitialLocation(
      {
        request(input) {
          if (pathOf(input) === "/api/plugin") return activated()
          calls++
          return new Response(null, { status: calls === 1 ? 200 : 503 })
        },
      },
      "/Users/example/Alpha",
      { password: "synthetic-password" },
    )
    expect(result).toEqual({ outcome: "unavailable", status: 503, durationMs: expect.any(Number) })
    expect(calls).toBe(2)
  })

  // #881 的反向闸:这条喂的是**抛异常**的 app(不是超时)。新增的 timed-out 分支若把两件事
  // 合并回去,这条当场红 —— 它证明新分支没有吞掉旧分类。
  test("contains request failure as a diagnostic result", async () => {
    const result = await prewarmInitialLocation(
      {
        request() {
          throw new Error("injected prewarm failure")
        },
      },
      "/Users/example/Alpha",
      { password: "synthetic-password" },
    )
    expect(result).toEqual({
      outcome: "failed",
      error: "injected prewarm failure",
      durationMs: expect.any(Number),
    })
  })

  test("#881 硬顶到期与『请求自己炸了』是两个可观察结局,且每格都带实测耗时", async () => {
    // `#1300`:耗时用**注入的时钟**量,判据是精确值,不再是墙钟上下界(原上界 1_000ms 在满载下会
    // 假红;原下界只证得了「不是写死 0」)。夹具在请求里推进时钟 ⇒ 写死 0 / 写死大常量 / 量错区间都红。
    let clock = 0
    const now = () => clock
    // 墙钟停住:硬顶只由它自己的定时器到期。否则机器卡住 20ms,请求还没发出预算就算用完,量到的是 0。
    const wall = spyOn(Date, "now").mockReturnValue(Date.now())
    // ① 是**我们自己的硬顶**把它掐了。旧实现把这一格折进 `{outcome:"failed", error:"…timed out"}`
    //    的自由文本 ⇒ 打包证据里「ready 是等满硬顶照发的」不可判,而那是归因要问的第一个问题。
    const timedOut = await prewarmInitialLocation(
      {
        request(input) {
          const signal = (input as Request).signal
          return new Promise<Response>((_, reject) => {
            signal.addEventListener(
              "abort",
              () => {
                clock += 20
                reject(signal.reason)
              },
              { once: true },
            )
          })
        },
      },
      "/Users/example/Alpha",
      { password: "synthetic-password", timeoutMs: 20, now },
    ).finally(() => wall.mockRestore())
    expect(timedOut.outcome).toBe("timed-out")
    // 折回 failed 的实现在这里红两次:outcome 变了,而且它会带上自由文本 error。
    expect("error" in timedOut).toBe(false)
    // 耗时是从注入时钟量出来的:硬顶那一刻时钟推进了 20 ⇒ 恰好 20。
    expect(timedOut.durationMs).toBe(20)

    // ② 成功路径同样带耗时 —— 只在失败时带,打包全绿那一次反而无从归因(T7 样本 1 正是那格:
    //    prewarm 早早收场、ready 照发,目录再过 13.8s 才收敛)。
    clock = 0
    const readyAt = await prewarmInitialLocation(
      {
        async request(input) {
          clock += 40
          return pathOf(input) === "/api/plugin" ? activated() : new Response(null, { status: 200 })
        },
      },
      "/Users/example/Alpha",
      { password: "synthetic-password", now },
    )
    expect(readyAt.outcome).toBe("ready")
    // 插件清单 + marker + model 三次请求各推进 40 ⇒ 恰好 120;恒量 durationMs=0 或写死常量的实现在这里红。
    expect(readyAt.durationMs).toBe(120)
  })
})
