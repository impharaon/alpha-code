// AC-07 / #onboarding:首次引导卡用小狗图标(不是「α」方块),三步是发丝线分隔的行,
// 跳过的文字是「跳过，使用自己的 API 密钥」,没有 BYOK / Key 这类工程词。真 Solid 挂载,文案取生产中文词典。
import { GlobalRegistrator } from "@happy-dom/global-registrator"
import { afterAll, afterEach, beforeEach, describe, expect, test } from "bun:test"
import solidPlugin from "vite-plugin-solid"
import { mkdtempSync, rmSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { pathToFileURL } from "node:url"
import { build } from "vite"
import type { createComponent } from "solid-js"
import type { render } from "solid-js/web"
import type { CodePuppyOnboarding } from "./CodePuppyOnboarding"
import type { setLocale } from "../i18n"

type TestRuntime = {
  createComponent: typeof createComponent
  render: typeof render
  CodePuppyOnboarding: typeof CodePuppyOnboarding
  resetAuthRecoveryForTests: () => void
  setLocale: typeof setLocale
  modalPresent: () => boolean
}

const runtimeDirectory = mkdtempSync(join(tmpdir(), "codepuppy-onboarding-render-"))
await build({
  configFile: false,
  logLevel: "silent",
  plugins: [solidPlugin()],
  build: {
    emptyOutDir: true,
    outDir: runtimeDirectory,
    lib: {
      entry: join(import.meta.dir, "onboarding-test-runtime.ts"),
      formats: ["es"],
      fileName: () => "onboarding-test-runtime.js",
    },
    rollupOptions: { output: { inlineDynamicImports: true } },
  },
})

const disposers: Array<() => void> = []
GlobalRegistrator.register()
const runtime = (await import(pathToFileURL(join(runtimeDirectory, "onboarding-test-runtime.js")).href)) as TestRuntime
runtime.setLocale("zh")

const flush = async () => {
  for (let n = 0; n < 4; n++) await new Promise((resolve) => setTimeout(resolve, 0))
}
let started = 0
beforeEach(() => {
  started = 0
  localStorage.clear()
  runtime.resetAuthRecoveryForTests()
  Object.defineProperty(window, "api", {
    configurable: true,
    writable: true,
    value: {
      auth: {
        getState: () => new Promise(() => {}),
        subscribe: () => () => {},
        start: () => {
          started += 1
          return Promise.resolve()
        },
      },
    },
  })
})
afterEach(async () => {
  disposers.splice(0).forEach((dispose) => dispose())
  await flush()
  document.body.replaceChildren()
  Reflect.deleteProperty(window, "api")
})
afterAll(() => {
  GlobalRegistrator.unregister()
  rmSync(runtimeDirectory, { recursive: true, force: true })
})

function mount() {
  const host = document.createElement("div")
  document.body.append(host)
  disposers.push(runtime.render(() => runtime.createComponent(runtime.CodePuppyOnboarding, {}), host))
}
const card = () => document.querySelector<HTMLElement>("[data-codepuppy-onboarding] .a-ob-card")

describe("首次引导卡 #onboarding", () => {
  test("小狗图标 + 三步 + 登录 + 「跳过，使用自己的 API 密钥」;没有 α 方块与工程词", async () => {
    mount()
    await flush()
    const root = card()!
    expect(root).not.toBeNull()
    const mark = root.querySelector<HTMLImageElement>("img.a-ob-mark")!
    expect(mark).not.toBeNull()
    // 生产构建里品牌图是内联的 data URI;测试构建同理 —— 只认「是一张 png」,不认路径。
    expect(mark.getAttribute("src")).toMatch(/^data:image\/png|brand-mark/)
    expect(root.textContent).not.toContain("α")
    expect([...root.querySelectorAll(".a-ob-step")].map((step) => step.textContent)).toEqual([
      "1登录账号进行中",
      "2选择模型",
      "3打开第一个项目",
    ])
    expect(root.querySelector(".a-ob-step.now")?.textContent).toContain("登录账号")
    expect(root.querySelector(".a-btn")!.textContent).toBe("登录")
    expect(root.querySelector(".a-ob-skip")!.textContent).toBe("跳过，使用自己的 API 密钥")
    expect(root.textContent).not.toMatch(/BYOK|Key/)
  })

  test("默认焦点不在任何按钮上:启动即在前台时,误触 Enter 不会发起登录", async () => {
    mount()
    await flush()
    const active = document.activeElement as HTMLElement
    expect(active).toBe(card())
    expect(active.tagName).not.toBe("BUTTON")
    active.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }))
    await flush()
    expect(started).toBe(0)
  })

  // U12:过去引导卡只是一层遮罩 —— 读屏不知道这是对话框,Tab 会跑到遮罩后面看不见的页面上。
  test("U12 引导卡是模态对话框:有名字与说明,页面其余部分对读屏隐藏,焦点出不去;点遮罩不收起,Esc 收起并记住", async () => {
    const behind = document.createElement("button")
    behind.textContent = "遮罩后面的按钮"
    document.body.append(behind)
    mount()
    await flush()
    const dialog = card()!
    expect(dialog.getAttribute("role")).toBe("dialog")
    expect(dialog.getAttribute("aria-modal")).toBe("true")
    expect(document.getElementById(dialog.getAttribute("aria-labelledby")!)?.textContent).toBe("欢迎来到 Code Puppy")
    expect(document.getElementById(dialog.getAttribute("aria-describedby")!)?.classList.contains("a-ob-sub")).toBe(true)
    expect(behind.closest("[aria-hidden='true']"), "遮罩后面的页面应对读屏隐藏").not.toBeNull()
    behind.focus()
    await flush()
    expect(dialog.contains(document.activeElement), "焦点跑出了引导卡").toBe(true)
    document.querySelector("[data-codepuppy-onboarding]")!.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true }))
    await flush()
    expect(card()).not.toBeNull()
    expect(localStorage.getItem("codepuppy.onboarding.done")).toBeNull()
    // 开着时是强模态(右栏原生预览让位);Esc 收起(与「跳过」一样记住,不再弹)后放开。
    expect(runtime.modalPresent()).toBe(true)
    document.activeElement!.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }))
    await flush()
    expect(card(), "Esc 没有收起引导卡").toBeNull()
    expect(localStorage.getItem("codepuppy.onboarding.done")).toBe("1")
    expect(runtime.modalPresent()).toBe(false)
  })

  test("跳过 = 收起并记住(不再弹);登录钮发起真实登录", async () => {
    mount()
    await flush()
    card()!.querySelector<HTMLButtonElement>(".a-btn")!.click()
    expect(started).toBe(1)
    card()!.querySelector<HTMLButtonElement>(".a-ob-skip")!.click()
    await flush()
    expect(card()).toBeNull()
    expect(localStorage.getItem("codepuppy.onboarding.done")).toBe("1")
  })
})
