import { expect, mock, test } from "bun:test"

let base = ""
mock.module("./codepuppy-endpoints", () => ({ resolveEndpoints: () => ({ cloud: base }) }))
mock.module("./codepuppy-auth", () => ({ getAccessToken: () => "sse-route-sentinel", getAuthIdentityTag: () => "identity-a" }))
mock.module("./logging", () => ({ getLogger: () => ({ log: () => {}, warn: () => {}, error: () => {} }) }))
mock.module("./codepuppy-contract-health", () => ({ reportContractFailure: () => {} }))
const { subscribeCloudJobEvents } = await import("./codepuppy-cloud-events")
const { setMainOutboundFetch } = await import("./main-outbound")

test("bounded SSE reconnect takes the new endpoint and the original nonnumeric Last-Event-ID", async () => {
  // Payload provenance: the pinned platform producer status fixture; event names/id grammar from
  // the existing codepuppy-cloud-events.test.ts consumer inputs. No production request is made.
  const payload = (await Bun.file(new URL("../../../codepuppy-contracts-consumer/vendor/alpha-platform/contracts/v1/fixtures/producer/cloud-job-status.json", import.meta.url)).json()).value
  const hits: Array<{ route: string; cursor: string | null; authorization: string | null; path: string }> = []
  const response = (route: string, request: Request) => {
    hits.push({ route, cursor: request.headers.get("last-event-id"), authorization: request.headers.get("authorization"), path: new URL(request.url).pathname })
    return new Response(`id:evt_abc\nevent:${hits.length === 1 ? "job.running" : "job.completed"}\ndata:${JSON.stringify(payload)}\n\n`, { headers: { "content-type": "text/event-stream" } })
  }
  const direct = Bun.serve({ hostname: "127.0.0.1", port: 0, fetch: (request) => response("direct", request) })
  const preferred = Bun.serve({ hostname: "127.0.0.1", port: 0, fetch: (request) => {
    base = direct.url.origin
    return response("preferred", request)
  } })
  base = preferred.url.origin
  const events: string[] = []
  const done = Promise.withResolvers<void>()
  const stop = subscribeCloudJobEvents("job_test_0001", (event) => {
    events.push(event.event)
    if (event.event === "job.completed") done.resolve()
  })
  try {
    await Promise.race([done.promise, new Promise((_, reject) => setTimeout(() => reject(new Error("SSE did not finish")), 30_000).unref())])
    expect(hits.map((hit) => hit.route)).toEqual(["preferred", "direct"])
    expect(hits.map((hit) => hit.cursor)).toEqual([null, "evt_abc"])
    expect(hits.map((hit) => hit.authorization)).toEqual(["Bearer sse-route-sentinel", "Bearer sse-route-sentinel"])
    expect(new Set(hits.map((hit) => hit.path)).size).toBe(1)
    expect(events).toEqual(["job.running", "job.completed"])
  } finally {
    stop()
    preferred.stop(true)
    direct.stop(true)
  }
})

// `#1894`: the stream-level recovery. Status bodies are the pinned platform producer fixtures; the oversized-frame signal is
// the gateway's own shape (alpha-platform packages/gateway/src/routes/cloud-jobs.ts: `event: job.stream_error`, data
// `{"code":"frame_too_large","limit_bytes":…}`, no `id:`, then the stream closes). No production request is made.
const producer = async (name: string) =>
  (await Bun.file(new URL(`../../../codepuppy-contracts-consumer/vendor/alpha-platform/contracts/v1/fixtures/producer/${name}.json`, import.meta.url)).json()).value

/** One cloud host: `/events` answers with `stream`, the job status path with `status`; every request is counted. */
function cloudHost(stream: () => Response, status: () => Response) {
  const hits = { events: 0, status: 0 }
  const server = Bun.serve({
    hostname: "127.0.0.1",
    port: 0,
    fetch: (request) => {
      if (new URL(request.url).pathname.endsWith("/events")) {
        hits.events++
        return stream()
      }
      hits.status++
      return status()
    },
  })
  base = server.url.origin
  return { server, hits }
}

const sse = (body: string) => () => new Response(body, { headers: { "content-type": "text/event-stream" } })
const json = (value: unknown) => () => Response.json(value)

/**
 * Subscribe and wait until `until` holds or `ms` passes. The subscription stays open: a retry the consumer starts after its last
 * event must still be able to happen during the caller's observation window, so the caller unsubscribes only in `finally`.
 */
