import { APP_IDS, LEGACY_APP_IDS } from "./user-data-migration"
// [ac#1160] REQ-139 品牌守卫 —— 两半,判据都是**有限坐标清单**(不用「不再出现旧名」这种无界判据):
//
// ① AC5 身份面冻结:五组身份字面量逐字冻结。display rename 不许碰它们 ——
//    APP_IDS 决定 userData 目录(动 = 存量数据"消失");setName 值(含 packaged 取的 APP_NAMES)
//    决定钥匙串项名 "<应用名> Safe Storage"(动而不迁移 = 存量登录 + BYOK 密钥永久解不开);
//    bundle id 动 = TCC/公证身份重置;更新 feed 动 = 存量客户端断更新;
//    URL scheme + CLIENT_ID 是 OAuth wire 标识(动 = 登录回调断,且须 alpha-web 同刀)。
//    alpha-web#283(REQ-236,owner 裁决 D4)就是那一刀:auth scheme `code-puppy` → `codepuppy`、
//    CLIENT_ID `alpha-code` → `codepuppy`,与 alpha-web 同窗切换;下面两条冻结值随之改成新值。
//    ac#1571(REQ-236 D1)是应用名与 bundle id 那一刀:APP_NAMES `alpha-code` / `alpha-code Beta`
//    → `Code Puppy` / `Code Puppy Beta` / dev `Code Puppy Dev`,bundle id `com.tide.alphacode*` → `com.tide.codepuppy*`;
//    存量钥匙串条目由 keychain-name-migration.ts 改名迁移。冻结值随之改成新值,APP_IDS(userData)不动。
// ② AC1/AC3 展示面坐标:逐点断言显示 "Code Puppy",漏一格红一格。
//
// 变异自证(2026-08-29,见 PR):把 index.ts 的 APP_IDS.prod 改一个字符 → 本文件当场红;还原后绿。
//
// [ac#1186] `codepuppy.brand.short` 补进 ②:改名那轮漏了它,工作区弹层的默认工作区因此仍显示「Alpha」。
// 取 `Code Puppy`(与 product 同口径 —— `code-puppy`/`codepuppy` 在本仓只做域名与标识符,不做展示名)。

import { describe, expect, test } from "bun:test"
import { readFileSync } from "node:fs"
import { join } from "node:path"

const REPO = join(import.meta.dir, "../../../..") // packages/ui-mac/src/main → repo root
const read = (rel: string) => readFileSync(join(REPO, rel), "utf8")

describe("AC5 身份面冻结 — 五组字面量逐字未变", () => {
  test("运行时 APP_IDS(userData 目录)+ APP_NAMES/setName(钥匙串项名)", () => {
    const src = read("packages/ui-mac/src/main/index.ts")
    expect(src).toContain(
      'const APP_NAMES: Record<string, string> = {\n  dev: "Code Puppy Dev",\n  beta: "Code Puppy Beta",\n  prod: "Code Puppy",\n}',
    )
    expect(APP_IDS).toEqual({ prod: "com.tide.codepuppy", beta: "com.tide.codepuppy.beta", dev: "com.tide.codepuppy.dev" })
    expect(LEGACY_APP_IDS).toEqual({ prod: "ai.opencode.desktop", beta: "ai.opencode.desktop.beta", dev: "ai.opencode.desktop.dev" })
    expect(src).toContain('app.isPackaged ? APP_IDS[CHANNEL] : APP_IDS.dev')
    expect(src).toContain(
      "const electronAppName = app.isPackaged ? APP_NAMES[CHANNEL] : APP_NAMES.dev\n  app.setName(electronAppName)",
    )
    expect(src.split("app.setName(").length - 1).toBe(1)
  })
  test("bundle id 三值(electron-builder APP_IDS)", () => {
    const src = read("packages/ui-mac/electron-builder.config.ts")
    expect(src).toContain('dev: "com.tide.codepuppy.dev",')
    expect(src).toContain('beta: "com.tide.codepuppy.beta",')
    expect(src).toContain('prod: "com.tide.codepuppy",')
  })
  test("更新 feed owner/repo/channel 映射", () => {
    const src = read("packages/ui-mac/src/main/codepuppy-environment.ts")
    expect(src).toContain('export const UPDATE_FEED_OWNER = "impharaon"')
    expect(src).toContain('export const UPDATE_FEED_REPO = "alpha-code"')
    expect(src).toContain('if (env === "prod") return "latest"')
    expect(src).toContain('if (env === "beta") return "beta"')
  })
  // #1854:发布仓属主随仓库更名迁到 impharaon。打包进应用的 app-update.yml(electron-builder publish)与运行时
  // UPDATE_FEED_OWNER 必须同一个值,否则 verifyUpdaterFeed 把打包的 feed 当成 wrong-owner 拒掉(codepuppy-environment.ts)。
  test("#1854 打包发布源的 owner 与运行时 UPDATE_FEED_OWNER 一致,且不再指向旧属主", () => {
    const src = read("packages/ui-mac/electron-builder.config.ts")
    const publish = src.split("\n").filter((line) => line.includes('publish: { provider: "github"'))
    expect(publish.length).toBe(2) // beta + prod;空集会让下面的逐行断言空转
    for (const line of publish) expect(line).toContain('owner: "impharaon", repo: "alpha-code"')
  })
  test("URL schemes(opencode 深链 + codepuppy auth)", () => {
    const src = read("packages/ui-mac/src/shared/route-manifest.ts")
    expect(src).toContain('{ id: "application", value: "opencode" }')
    expect(src).toContain('{ id: "auth", value: "codepuppy" }')
  })
  test("OAuth CLIENT_ID(wire 标识,非展示名)", () => {
    expect(read("packages/ui-mac/src/main/codepuppy-auth.ts")).toContain('const CLIENT_ID = "codepuppy"')
  })
})

