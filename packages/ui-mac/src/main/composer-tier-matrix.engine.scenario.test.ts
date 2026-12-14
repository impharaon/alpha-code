import { afterAll } from "bun:test"
import { rmSync } from "node:fs"
import { join } from "node:path"
import { engineScenario } from "./engine-scenario-host.cases.ts"

const host = {
  title: "三档 × R1–R12、三条委派入口与审批请求的整条路径与助手发起的安装、保护文件 AC-01..12 与 AC-14(composer-tier-matrix.engine.cases.ts,54 条)",
  cases: "src/main/composer-tier-matrix.engine.cases.ts",
  pass: 54,
  args: ["--timeout", "90000"],
  timeout: 300_000,
}

let child: Bun.Subprocess<"ignore", "pipe", "pipe"> | undefined
// The cases file removes its pid-named OUTSIDE_ROOT in its own afterAll; a timeout kill (engine-scenario-host.cases.ts)
// skips that, so the parent removes this run's directory too (same path as OUTSIDE_ROOT, named by the child's pid).
afterAll(() => {
  if (child) rmSync(join(import.meta.dir, "../../../../node_modules/.cache", `tiers-outside-${child.pid}`), { recursive: true, force: true })
})

engineScenario(host, () =>
  (child = Bun.spawn([process.execPath, "test", ...host.args, join(import.meta.dir, "../..", host.cases)], {
    cwd: join(import.meta.dir, "../.."),
    env: process.env,
    stdout: "pipe",
    stderr: "pipe",
  })),
)
