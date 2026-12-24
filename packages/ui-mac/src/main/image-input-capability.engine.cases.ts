import { layoutPaths } from "../../../ext/host/main/user-data-layout"
import { writeLayerFile } from "../../../ext/host/main/layer-file"
// REQ-228 `#1420` 在 OpenCode 2 上(`#1662` parity B5;v1 版跑的是已删的 `packages/opencode/src/index.ts models --verbose`):
// 「这个模型能不能看图」走到**真引擎**的最终值 `capabilities.input.image`。看不了图的模型收到的图片被引擎换成说明;云端识图插件
// (`#1419`)也按它决定原样放行还是转写。所以只判 buildCodePuppyModelConfig 的产物不够 —— 这里把生产注入交给嵌进 sidecar 的引擎,
// 问它的 `GET /api/model`(每个模型的完整 2.x 形状,`capabilities.input` 是输入模态数组),逐个模型取它最终认的值。
//
// 期望值手写字面量(抄自 models.dev 2026-09-23 快照与 2026-10-31 直连带图实测,出处同 v1 版):直连能看图的是 BYOK 目录 v4 里 image_input 为 true 的那些(#1851:
// glm-5.3-flash / MiniMax-M3 / MiniMax-M3.1-Flash / qwen4-max / qwen3.7-plus / qwen3.8-flash / kimi-k3.1-pro / deepseek-flash);平台模型一个都不能(网关聊天入口拒收图片);自定义节点只有用户声明的那个。
// 手段自证:同一份注入只删掉每个模型的输入能力(内联文档与 models 底表两处)⇒ 直连能看图的全部退回 false —— 证明「能看」来自注入,
// 不是引擎自己知道。v1 的第二个反向臂(id 恰好叫 `openai` 的自定义节点从 models.dev 继承到 image:true)在 2.x 上没有对象:注入给
// 引擎的 models 底表是 Code Puppy 自己的投影(`materializeGovernedModelsBase`),引擎离线、不合并外来的 models.dev 行,这里改判
// 「同名 openai 节点没声明就不能看图」。
//
// 本文件由同名 `.test.ts` 宿主起独立 `bun test` 子进程跑。HOME / XDG 全在临时沙箱里,绝不碰 owner 的数据目录。
import { afterAll, beforeAll, describe, expect, test } from "bun:test"
import fs from "node:fs"
import path from "node:path"
import { assertEngineSandboxed, engineSandbox } from "../../../ext/test-fixtures/engine-sandbox"
import { codepuppyEngine, scriptedModel, textOf, type Running } from "../../test-component/codepuppy-engine"
import { getModelCatalog } from "../../../ext/host/main/codepuppy-models"
import { pinAppliedCatalog, writeCatalogSnapshot } from "../../../ext/host/main/codepuppy-live-allowlist"
import { V4_PRODUCER_CATALOG, v4Snapshot } from "../../test-component/effective-catalog.fixture"
import bundledCatalog from "../../../ext/host/main/codepuppy-models.json"
import { customProviderSecretName, secretFilePath } from "../../../ext/host/main/codepuppy-secret-files"
import { writeCustomProviderTruth } from "./custom-provider-truth-write"

const sandbox = engineSandbox()
const model = scriptedModel()
const engines: Running[] = []

/** 手写期望:引擎应判「能看图」的全部 (provider, model)。 */
const EXPECTED_IMAGE = [
  "alibaba-byok/qwen3.7-plus",
  "alibaba-byok/qwen3.8-flash",
  "alibaba-byok/qwen4-max",
  "deepseek-byok/deepseek-flash",
  "minimax-byok/MiniMax-M3",
  "minimax-byok/MiniMax-M3.1-Flash",
  "moonshot-byok/kimi-k3.1-pro",
  "my-vision/vl-a",
  "zhipuai-byok/glm-5.3-flash",
]

beforeAll(async () => {
  await assertEngineSandboxed(sandbox)
})
afterAll(async () => {
  for (const engine of engines) await engine.close().catch(() => undefined)
  model.stop()
})

