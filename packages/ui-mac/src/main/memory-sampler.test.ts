// #2000: the minute memory sample splits Electron's processes by kind and counts what the engine started. The process
// table rows are in the format `ps -A -o pid=,ppid=,rss=` prints on macOS (right-aligned columns, KiB).
import { expect, test } from "bun:test"
import { memorySample, startMemorySampler } from "./memory-sampler"

// Utility rows as Electron 42.3.3's app.getAppMetrics() reports them (captured 2026-12-18 from a utilityProcess.fork with
// serviceName "opencode server"): the fork's serviceName comes back as `name`; `serviceName` is the mojo service. Red on
// 6f7df44e8b, which matched `serviceName` — every one of 6,971 recorded samples had engineMb 0 and engineChildren 0.
const metrics = [
  { pid: 100, type: "Browser", memory: { workingSetSize: 204_800 } },
  { pid: 101, type: "Tab", memory: { workingSetSize: 409_600 } },
  { pid: 102, type: "GPU", memory: { workingSetSize: 102_400 } },
  { pid: 103, type: "Utility", name: "Network Service", serviceName: "network.mojom.NetworkService", memory: { workingSetSize: 20_480 } },
  { pid: 200, type: "Utility", name: "opencode server", serviceName: "node.mojom.NodeService", memory: { workingSetSize: 512_000 } },
]
const table = [
  "    1     0  22672",
  "  100     1 204800",
  "  200   100 512000",
  "  300   200 307200", // a connector the engine started
  "  301   300  51200", // its helper
  "  302   200 102400", // another connector
  "  400   103  10240", // not the engine's
  "",
].join("\n")

test("#2000 a memory sample: Electron processes by kind, and the engine's descendants from the process table", () => {
  expect(memorySample(metrics, "opencode server", table)).toEqual({
    mainMb: 200,
    rendererMb: 400,
    gpuMb: 100,
    engineMb: 500,
    otherMb: 20,
    engineChildren: 3,
    engineChildrenMb: 450,
  })
  expect(memorySample(metrics, "opencode server", undefined)).not.toHaveProperty("engineChildren")
})

test("#2000 the sampler marks a sample each minute until stopped", async () => {
  const marks: Array<[string, Record<string, unknown>]> = []
  let tick: (() => void) | undefined
  let interval = 0
  let stopped = false
  const stop = startMemorySampler({
    metrics: () => metrics,
    engineServiceName: "opencode server",
    mark: (name, extra) => void marks.push([name, extra]),
    processTable: async () => table,
    every: (ms, run) => ((interval = ms), (tick = run), () => void (stopped = true)),
  })
  expect(interval).toBe(60_000)
  tick!()
  await Promise.resolve()
  await Promise.resolve()
  expect(marks).toEqual([["main.memory.sample", expect.objectContaining({ engineChildren: 3, mainMb: 200 })]])
  stop()
  expect(stopped).toBe(true)
})
