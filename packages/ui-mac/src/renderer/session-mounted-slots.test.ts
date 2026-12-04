// #1911 3D-2:会话工作区的槽位在生产外壳里真挂上(RootShell + ShellRoutes + AppShell + WorkspaceTerminal +
// CodePuppySessionWorkspace,引擎是 fake-engine.fixture)。用例在 test-component/session-mounted-slots.cases.ts,
// 那里注册 solid 的 module mock 与 .tsx 变换,所以放进独立 bun 子进程跑,mock 不泄漏到本进程。
//
// 每组做过一次变异验证(改生产里的一行,只有本组转红,改回后全绿):
//   1. 停靠区:session-composer-dock.tsx 把 `queued={queued()}` 换成 `queued={[]}` ⇒ 「排队的输入」不再出现;
//   2. 上下文圆环:codepuppy-composer.tsx 拿掉 `<ContextMeter …/>` ⇒ 输入框区没有圆环;
//   3. 右栏:session-right-rail.tsx 拿掉审查页签的 `count` ⇒ 改动文件数角标消失;
//   4. 离开守卫:session-lifecycle.ts 拿掉 `event.preventDefault()` ⇒ 回执前就离开了会话。
//
// 观察(不在本车道修):排队的后续输入会被引擎客户端作为最新一条用户消息并进消息列表,而本回合改动挂在它之前那条上,
// 于是有排队输入时「审查」角标读到 0(turnDiffsOf 取最新用户消息)。右栏一组因此用不带排队输入的场景。
import { describe, expect, test } from "bun:test"
import { resolve } from "node:path"

describe("session workspace slots mounted in the production shell", () => {
  test("dock, context ring, session menu, rail badges and the plugin leave guard run green against the fake engine", () => {
    const result = Bun.spawnSync({
      cmd: [process.execPath, "test", resolve(import.meta.dir, "../../test-component/session-mounted-slots.cases.ts"), "--timeout", "20000"],
      cwd: resolve(import.meta.dir, "../.."),
      env: process.env,
    })
    const output = `${result.stdout.toString()}${result.stderr.toString()}`
    if (result.exitCode !== 0) throw new Error(output)
    // 取回真实数字再比:`toContain("5 pass")` 会被 "15 pass" 满足。
    expect(output.match(/(\d+) pass\b/)?.[1]).toBe("5")
    expect(output.match(/(\d+) fail\b/)?.[1]).toBe("0")
  }, 120_000)
})
