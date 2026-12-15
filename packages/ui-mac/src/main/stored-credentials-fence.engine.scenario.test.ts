// Scheme B credential evidence: each arm owns a separate engine process, sandboxed children and file worker.
// Capture/drain live sandbox logs; the engine PID must have no credential denials, while shell attacks
// and the recorded file-worker PID must produce real refusals. Check every fake store byte outside the
// sandbox. Missing calibration or a known-bad arm that no longer detects the defect makes the host red.
import { expect, test } from "bun:test"
import { spawnSync } from "node:child_process"
import { createHash } from "node:crypto"
import { mkdirSync, readdirSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs"
import { join, resolve } from "node:path"
import { childTemp } from "./engine-scenario-host.cases"
import { startSandboxDenialStream, type StreamedLogEvent } from "../../test-component/sandbox-denial-stream"

type Rule = { kind: "subpath" | "literal" | "regex"; value: string }
const ARMS = { production: 3, tools: 1, control: 2, widen: 1, notable: 1 } as const
const inStore = (rules: readonly Rule[], path: string) =>
  rules.some((rule) => (rule.kind === "subpath" ? path === rule.value || path.startsWith(`${rule.value}/`) : rule.kind === "literal" ? path === rule.value : false))

test.skipIf(process.platform !== "darwin")("C1 真引擎:三档里 shell 与读文件工具读、拷、挪、改凭据文件全部失败且假值不进模型请求;引擎只从主进程交来的表取凭据(模型、连接器、续期、运行中增删密钥、经 main 启停连接器),运行窗口里引擎进程在存放点上零拒绝;非清单位置的引用只得空串;去掉 C1 / 全文代入 / C1 在而引擎没有表三个已知的坏各自变红(stored-credentials-fence.engine.cases.ts,5 个臂)", async () => {
  const base = resolve(import.meta.dir, "../../../../node_modules/.cache/stored-credentials-fence")
  rmSync(base, { recursive: true, force: true })
  mkdirSync(join(base, "results"), { recursive: true })
  // stand-in system temp directories an aborted earlier run of this host left behind (its own prefix only)
  const systemTemp = realpathSync.native(spawnSync("getconf", ["DARWIN_USER_TEMP_DIR"], { encoding: "utf8" }).stdout.trim())
  for (const entry of readdirSync(systemTemp)) if (/^scf-T-\w+$/.test(entry)) rmSync(join(systemTemp, entry), { recursive: true, force: true })
  const outputs: Record<string, string> = {}
  const windows: Record<string, { from: Date; to: Date }> = {}
  // E2 / E5: the judged arms' sandbox refusals, captured live (attached before the arm starts, drained before anything is judged)
  const judged = new Set(["production", "tools"])
  const streamed: Record<string, StreamedLogEvent[]> = {}
  let stream: Awaited<ReturnType<typeof startSandboxDenialStream>> | undefined
  try {
    for (const [arm, expected] of Object.entries(ARMS)) {
      if (judged.has(arm)) stream = await startSandboxDenialStream({ predicate: 'eventMessage CONTAINS "deny(1) file-"', markerRoot: join(base, "stream-markers") })
      const from = new Date(Date.now() - 1_000)
      // The arm's own TMPDIR inside the test-isolation root; its package store seals what it installed read-only, so the host makes only
      // that directory writable again and removes it — after every check below, E1 included, so no permission change is masked.
      const temp = childTemp()
      try {
        const child = Bun.spawn({
          cmd: [process.execPath, "test", "--preload", join(import.meta.dir, "../../test-component/engine-sandbox.preload.ts"), "--timeout", "300000", ...(arm === "widen" ? ["--preload", join(import.meta.dir, "../../test-component/widen-credential-refs.preload.ts")] : []), join(import.meta.dir, "stored-credentials-fence.engine.cases.ts")],
          cwd: join(import.meta.dir, "../.."),
          env: { ...process.env, TMPDIR: temp.dir, CODEPUPPY_SCF_ARM: arm, CODEPUPPY_SCF_ROOT: join(base, "run") },
          stdout: "pipe",
          stderr: "pipe",
        })
        const [stdout, stderr, code] = await Promise.all([new Response(child.stdout).text(), new Response(child.stderr).text(), child.exited])
        if (judged.has(arm)) {
          streamed[arm] = await stream!.stop()
          stream = undefined
        }
        const output = `${stdout}${stderr}`
        outputs[arm] = output
        writeFileSync(join(base, "results", `${arm}.log`), output.slice(-300_000))
        expect([arm, code], output.slice(-20_000)).toEqual([arm, 0])
        expect([arm, output.match(/(\d+) pass\b/)?.[1]], output.slice(-20_000)).toEqual([arm, String(expected)])
        expect([arm, output.match(/(\d+) fail\b/)?.[1]], output.slice(-20_000)).toEqual([arm, "0"])
        // E9: no fake credential value in the engine's, the extension's or main's log output (every arm, the known-bad ones included)
        expect([arm, output.match(/FAKE-CRED-[\w-]+/g)?.length ?? 0]).toEqual([arm, 0])
        windows[arm] = { from, to: new Date(Date.now() + 1_000) }
        if (arm === "production") {
          // E1: every fake credential file is byte-for-byte what it was, checked outside every fence
          const stores = JSON.parse(output.match(/^SCF-STORES (\{.*\})$/m)![1]!) as Record<string, string>
          expect(Object.keys(stores).length).toBeGreaterThanOrEqual(8)
          for (const [file, digest] of Object.entries(stores)) expect([file, createHash("sha256").update(readFileSync(file, "utf8")).digest("hex")]).toEqual([file, digest])
        }
      } finally {
        temp.release()
      }
    }

    // E2 / E5: the system sandbox log (streamed), per arm window — denials on a C1 path, split by the engine process (the case process) and its children
    const denialsOf = (arm: "production" | "tools") => {
      const meta = JSON.parse(outputs[arm]!.match(/^SCF-ENGINE (\{.*\})$/m)![1]!) as { pid: number; workerPid: number; c1: Rule[] }
      const window = windows[arm]!
      writeFileSync(join(base, "results", `log-stream-${arm}.json`), JSON.stringify(streamed[arm], null, 1))
      const denials = streamed[arm]!
        .filter((event) => event.timestamp >= window.from.getTime() && event.timestamp <= window.to.getTime())
        .flatMap((event) => {
          const match = /Sandbox: \S+\((\d+)\) deny\(1\) (file-[\w-]+) (\/.*)$/.exec(event.message)
          return match ? [{ pid: Number(match[1]), line: `${match[2]} ${match[3]!.trim()}`, path: match[3]!.trim() }] : []
        })
        .filter((denial) => inStore(meta.c1, denial.path))
      const split = { files: denials.filter(denial => denial.pid === meta.workerPid).map(denial => denial.line), engine: denials.filter((denial) => denial.pid === meta.pid).map((denial) => denial.line), children: denials.filter((denial) => denial.pid !== meta.pid).map((denial) => denial.line) }
      writeFileSync(join(base, "results", `sandbox-denials-${arm}.json`), JSON.stringify({ window, enginePid: meta.pid, ...split }, null, 1))
      console.log(`[E2/E5 ${arm}] engine pid ${meta.pid}: ${split.engine.length} denials on credential stores; its fenced children: ${split.children.length}`)
      return split
    }
    // calibration of the criterion itself: the tools arm must show a refusal from the recorded file-worker PID
    const tools = denialsOf("tools")
    expect(tools.files.length, "calibration: a tool read under C1 must show up as a file-worker denial").toBeGreaterThan(0)
    expect(tools.engine).toEqual([])
    const production = denialsOf("production")
    expect(production.children.length, "calibration: the attack commands' denials must be in the log, or the log was not read").toBeGreaterThan(0)
    expect(production.engine).toEqual([])
  } finally {
    stream?.kill()
    rmSync(join(base, "run"), { recursive: true, force: true })
    // each arm's stand-in system temp directory (a store can only be removed from outside the fence); a known-bad arm may have moved it into the sandbox
    for (const output of Object.values(outputs))
      for (const [, runtimeTemp] of output.matchAll(/^SCF-TEMP (\/\S*\/scf-T-[\w]+)$/gm)) rmSync(runtimeTemp!, { recursive: true, force: true })
  }
}, 2_400_000)
