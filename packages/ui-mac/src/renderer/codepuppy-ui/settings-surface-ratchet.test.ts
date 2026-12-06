import { describe, expect, test } from "bun:test"
import { join } from "node:path"
import { FRONTEND_SURFACE_MANIFEST } from "../../shared/frontend-surface-manifest"
import { checkCss } from "../../../../../scripts/assert-frontend-design-system"

const root = join(import.meta.dir, "../../../")
const appShell = Bun.file(join(root, "src/renderer/shell/app-shell.tsx"))
const settingsDir = join(root, "src/renderer/features/settings")
const settingsSources = async () =>
  (await Promise.all(["settings-page.tsx", "settings-sidebar.tsx", "sections-personal.tsx", "sections-system.tsx", "settings-store.ts"].map((name) => Bun.file(join(settingsDir, name)).text()))).join("\n")
const mainIpc = Bun.file(join(root, "src/main/ipc.ts"))
const migration = Bun.file(join(root, "src/main/migrate.ts"))

describe("Alpha Settings ownership ratchets", () => {
  test("三个模式页都挂在外壳主区的模式槽里(shell-mode),不是全页浮层", () => {
    const entries = FRONTEND_SURFACE_MANIFEST.filter((surface) => surface.id === "overlay.settings")
    expect(entries).toHaveLength(1)
    expect(entries[0]).toMatchObject({
      owner: "codepuppy.settings",
      lineage: "codepuppy",
      mount: { kind: "shell-mode", mode: "settings", slot: "main" },
      source: "packages/ui-mac/src/renderer/features/settings/settings-page.tsx",
    })
    const mounts = Object.fromEntries(
      FRONTEND_SURFACE_MANIFEST.filter((surface) => ["overlay.extensions", "overlay.automations", "overlay.settings"].includes(surface.id)).map((surface) => [surface.id, surface.mount]),
    )
    expect(mounts).toEqual({
      "overlay.extensions": { kind: "shell-mode", mode: "extensions", slot: "main" },
      "overlay.automations": { kind: "shell-mode", mode: "automations", slot: "main" },
      "overlay.settings": { kind: "shell-mode", mode: "settings", slot: "main" },
    })
  })

  test("the Code Puppy settings page is mounted exactly once, by the AppShell", async () => {
    expect(await Bun.file(join(root, "src/renderer/codepuppy-ui/settings-back-button.ts")).exists()).toBeFalse()
    expect(await Bun.file(join(root, "src/renderer/codepuppy-ui/settings-reskin.css")).exists()).toBeFalse()
    expect((await appShell.text()).match(/<SettingsPage\b/g)).toHaveLength(1)
    expect(await settingsSources()).not.toContain("<Portal")
  })

  test("Settings surface never reaches the generic store bridge", async () => {
    const surface = await settingsSources()
    expect(surface).not.toMatch(/storeGet|storeSet|storeDelete|storeClear/)
    expect(surface).not.toMatch(/default\.dat|settings\.v3/)

    const ipc = await mainIpc.text()
    expect(ipc).toContain('ipcMain.handle("store-get"')
    expect(ipc).toContain('ipcMain.handle("store-set"')
    expect(ipc.match(/assertGenericStoreAccess\(name, key\)/g)?.length).toBeGreaterThanOrEqual(3)
    expect(ipc).toContain("assertGenericStoreAccess(name)")
    for (const channel of ["store-get", "store-set", "store-delete", "store-clear"]) {
      const start = ipc.indexOf(`ipcMain.handle(\"${channel}\"`)
      const end = ipc.indexOf("ipcMain.handle(\"", start + 20)
      const handler = ipc.slice(start, end)
      expect(handler.indexOf("assertGenericStoreAccess")).toBeGreaterThan(-1)
      expect(handler.indexOf("getStore(name)")).toBeGreaterThan(handler.indexOf("assertGenericStoreAccess"))
    }
  })

  test("Tauri migration is retired so no second Settings import path exists", async () => {
    expect(await migration.exists()).toBe(false)
    const source = await Bun.file(join(root, "src/main/index.ts")).text()
    expect(source).not.toContain('from "./migrate"')
  })

  test("#1550 AC2 / 新外壳:模式页在常驻顶栏与窄轨之外的主区里排版,页面根的样式不把自己钉在窗口上,也不画退出键", async () => {
    // 原先设置页 `position: fixed; inset: 0` 铺满整窗,靠头部顶部留白让开红绿灯(#1550)。新外壳里红绿灯在常驻顶栏上,
    // 三个模式页都是外壳主区模式槽里的普通文档流:页面根(定制中心、自动化、设置)的样式里没有 fixed / absolute,
    // 让位由外壳的网格与令牌 `--a-topbar-h` / `--a-rail-w` 承担(值在 tokens.css),不是各页自己按窗口算的数。
    const pages = [
      "src/renderer/codepuppy-ui/settings.css",
      "src/renderer/extensions/extension-hub.css",
      "src/renderer/automations/automation-panel.css",
      "src/renderer/sidebar/sidebar.css",
      "src/renderer/features/extensions/extensions-page.css",
      "src/renderer/features/automations/automations-page.css",
    ]
    for (const page of pages) {
      const found = checkCss(`packages/ui-mac/${page}`, await Bun.file(join(root, page)).text()).filter((violation) => violation.rule === "page-root-position")
      expect(found, page).toEqual([])
    }
    const tokens = await Bun.file(join(root, "src/renderer/design-system/tokens.css")).text()
    expect(tokens).toMatch(/--a-topbar-h:\s*44px;/)
    // owner 2026-11-18/19:右 / 下灰边 4px;工作面圆角 = 窗口圆角 16 − gap(同心),不是另写的数。
    expect(tokens).toMatch(/--a-frame-gap:\s*4px;/)
    expect(tokens).toMatch(/--a-window-radius:\s*16px;/)
    expect(tokens).toMatch(/--a-surface-radius:\s*calc\(var\(--a-window-radius\) - var\(--a-frame-gap\)\);/)
    const windows = await Bun.file(join(root, "src/main/windows.ts")).text()
    // 灯的下沿 = y16 + 12px 直径 = 28,在顶栏高 44 之内:页面顶边在灯之下。
    expect(windows).toContain("trafficLightPosition: { x: 18, y: 16 }")
    expect(await settingsSources()).not.toContain("codepuppy-settings-back")
  })
})
