import { GlobalRegistrator } from "@happy-dom/global-registrator"
import { afterAll, afterEach, beforeEach, describe, expect, mock, test } from "bun:test"
import solidPlugin from "vite-plugin-solid"
import { mkdtempSync, rmSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { pathToFileURL } from "node:url"
import { build } from "vite"
import type { createComponent } from "solid-js"
import type { render } from "solid-js/web"
import type { RecoverySurface } from "./RecoverySurface"
import type { RuntimeRecoveryHost } from "./RuntimeRecoveryHost"
import type { SurfaceBoundary } from "./surface-boundary"
import { dict as zh } from "../i18n/zh"
import {
  RECOVERY_ACTIONS,
  RECOVERY_ACTION_RESULT_CODES,
  RECOVERY_CODES,
  type RecoveryAction,
  type RecoveryIncidentWire,
} from "../../shared/recovery"

type Runtime = {
  createComponent: typeof createComponent
  render: typeof render
  RecoverySurface: typeof RecoverySurface
  RuntimeRecoveryHost: typeof RuntimeRecoveryHost
  SurfaceBoundary: typeof SurfaceBoundary
  modalPresent: () => boolean
}

const runtimeDirectory = mkdtempSync(join(tmpdir(), "codepuppy-recovery-render-"))
await build({
  configFile: false,
  logLevel: "silent",
  plugins: [solidPlugin()],
  build: {
    emptyOutDir: true,
    outDir: runtimeDirectory,
    lib: {
      entry: join(import.meta.dir, "recovery-test-runtime.ts"),
      formats: ["es"],
      fileName: () => "recovery-test-runtime.js",
    },
    rollupOptions: { output: { inlineDynamicImports: true } },
  },
})

const disposers: Array<() => void> = []
GlobalRegistrator.register()
const runtime = (await import(pathToFileURL(join(runtimeDirectory, "recovery-test-runtime.js")).href)) as Runtime

beforeEach(() => document.body.replaceChildren())
afterEach(() =>
  disposers
    .splice(0)
    .reverse()
    .forEach((dispose) => dispose()),
)
afterAll(async () => {
  await GlobalRegistrator.unregister()
  rmSync(runtimeDirectory, { recursive: true, force: true })
})

const cases: RecoveryIncidentWire[] = [
  {
    incident: "db-corrupt",
    plan: {
      code: RECOVERY_CODES.databaseCorrupt,
      category: "database-corrupt",
      actions: [RECOVERY_ACTIONS.restoreLatestBackup, RECOVERY_ACTIONS.exitApp, RECOVERY_ACTIONS.continueStartup],
      retryable: false,
    },
  },
  {
    incident: "db-new",
    plan: {
      code: RECOVERY_CODES.databaseTooNew,
      category: "database-too-new",
      actions: [RECOVERY_ACTIONS.exitApp, RECOVERY_ACTIONS.backupAndContinue, RECOVERY_ACTIONS.continueStartup],
      retryable: false,
    },
  },
  {
    incident: "engine",
    plan: {
      code: RECOVERY_CODES.engineStopped,
      category: "engine-stopped",
      actions: [RECOVERY_ACTIONS.retryEngine],
      retryable: true,
    },
  },
  {
    incident: "surface",
    plan: {
      code: RECOVERY_CODES.surfaceCrashed,
      category: "surface-crashed",
      actions: [RECOVERY_ACTIONS.retryFailureSave],
      retryable: true,
    },
  },
  {
    incident: "surface-saved",
    plan: {
      code: RECOVERY_CODES.surfaceCrashed,
      category: "surface-crashed",
      actions: [],
      retryable: false,
    },
  },
]

async function flush() {
  await Promise.resolve()
  await Promise.resolve()
}

function mount(incident: RecoveryIncidentWire) {
  const host = document.createElement("div")
  document.body.append(host)
  const submit = mock(async (action: RecoveryAction) => ({
    ok: true as const,
    code: RECOVERY_ACTION_RESULT_CODES.applied,
    action,
    applied: true as const,
  }))
  disposers.push(
    runtime.render(
      () =>
        runtime.createComponent(runtime.RecoverySurface, {
          incident,
          submit: (_incident: string, action: RecoveryAction) => submit(action),
        }),
      host,
    ),
  )
  return submit
}

describe("Recovery real Solid render — four partitions plus the surface save-failure substate", () => {
  for (const incident of cases) {
    test(`${incident.plan.code} renders its truthful actions and submits the stable enum`, async () => {
      const submit = mount(incident)
      await flush()
      const surface = document.querySelector<HTMLElement>("[data-recovery-code]")!
      expect(surface.dataset.recoveryCode).toBe(incident.plan.code)
      expect(surface.getAttribute("aria-labelledby")).toBe("codepuppy-recovery-title")
      const buttons = [...surface.querySelectorAll<HTMLButtonElement>("button")]
      expect(buttons).toHaveLength(incident.plan.actions.length)
      if (buttons.length === 0) {
        expect(surface.textContent).toContain(zh["codepuppy.recovery.surfaceTitle"])
        expect(submit).not.toHaveBeenCalled()
        return
      }
      buttons[0]!.click()
      await flush()
      expect(submit).toHaveBeenCalledTimes(1)
      expect(submit).toHaveBeenCalledWith(incident.plan.actions[0])
      expect(surface.querySelector("[role='status']")?.textContent).toContain(zh["codepuppy.recovery.completed"])
    })
  }

  test("poison fields and raw identifiers never reach rendered text in either theme", async () => {
    const poison = "sk-secret /Users/alice/private/config.json C:\\Users\\alice\\key.txt"
    const incident = { ...cases[3], error: poison, path: poison, secret: poison } as RecoveryIncidentWire
    for (const theme of ["light", "dark"] as const) {
      document.documentElement.dataset.colorScheme = theme
      mount(incident)
      await flush()
      expect(document.body.textContent).not.toContain("sk-secret")
      expect(document.body.textContent).not.toContain("/Users/")
      expect(document.body.textContent).not.toContain(":\\Users\\")
      expect(document.querySelector("[data-recovery-code='RECOVERY_SURFACE_CRASHED']")).not.toBeNull()
      disposers.pop()?.()
      document.body.replaceChildren()
    }
  })
})

// UX-07:过去界面一出错,盖满窗口的恢复页没有一个按钮(出错记录已保存时),还满是 Surface / DbSafety / Sidecar 这类内部词,
// 用户只能退出应用。现在窗口内的恢复页给「重新加载此区域」与「关闭」,文案说人话。
describe("窗口内恢复页不困住用户(UX-07)", () => {
  const savedIncident = cases[4]!
  let crash = true
  function mountRegion(onHome?: () => void) {
    crash = true
    Object.defineProperty(window, "api", {
      configurable: true,
      writable: true,
      value: {
        recovery: { onIncident: () => () => {}, submit: async () => ({ ok: false, code: "RECOVERY_ACTION_FAILED", action: "exit-app", retryable: false }) },
        surfaces: { reportFailure: async () => savedIncident },
      },
    })
    const host = document.createElement("div")
    document.body.append(host)
    const Region = () => {
      if (crash) throw new Error("render failed")
      const node = document.createElement("div")
      node.setAttribute("data-region", "")
      node.textContent = "区域内容"
      return node
    }
    disposers.push(
      runtime.render(
        () => [
          runtime.createComponent(runtime.SurfaceBoundary, {
            surface: "session",
            get children() {
              return runtime.createComponent(Region, {})
            },
          }),
          runtime.createComponent(runtime.RuntimeRecoveryHost, onHome ? { onHome } : {}),
        ],
        host,
      ),
    )
  }
  const overlay = () => document.querySelector("[data-recovery-code]")
  const buttonIn = (root: ParentNode | null, label: string) =>
    [...(root?.querySelectorAll("button") ?? [])].find((button) => button.textContent?.trim() === label)

  test("出错的那一块:恢复页给「重新加载此区域」与「关闭」,开着时是强模态;重新加载后那一块回来、恢复页收起", async () => {
    mountRegion()
    await flush()
    expect(overlay(), "恢复页没出来").not.toBeNull()
    expect(runtime.modalPresent()).toBe(true)
    const reload = buttonIn(overlay(), "重新加载此区域")
    expect(reload, "恢复页没有「重新加载此区域」").toBeDefined()
    expect(buttonIn(overlay(), "关闭")).toBeDefined()
    crash = false
    reload!.click()
    await flush()
    expect(overlay()).toBeNull()
    expect(document.querySelector("[data-region]")?.textContent).toBe("区域内容")
    expect(runtime.modalPresent()).toBe(false)
  })

  test("「关闭」:恢复页收起,出错那一块留着一句话和「重新加载此区域」,点它那一块回来", async () => {
    mountRegion()
    await flush()
    buttonIn(overlay(), "关闭")!.click()
    await flush()
    expect(overlay()).toBeNull()
    const notice = document.querySelector("[data-codepuppy-surface-error]")
    expect(notice?.textContent).toContain("这一块界面出错了")
    crash = false
    buttonIn(notice, "重新加载此区域")!.click()
    await flush()
    expect(document.querySelector("[data-codepuppy-surface-error]")).toBeNull()
    expect(document.querySelector("[data-region]")?.textContent).toBe("区域内容")
  })

  // 复审 8:「关闭」只收起恢复页,人还停在出错的页面上;要能直接回到首页接着用。
  test("「回到首页」:恢复页收起,交给窗口回首页,出错那一块重新渲染", async () => {
    let homes = 0
    mountRegion(() => {
      homes++
      crash = false
    })
    await flush()
    const home = buttonIn(overlay(), "回到首页")
    expect(home, "恢复页没有「回到首页」").toBeDefined()
    home!.click()
    await flush()
    expect(homes).toBe(1)
    expect(overlay()).toBeNull()
    expect(document.querySelector("[data-codepuppy-surface-error]")).toBeNull()
    expect(document.querySelector("[data-region]")?.textContent).toBe("区域内容")
  })

  test("五种恢复页都不出现内部词与旧标志", async () => {
    for (const incident of cases) {
      mount(incident)
      await flush()
      expect(document.body.textContent).not.toMatch(/Surface|DbSafety|Sidecar|α|调用面|脱敏|渲染/)
      disposers.pop()?.()
      document.body.replaceChildren()
    }
  })
})
