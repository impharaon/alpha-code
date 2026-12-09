import { describe, expect, test } from "bun:test"
import { readFileSync } from "node:fs"
import { join } from "node:path"

const read = (file: string) => readFileSync(join(import.meta.dir, file), "utf8")

describe("REQ-090 Recovery wiring ratchet", () => {

  test("the boot host uses its own minimal preload and explicit Electron isolation", () => {
    const windows = read("windows.ts")
    const start = windows.indexOf("export function createRecoveryWindow(")
    const recovery = windows.slice(start, windows.indexOf("export function registerRendererProtocol", start))
    expect(recovery).toContain('preload: join(root, "../preload/recovery.js")')
    expect(recovery).toContain("contextIsolation: true")
    expect(recovery).toContain("nodeIntegration: false")
    expect(recovery).toContain("sandbox: true")
    expect(recovery).toContain("webviewTag: false")
    expect(recovery).toContain('loadWindow(win, "recovery.html")')
  })

  test("startup DbSafety branches contain no native prompt and runtime Recovery has one mount", () => {
    const boot = read("db-safety-boot.ts").split("// ── 菜单动作")[0]!
    expect(boot).not.toContain("dialog.showMessageBox")
    expect(boot).not.toContain("dialog.showErrorBox")
    // 新外壳没有 AppInterface 的 recovery 槽:窗口(index.tsx)或外壳根(shell/root.tsx)直接挂 RuntimeRecoveryHost,全窗恰一处;
    // 它里面恰一个 RecoverySurface(启动期那份在 recovery-entry.tsx,走独立窗口)。#2000 起这一处带 onHome(「回到首页」),按开标签计数。
    const shells = read("../renderer/index.tsx") + read("../renderer/shell/root.tsx")
    expect(shells.match(/<RuntimeRecoveryHost\b/g)).toHaveLength(1)
    expect(read("../renderer/codepuppy-ui/RuntimeRecoveryHost.tsx").match(/<RecoverySurface\b/g)).toHaveLength(1)
  })

})