describe("AC1 展示面坐标 — ui-mac 自有面显示 Code Puppy", () => {
  test("productName 三处(Info.plist 面:菜单栏 / Finder / 窗口)", () => {
    const src = read("packages/ui-mac/electron-builder.config.ts")
    expect(src.split('productName: "Code Puppy",').length - 1).toBe(2) // dev + prod
    expect(src).toContain('productName: "Code Puppy Beta",')
  })
  test("本机安装脚本与打包后的 bundle 展示名一致", () => {
    const src = read("packages/ui-mac/scripts/install-local.ts")
    expect(src).toContain('const PRODUCT_NAMES = { dev: "Code Puppy", beta: "Code Puppy Beta", prod: "Code Puppy" } as const')
    expect(src).toContain('Open with Cmd+Space → "Code Puppy"')
    expect(src).not.toMatch(/PRODUCT_NAMES\s*=\s*\{[^}]*alpha-code/)
    expect(src).not.toContain('Open with Cmd+Space → "alpha-code"')
    // bundle id 只有 electron-builder.config.ts 一份,安装脚本 import 它而不是另抄(ac#1571)
    expect(src).toContain('import { APP_IDS } from "../electron-builder.config"')
    expect(src).not.toContain("com.tide.")
  })
  test("i18n 品牌键 en(product / short / wordmark)", () => {
    const src = read("packages/ui-mac/src/renderer/i18n/en.ts")
    expect(src).toContain('"codepuppy.brand.product": "Code Puppy",')
    expect(src).toContain('"codepuppy.brand.short": "Code Puppy",')
    expect(src).toContain('"codepuppy.brand.wordmark": "Code Puppy",')
  })
  test("i18n 品牌键 zh(product / short / wordmark)", () => {
    const src = read("packages/ui-mac/src/renderer/i18n/zh.ts")
    expect(src).toContain('"codepuppy.brand.product": "Code Puppy",')
    expect(src).toContain('"codepuppy.brand.short": "Code Puppy",')
    expect(src).toContain('"codepuppy.brand.wordmark": "Code Puppy",')
  })
  test("i18n en 其余品牌文案五处", () => {
    const src = read("packages/ui-mac/src/renderer/i18n/en.ts")
    expect(src).toContain("You are already using the latest version of Code Puppy")
    expect(src).toContain("Version {{version}} of Code Puppy has been downloaded")
    expect(src).toContain('"codepuppy.auto.loginItem": "Launch Code Puppy at login",')
    expect(src).toContain('"codepuppy.onboarding.title": "Welcome to Code Puppy",')
    expect(src).toContain("created by a newer Code Puppy version")
  })
  test("i18n zh 其余品牌文案五处", () => {
    const src = read("packages/ui-mac/src/renderer/i18n/zh.ts")
    expect(src).toContain("你已经在使用最新版本的 Code Puppy")
    expect(src).toContain("已下载 Code Puppy {{version}} 版本")
    expect(src).toContain('"codepuppy.auto.loginItem": "登录时启动 Code Puppy",')
    expect(src).toContain('"codepuppy.onboarding.title": "欢迎来到 Code Puppy",')
    expect(src).toContain("此数据由更新版本的 Code Puppy 创建")
  })
  test("i18n zht updater 两处([ac#1198] REQ-139 残留:zht 漏网,与 zh/en 同句同型)", () => {
    const src = read("packages/ui-mac/src/renderer/i18n/zht.ts")
    expect(src).toContain('"desktop.updater.none.message": "你已在使用最新版的 Code Puppy",')
    expect(src).toContain('"desktop.updater.downloaded.prompt": "已下載 Code Puppy {{version}} 版本，是否安裝並重新啟動？",')
  })
  test("主窗标题(index.html + windows.ts)", () => {
    expect(read("packages/ui-mac/src/renderer/index.html")).toContain("<title>Code Puppy</title>")
    expect(read("packages/ui-mac/src/main/windows.ts")).toContain('title: "Code Puppy",')
  })
  test("Recovery 窗标题(recovery.html + windows.ts)", () => {
    expect(read("packages/ui-mac/src/renderer/recovery.html")).toContain("<title>Code Puppy · Recovery</title>")
    expect(read("packages/ui-mac/src/main/windows.ts")).toContain('title: "Code Puppy · Recovery",')
  })
  test("About 面板(setAboutPanelOptions)", () => {
    const src = read("packages/ui-mac/src/main/index.ts")
    expect(src).toContain('applicationName: "Code Puppy",')
    expect(src).toContain('copyright: "© 2025 opencode (MIT). Code Puppy fork build.",')
  })
  test("Windows 帮助菜单 + About 对话框", () => {
    const src = read("packages/ui-mac/src/main/menu.ts")
    expect(src.split("关于 Code Puppy").length - 1).toBe(2)
    expect(src).toContain("message: `Code Puppy ${app.getVersion()}`,")
  })
  test("OAuth 浏览器落地页(core/src/oauth/page.ts,已收编)", () => {
    const src = read("packages/core/src/oauth/page.ts")
    expect(src).toContain('const PRODUCT = "Code Puppy"')
    expect(src).toContain(">Code Puppy</span>") // WORDMARK
    expect(src).toContain("Code Puppy is now connected to ")
    expect(src).toContain("Code Puppy couldn't finish connecting to ")
  })
  test("钥匙串清理指引不把兼容身份当产品名展示", () => {
    const src = read("packages/ui-mac/src/main/data-clear-boot.ts")
    expect(src).toContain("确认是 Code Puppy 对应项后手动删除")
    expect(src).not.toContain("搜索 alpha-code 手动删除")

    const builder = read("packages/ui-mac/electron-builder.config.ts")
    expect(builder).toContain('protocols: { name: "Code Puppy Beta"')
    expect(builder).toContain('protocols: { name: "Code Puppy"')
    expect(builder).not.toMatch(/protocols:\s*\{\s*name:\s*"alpha-code/)

    const ecosystem = read("packages/ui-mac/src/main/ecosystem-gate.ts")
    expect(ecosystem).toContain("导入到 Code Puppy")
    expect(ecosystem).not.toMatch(/alpha-code|alpha 原生|alpha 环境/)

    // REQ-157 `#1284`:工具表文字从 plugin.ts 的内联字面量搬进 context-injection 登记簿(plugin.ts 只取用);
    // 品牌串本身逐字未变,坐标跟着搬 —— 它到达模型的事实由 packages/ext/src/context-injection.test.ts 的工具表咽喉判。
    // (REQ-159 `#1321`:REQ-138 的 shell-sandbox.ts 连同它的 deny stub 文案一起拆掉了 —— 围栏上移到引擎进程,
    // 装不上时是引擎不起而不是一条 shell 提示,所以这里不再有那条品牌串可锚。)
    const injection = read("packages/ext/src/context-injection.ts")
    expect(injection).toContain("Proof that a Code Puppy plugin-registered tool")
    expect(injection).toContain("Proof that the Code Puppy extension is loaded")
  })
})

describe("AC2 上游 renderer 转写 — brand-i18n to 侧为 Code Puppy(覆盖面保持 en/zh/zht 不扩)", () => {
  test("en/zh/zht 各锚一对(from 侧上游原文不动)", () => {
    const src = read("packages/ui-mac/scripts/brand-i18n.ts")
    expect(src).toContain('["OpenCode Desktop", "Code Puppy"],')
    expect(src).toContain('["OpenCode 有新版本 ({{version}}) 可安装。", "Code Puppy 有新版本 ({{version}}) 可安装。"],')
    expect(src).toContain('["請將此錯誤回報給 OpenCode 團隊", "請將此錯誤回報給 Code Puppy 團隊"],')
  })
})

describe("AC3 提示词与技能文案 — 模型上下文里的品牌串", () => {
  test("身份注入(codepuppy-identity.ts)", () => {
    const src = read("packages/ui-mac/src/main/codepuppy-identity.ts")
    expect(src).toContain('"# Code Puppy",')
    expect(src).toContain("You are running inside **Code Puppy**, a macOS coding agent.")
    expect(src).toContain('refer to yourself as "Code Puppy"')
  })
  test("行为指引 + 自动化执行器 prompt", () => {
    expect(read("packages/ui-mac/src/main/codepuppy-behavior.ts")).toContain("# Code Puppy response guidance")
    // REQ-157 `#1299`:三个 alpha agent 的 prompt/description 从 codepuppy-config-injection.ts 抽进零依赖的 codepuppy-agents.ts
    // (登记簿 import 它声明上限),坐标跟着搬;生产文件里不再内联这段字(0 处),字只住内容模块(2 处)。
    const agents = read("packages/ui-mac/src/main/codepuppy-agents.ts")
    expect(agents.split("你是 Code Puppy 的自动化任务执行器").length - 1).toBe(2)
    expect(read("packages/ui-mac/src/main/codepuppy-config-injection.ts").split("你是 Code Puppy 的自动化任务执行器").length - 1).toBe(0)
  })
  test("子代理提示词(ext/codepuppy-prompts.ts 四处)", () => {
    const src = read("packages/ext/src/codepuppy-prompts.ts")
    expect(src).toContain("coding-agent sessions in Code Puppy avoid mistakes")
    expect(src).toContain("(Code Puppy's per-project extensions:")
    expect(src).toContain("You are a general-purpose task agent inside Code Puppy.")
    expect(src).toContain("You are Code Puppy's codebase exploration agent")
  })
  test("拒答模板两处", () => {
    expect(read("packages/ui-mac/src/main/codepuppy-builtin-policy.ts")).toContain("定制 Code Puppy 请改用 /customize-codepuppy")
    // REQ-157 `#1284`:ext 侧拒答模板搬进 context-injection 登记簿(factory-deny.ts 经 renderTemplate 取用),坐标跟着搬。
    expect(read("packages/ext/src/context-injection.ts")).toContain("定制 Code Puppy 请改用 /customize-codepuppy")
  })
  test("出厂技能六份 + upstream-sync 文案", () => {
    for (const f of [
      "packages/ui-mac/resources/factory-skills/agent-creator/SKILL.md",
      "packages/ui-mac/resources/factory-skills/codepuppy-workspace/SKILL.md",
      "packages/ui-mac/resources/factory-skills/cloud-capabilities/SKILL.md",
      "packages/ui-mac/resources/factory-skills/integrate-project/SKILL.md",
      "packages/ui-mac/resources/factory-skills/customize-codepuppy/SKILL.md",
      "packages/ui-mac/resources/factory-skills/office-docs/SKILL.md",
      "packages/ui-mac/resources/skills/codepuppy-upstream-sync/SKILL.md",
    ]) {
      expect(read(f).includes("Code Puppy")).toBe(true)
    }
    expect(read("packages/ui-mac/resources/factory-skills/customize-codepuppy/SKILL.md")).toContain("# Customize Code Puppy")
    // repo 名是身份不是展示:sync 指令指向当前属主的 impharaon/alpha-code(#1854 随仓库更名迁移)
    expect(read("packages/ui-mac/resources/skills/codepuppy-upstream-sync/SKILL.md")).toContain("gh repo sync impharaon/alpha-code")
  })
  test("prompt-rebrand to 侧(REBRAND_TO + 自指首句)", () => {
    const src = read("packages/ext/src/prompt-rebrand.ts")
    expect(src).toContain('export const REBRAND_TO = "Code Puppy"')
    // `#1665` 起按 OpenCode 2 的自指底座(c9a49f5f52):三份「You are Code Puppy, …」(trinity / kimi / meta)、
    // 三份「…running in Code Puppy, a coding agent harness.」(gpt / gpt-astra / 默认 system.txt)、meta 的工具段标题。
    // v1 的 anthropic / beast / gemini / copilot 自指句与「Your name is」句在 2.x 底座里已不存在,规则随之删除。
    expect(src.split('to: "You are Code Puppy,').length - 1).toBe(3)
    expect(src.split('to: "You are an AI agent running in Code Puppy, a coding agent harness.",').length - 1).toBe(3)
    expect(src).toContain('to: "# Tool Use - Code Puppy Specifics",')
  })
})
