import { join } from "node:path"
import { engineScenario } from "./engine-scenario-host.cases.ts"

const host = {
  title: "#1994 BR-01 项目配置视图:未允许与允许两臂,项目 opencode.json / .opencode/ / .claude/skills 不进视图、不在引擎里生效,热重载带不回来(project-config-view.engine.cases.ts,4 条)",
  cases: "src/main/project-config-view.engine.cases.ts",
  pass: 4,
  args: ["--timeout", "120000"],
  timeout: 180_000,
}

engineScenario(host, () =>
  Bun.spawn([process.execPath, "test", ...host.args, join(import.meta.dir, "../..", host.cases)], {
    cwd: join(import.meta.dir, "../.."),
    env: process.env,
    stdout: "pipe",
    stderr: "pipe",
  }),
)