/** 一台「装好了平台目录、全部直连 key、两条自定义节点」的机器(在注入之前把这些放到注入读的位置)。`snapshot` 可以改写平台快照(O4)。 */
function machine(name: string, snapshot: (value: ReturnType<typeof v4Snapshot>) => ReturnType<typeof v4Snapshot> = (value) => value) {
  const userData = path.join(sandbox.root, `${name}-userdata`)
  const stateRoot = layoutPaths(path.join(sandbox.root, `${name}-userdata`)).state
  fs.mkdirSync(path.join(stateRoot, "engine"), { recursive: true })
  const plant = (secret: string) => {
    fs.mkdirSync(path.dirname(secretFilePath(userData, secret)), { recursive: true })
    fs.writeFileSync(secretFilePath(userData, secret), `sk-fake-${secret}`, { mode: 0o600 })
  }
  for (const secret of ["CODEPUPPY_API_KEY", ...getModelCatalog(userData).byokProviders.map((provider) => provider.keyEnv)]) plant(secret)
  // `#1556` AC1:平台段只来自已应用快照 —— 用上游 V4 producer fixture 写 LKG 并钉住(与生产写 LKG 同一映射)
  expect(writeCatalogSnapshot(userData, snapshot(v4Snapshot()))).toBe(true)
  pinAppliedCatalog(userData, 1)
  // 两条自定义记录:一条用户声明了 vl-a 能看图;一条 id 恰好与 models.dev 的 provider 同名、没声明任何东西
  writeCustomProviderTruth(
    layoutPaths(userData).customProviders,
    [
      { id: "my-vision", name: "My Vision", compat: "openai", baseURL: "https://vision.invalid/v1", models: ["vl-a", "text-b"], imageInput: ["vl-a"] },
      { id: "openai", name: "Same id as models.dev", compat: "openai", baseURL: "https://proxy.invalid/v1", models: ["gpt-5.4"] },
    ],
    writeLayerFile,
  )
  for (const id of ["my-vision", "openai"]) plant(customProviderSecretName(id))
  return codepuppyEngine({ sandbox, name, modelBaseURL: model.baseURL, platformModels: null })
}

/** `GET /api/model` 的一行(2.x 形状):`capabilities.input` 是输入模态的数组,`limit` 是引擎最终认的窗口与输出上限。 */
type Listed = { id: string; providerID: string; capabilities?: { input?: string[] }; limit?: { context?: number; output?: number } }

/** 注入里的每个 (provider, model) → 引擎最终认的 image 值;引擎没列出的记成 "<missing>"(不许静默当 false)。 */
async function verdicts(host: ReturnType<typeof machine>) {
  const engine = await host.start()
  engines.push(engine)
  const listed = ((await engine.send("GET", "/api/model")).json?.data ?? []) as Listed[]
  const injected = Object.entries(host.content.providers).flatMap(([provider, def]) => Object.keys((def as { models?: object }).models ?? {}).map((id) => `${provider}/${id}`))
  return Object.fromEntries(
    injected.map((key) => {
      const [provider, ...rest] = key.split("/")
      const input = listed.find((item) => item.providerID === provider && item.id === rest.join("/"))?.capabilities?.input
      return [key, Array.isArray(input) ? input.includes("image") : "<missing>"]
    }),
  ) as Record<string, boolean | "<missing>">
}

describe("REQ-228 #1420:真引擎的 capabilities.input.image —— 直连按目录、平台一律不能、自定义只认用户声明", () => {
  test("生产注入 ⇒ 引擎恰好判这五个能看图,其余(含全部平台模型、没声明的同名 openai 节点)都不能", async () => {
    const result = await verdicts(machine("image"))
    // 被测对象不是空集:平台、直连、自定义都真的进了引擎
    expect(Object.keys(result).filter((key) => key.startsWith("codepuppy/")).length, JSON.stringify(result)).toBeGreaterThanOrEqual(10)
    expect(Object.keys(result).filter((key) => key.includes("-byok/")).length).toBe(10)
    expect(Object.entries(result).filter(([, value]) => value === "<missing>")).toEqual([])
    expect(Object.entries(result).filter(([, value]) => value === true).map(([key]) => key).sort()).toEqual(EXPECTED_IMAGE)
    for (const [key, value] of Object.entries(result)) if (key.startsWith("codepuppy/")) expect({ key, image: value }).toEqual({ key, image: false })
    expect(result["openai/gpt-5.4"]).toBe(false)
  }, 90_000)

  test("手段自证:同一份注入只删掉每个模型的输入能力 ⇒ 包括非视觉模型都退回上游默认 image:true", async () => {
    const host = machine("image-stripped")
    const strip = (providers: Record<string, { models?: Record<string, { capabilities?: Record<string, unknown> }> }>) => {
      for (const def of Object.values(providers)) for (const item of Object.values(def.models ?? {})) delete item.capabilities?.input
    }
    strip(host.content.providers as never)
    const explicit = JSON.parse(fs.readFileSync(host.injection.config.file!, "utf8"))
    strip(explicit.providers)
    fs.writeFileSync(host.injection.config.file!, JSON.stringify(explicit))
    const file = host.injection.models.file
    if (file) {
      const base = JSON.parse(fs.readFileSync(file, "utf8")) as Record<string, { models?: Record<string, { capabilities?: Record<string, unknown>; modalities?: unknown }> }>
      for (const def of Object.values(base)) for (const item of Object.values(def.models ?? {})) {
        delete item.capabilities?.input
        delete item.modalities
      }
      fs.writeFileSync(file, JSON.stringify(base))
    }
    const result = await verdicts(host)
    expect(Object.keys(result).length).toBeGreaterThan(EXPECTED_IMAGE.length)
    for (const [key, image] of Object.entries(result)) expect({ key, image }).toEqual({ key, image: true })
    expect(result["my-vision/text-b"]).toBe(true)
    expect(result["openai/gpt-5.4"]).toBe(true)
  }, 90_000)
})