async function watch(ms: number, until: (events: Array<{ event: string; data: unknown; id?: string }>) => boolean = () => false) {
  const events: Array<{ event: string; data: unknown; id?: string }> = []
  const settled = Promise.withResolvers<void>()
  const timer = setTimeout(() => settled.resolve(), ms)
  const stop = subscribeCloudJobEvents("job_fixture1", (event) => {
    events.push(event)
    if (until(events)) settled.resolve()
  })
  await settled.promise
  clearTimeout(timer)
  return { events, stop }
}

test("#1894 job.stream_error (no id) asks the job status once; a terminal status ends the stream with that event, scrubbed", async () => {
  const completed = await producer("cloud-job-status")
  const { server, hits } = cloudHost(
    sse('id:evt_1\nevent:job.running\ndata:{"phase":"exec","r2Key":"jobs/internal/key"}\n\nevent:job.stream_error\ndata:{"code":"frame_too_large","limit_bytes":65536}\n\n'),
    json({ ...completed, result: { summary: "ok", base64: "QUJD" } }),
  )
  let stop = () => {}
  try {
    const watched = await watch(1_000, (seen) => seen.some((event) => event.event === "job.completed"))
    stop = watched.stop
    await Bun.sleep(300) // still subscribed: a reconnect after the terminal status would land here
    expect(hits).toEqual({ events: 1, status: 1 })
    const events = watched.events
    expect(events.map((event) => event.event)).toEqual(["job.running", "job.completed"])
    expect(events[0]!.data).toEqual({ phase: "exec" })
    expect((events[1]!.data as { job_id?: unknown }).job_id).toBe("job_fixture1")
    expect((events[1]!.data as { result?: unknown }).result).toEqual({ summary: "ok" })
  } finally {
    stop()
    server.stop(true)
  }
})

test("#1894 sse_frame_too_large with a non-terminal status backs off instead of reconnecting at once", async () => {
  const cancelling = await producer("cloud-job-status-cancelling")
  const { server, hits } = cloudHost(sse('event:job.stream_error\ndata:{"code":"sse_frame_too_large","limit_bytes":65536}\n\n'), json(cancelling))
  let stop = () => {}
  try {
    const watched = await watch(300) // still subscribed when asserted: an immediate reconnect would already be counted
    stop = watched.stop
    expect(hits).toEqual({ events: 1, status: 1 })
    expect(watched.events).toEqual([{ event: "job.snapshot", data: cancelling }])
  } finally {
    stop()
    server.stop(true)
  }
})

for (const status of [403, 410])
  test(`#1894 HTTP ${status} on the event stream is final: one error event, no retry`, async () => {
    const { server, hits } = cloudHost(() => new Response("refused", { status }), json({}))
    let stop = () => {}
    try {
      const watched = await watch(1_200, (seen) => seen.some((event) => event.event === "error"))
      stop = watched.stop
      await Bun.sleep(1_100) // still subscribed and longer than the first backoff step (≤ 1 s), so a retry would have happened
      expect(hits).toEqual({ events: 1, status: 0 })
      expect(watched.events).toEqual([{ event: "error", data: { status } }])
    } finally {
      stop()
      server.stop(true)
    }
  })

// R1 Major 7(#1898):事件流与 main 其它出网同一条传输(全路径代理继承);组合根装了它,SSE 就不得绕过去用裸全局 fetch。
test("the event stream goes through main's outbound transport", async () => {
  const { server, hits } = cloudHost(sse(`id:evt_1\nevent:job.completed\ndata:${JSON.stringify(await producer("cloud-job-status"))}\n\n`), json({}))
  const through: string[] = []
  setMainOutboundFetch(((input, init) => {
    through.push(new URL(String(input instanceof Request ? input.url : input)).pathname)
    return fetch(input, init)
  }) as typeof fetch)
  let stop = () => {}
  try {
    const watched = await watch(2_000, (seen) => seen.some((event) => event.event === "job.completed"))
    stop = watched.stop
    expect(watched.events.map((event) => event.event)).toEqual(["job.completed"])
    expect(hits.events).toBe(1)
    expect(through).toEqual(["/v1/cloud/jobs/job_fixture1/events"])
  } finally {
    stop()
    setMainOutboundFetch(((input, init) => fetch(input, init)) as typeof fetch)
    server.stop(true)
  }
})