// ── `#1896` AC-01(L2):同一台真引擎,`limit` 逐模型等于目录值 ─────────────────────────────────────────────────
// 平台取 V4 producer 的 `limits`,直连取 BYOK 目录(随包首启引导 v7)的 context_window / max_output_tokens;自定义节点没有目录上限,
// 保持 `#1894` 的保守窗口与未知输出(0)。期望值取两份目录原文,不经投影。要看的是引擎合并之后的值:models 底表里每个模型写着
// `limit: { 0, 0 }`(engine-explicit-config.ts governedModelsBase),内联文档里的值必须盖过它。
const CONSERVATIVE = { context: 128_000, output: 0 }
const catalogLimits = (): Record<string, { context: number; output: number }> => ({
  ...Object.fromEntries(
    V4_PRODUCER_CATALOG.data.map((row) => [`codepuppy/${row.id}`, { context: row.limits.context_window, output: row.limits.max_output_tokens }]),
  ),
  ...Object.fromEntries(
    bundledCatalog.byokCatalog.providers.flatMap((provider) =>
      provider.models.map((model) => [`${provider.id}-byok/${model.id}`, { context: model.context_window, output: model.max_output_tokens }]),
    ),
  ),
  "my-vision/vl-a": CONSERVATIVE,
  "my-vision/text-b": CONSERVATIVE,
  "openai/gpt-5.4": CONSERVATIVE,
})

/** 注入里的每个 (provider, model) → 引擎最终认的 limit;引擎没列出的记成 "<missing>"。 */
async function limits(host: ReturnType<typeof machine>) {
  const engine = await host.start()
  engines.push(engine)
  const listed = ((await engine.send("GET", "/api/model")).json?.data ?? []) as Listed[]
  const injected = Object.entries(host.content.providers).flatMap(([provider, def]) => Object.keys((def as { models?: object }).models ?? {}).map((id) => `${provider}/${id}`))
  return Object.fromEntries(
    injected.map((key) => {
      const [provider, ...rest] = key.split("/")
      const limit = listed.find((item) => item.providerID === provider && item.id === rest.join("/"))?.limit
      return [key, limit ? { context: limit.context, output: limit.output } : "<missing>"]
    }),
  ) as Record<string, { context?: number; output?: number } | "<missing>">
}

describe("L2:真引擎的 limit —— 平台与直连逐模型等于目录值,自定义节点保持保守窗口", () => {
  test("生产注入 ⇒ GET /api/model 的 limit 逐模型等于目录值(平台与直连都不出现 0 或 128000)", async () => {
    const result = await limits(machine("limit"))
    expect(Object.keys(result).filter((key) => key.startsWith("codepuppy/")).length).toBe(V4_PRODUCER_CATALOG.data.length)
    expect(result).toEqual(catalogLimits())
  }, 90_000)

  test("手段自证:同一份注入去掉每个模型的内联 limit ⇒ 平台与直连没有一个还等于目录值", async () => {
    const host = machine("limit-stripped")
    const strip = (providers: Record<string, { models?: Record<string, { limit?: unknown }> }>) => {
      for (const def of Object.values(providers)) for (const item of Object.values(def.models ?? {})) delete item.limit
    }
    strip(host.content.providers as never)
    const explicit = JSON.parse(fs.readFileSync(host.injection.config.file!, "utf8"))
    strip(explicit.providers)
    fs.writeFileSync(host.injection.config.file!, JSON.stringify(explicit))
    const result = await limits(host)
    const expected = catalogLimits()
    const catalogued = Object.keys(expected).filter((key) => key.startsWith("codepuppy/") || key.includes("-byok/"))
    expect(catalogued.length).toBeGreaterThan(V4_PRODUCER_CATALOG.data.length)
    for (const key of catalogued) expect({ key, limit: result[key] }).not.toEqual({ key, limit: expected[key] })
  }, 90_000)
})

// ── `#1896` AC-01(O4):真引擎 + 真 ext,经会话 API 发一句,模型桩收到的 max_tokens ─────────────────────────────────────
// 大窗口平台行 deepseek-v4-flash(上限 384000 > 引擎自己的 256000):短提示 ⇒ 等于 384000(网关仍按 route 上限封顶)。
// 小窗口行(把 glm-5.3-flashx 改成窗口 40000、上限 30000)配长提示:引擎按剩余窗口收窄 ⇒ 小于 30000,且 max_tokens + ⌈字符数 / 4⌉
// 不超过窗口。手段自证:同一份注入去掉内联 limit ⇒ 两行都回落到引擎的 32000(没有真实上限时引擎只能用自己的兜底)。
const SMALL_WINDOW = { context: 40_000, output: 30_000 }
const smallWindow = (value: ReturnType<typeof v4Snapshot>) => ({
  ...value,
  models: value.models.map((row) => (row.id === "glm-5.3-flashx" ? { ...row, limits: SMALL_WINDOW } : row)),
})
// 36,000 字(约 9,000 token):够让引擎按剩余窗口收窄到 30000 以下,又不触发自动压缩 —— 40000 的窗口留 16000 给回复,
// 请求超过 24000 就先压缩。`#1897` 起工具表多了 10 个原生 cloud_*(24 → 34),60,000 字那一版连同工具说明越过了这条线,
// 压缩把长提示换成摘要后主请求里就找不到它了。
const LONG_PROMPT = "上下文填充。".repeat(6_000)

async function maxTokensOf(host: ReturnType<typeof machine>, modelID: string, text: string) {
  const engine = await host.start()
  engines.push(engine)
  const before = model.requests.length
  const created = await engine.send("POST", "/api/session", { location: { directory: host.projectDirectory }, model: { id: modelID, providerID: "codepuppy" } })
  expect(created.status).toBe(200)
  const sessionID = created.json.data.id as string
  await engine.send("POST", `/api/session/${sessionID}/prompt`, { text })
  await engine.send("POST", `/api/experimental/session/${sessionID}/wait`)
  // 这一轮里引擎还会发起标题请求(没有工具、引擎不给输出上限);判的是带工具的那次主请求。
  const sent = model.requests
    .slice(before)
    .filter((request) => request.tools.length > 0 && request.messages.some((message) => message.role === "user" && textOf(message.content).includes(text.slice(0, 40))))
  expect(sent.length, JSON.stringify(model.requests.slice(before).map((request) => ({ tools: request.tools.length, maxTokens: request.maxTokens })))).toBe(1)
  return sent[0]!.maxTokens
}

describe("O4:真引擎请求的 max_tokens —— 目录真实上限、不越过剩余窗口", () => {
  test("大窗口平台行短提示 ⇒ 384000;小窗口行长提示 ⇒ 按剩余窗口收窄且不越过窗口", async () => {
    const host = machine("budget", smallWindow)
    expect(await maxTokensOf(host, "deepseek-v4-flash", "ping")).toBe(384_000)
    const small = await maxTokensOf(host, "glm-5.3-flashx", LONG_PROMPT)
    expect(small).toBeDefined()
    expect(small!).toBeLessThan(SMALL_WINDOW.output)
    expect(small! + Math.ceil(LONG_PROMPT.length / 4)).toBeLessThanOrEqual(SMALL_WINDOW.context)
  }, 120_000)

  test("手段自证:同一份注入去掉内联 limit ⇒ 两行都回落到引擎的 32000", async () => {
    const host = machine("budget-stripped", smallWindow)
    const strip = (providers: Record<string, { models?: Record<string, { limit?: unknown }> }>) => {
      for (const def of Object.values(providers)) for (const item of Object.values(def.models ?? {})) delete item.limit
    }
    strip(host.content.providers as never)
    const explicit = JSON.parse(fs.readFileSync(host.injection.config.file!, "utf8"))
    strip(explicit.providers)
    fs.writeFileSync(host.injection.config.file!, JSON.stringify(explicit))
    expect(await maxTokensOf(host, "deepseek-v4-flash", "ping")).toBe(32_000)
    expect(await maxTokensOf(host, "glm-5.3-flashx", LONG_PROMPT)).toBe(32_000)
  }, 120_000)
})
