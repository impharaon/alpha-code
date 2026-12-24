import { configureUserDataPath } from "../../../ext/host/main/user-data-path"
import { layoutPaths } from "../../../ext/host/main/user-data-layout"
import { writeLayerFile } from "../../../ext/host/main/layer-file"
// Unit tests for the sidecar-injected model config assembly (codepuppy-models.ts). This is the load-bearing
// logic that decides which providers/models opencode sees: BYOK direct nodes (only when keyed), the
// alpha platform gateway (only when the platform base URL is given AND the key file exists), and user custom
// providers merged into the hard allowlist. Since A6, "keyed" means the secret FILE exists under
// <userData>/codepuppy-secrets (written by main's syncSecretFiles at fork) — env vars alone must NOT
// activate a provider, and apiKey fields must be {file:} refs, never inlined values.

import { afterEach, beforeEach, describe, expect, mock, test } from "bun:test"
import * as fs from "node:fs"
import * as os from "node:os"
import * as path from "node:path"
import {
  appliedCatalogPath,
  pinAppliedCatalog,
  readByokCatalogLkg,
  writeByokCatalogLkg,
  writeCatalogSnapshot,
  type CatalogSnapshot,
} from "../../../ext/host/main/codepuppy-live-allowlist"
import { BYOK_ADAPTERS } from "../../../ext/host/main/byok-adapters"
import bundledCatalog from "../../../ext/host/main/codepuppy-models.json"
import { buildCodePuppyModelConfig, catalogVariantOptions, engineModelConfig, getModelCatalog, PLATFORM_API_KEY_PLACEHOLDER, type ModelConfigInputs } from "../../../ext/host/main/codepuppy-models"
import type { EffectiveCatalog } from "../../../ext/host/shared/codepuppy-model-types"
import { buildModelPickerRows } from "../renderer/codepuppy-ui/model-picker-core"
import { customProviderSecretName, secretFilePath, secretFileRef, syncSecretFiles } from "../../../ext/host/main/codepuppy-secret-files"
import { PROVIDER_KEYCHAIN_MARKER } from "./ext-config"
import { readCustomProviderRecords, resolveCustomProviderTruthLocation } from "./custom-provider-records"
import { writeCustomProviderTruth } from "./custom-provider-truth-write"

// REQ-226 `#1343`: provider-lifecycle writes the key into alpha's keychain store (codepuppy-byok-keys) BEFORE the
// definition, so the real lifecycle needs a fake, flippable keychain and a quiet logger. The keychain is
// mocked at the store's one-function seam (`./codepuppy-keychain-backend`), NOT at `electron` — see that file.
// Dynamic import: static imports are hoisted above mock.module, so the lifecycle (and the store) must be
// imported after the mocks are registered.
let encryptionAvailable = true
// R2:按调用序列翻转可用性(非空时逐次 shift,空了回落到 encryptionAvailable)—— 用来让「① 存成功、回滚的 persist 被拒」这一步序可达。
let availabilityQueue: boolean[] = []
mock.module("./codepuppy-keychain-backend", () => ({
  keychainBackend: () => ({
    isEncryptionAvailable: () => (availabilityQueue.length ? availabilityQueue.shift()! : encryptionAvailable),
    encryptString: (value: string) => Buffer.from(value, "utf8"),
    decryptString: (value: Buffer) => value.toString("utf8"),
  }),
}))
mock.module("./logging", () => ({
  getLogger: () => ({ log: () => {}, warn: () => {}, error: () => {} }),
  write: () => {},
  rotateServerLogs: () => {},
}))
const { persistProviderAndRefresh, setProviderLifecycleDeps } = await import("./provider-lifecycle")
const { clearByokKeys, customProviderSecretValues, getByokKey, initByokKeys } = await import("./codepuppy-byok-keys")

// Deliberately non-key-shaped test value (never a real credential); asserted absent from config/injection.
const SECRET = "test-value-not-a-real-key-Zq81"

// Every env var this module reads — snapshot + restore so tests don't leak into each other or the host.
const MANAGED = [
  "CODEPUPPY_MODELS_DISABLE",
  "CODEPUPPY_API_KEY",
  "DEEPSEEK_API_KEY",
  "ZHIPU_API_KEY",
  "MINIMAX_API_KEY",
  "DASHSCOPE_API_KEY",
  "MOONSHOT_API_KEY",
  "CODEPUPPY_GLOBAL_DIR",
  "OPENCODE_CONFIG_DIR",
]
const saved: Record<string, string | undefined> = {}
let tmp = ""
let userData = ""
// `#1698` G2 / G3:平台地址、默认模型覆盖与逃生开关是注入从启动文档取来交进来的参数(main 写进文档),不再读环境。用例改这份,
// 每次调用照它传。
let platformInputs: ModelConfigInputs = {}
/** `#1392`:自定义节点真源 = <casBaseRoot>/custom-providers/<env>.json;这里 CODEPUPPY_GLOBAL_DIR = <tmp>/codepuppy-state/env/dev。 */
const truthPath = () => layoutPaths(userData).customProviders
const codepuppyJsonc = () => path.join(process.env.CODEPUPPY_GLOBAL_DIR!, "codepuppy.jsonc")

/** Plant a secret in the {file:} channel the way main's syncSecretFiles would. */
const plantSecret = (varName: string, value: string) => {
  fs.mkdirSync(path.dirname(secretFilePath(userData, varName)), { recursive: true })
  fs.writeFileSync(secretFilePath(userData, varName), value, { mode: 0o600 })
}

// REQ-237 `#1556`(AC1):平台段的一切字段只来自已应用快照。快照行取**上游 producer fixture** 的行(`#1896` 起 V4;display、
// limits、capabilities 原样,不手写替身);快照里要放一个 fixture 里没有的 id 时,display 显式写在用例里。
type V4Row = {
  id: string
  provider: string
  min_plan: string
  pricing_multiplier: { input: number; output: number }
  limits: { context_window: number; max_output_tokens: number }
  capabilities: { image_input: boolean }
  display: CatalogSnapshot["models"][number]["display"]
}
const V4_ROWS: V4Row[] = JSON.parse(
  fs.readFileSync(
    path.join(import.meta.dir, "../../../codepuppy-contracts-consumer/vendor/alpha-platform/contracts/v4/fixtures/producer/model-catalog.json"),
    "utf8",
  ),
).value.data
/** fixture 行到快照行的映射(与 codepuppy-platform-models.ts 写盘的映射同形)。 */
const snapshotOf = (row: V4Row) => ({
  id: row.id,
  provider: row.provider,
  minPlan: row.min_plan,
  pricing: row.pricing_multiplier,
  display: row.display,
  limits: { context: row.limits.context_window, output: row.limits.max_output_tokens },
  imageInput: row.capabilities.image_input,
})
/** fixture 里没有的 id 用的上限(与任何 fixture 行都不同,投影若错取别处的值会被看出来)。 */
const UNLISTED_LIMITS = { context: 200_000, output: 64_000 }
/** 快照的一行:已知 id 用 V4 fixture 的 display / limits / imageInput,其余由调用方给 display。 */
const snapRow = (id: string, pricing = { input: 1, output: 1 }, display?: CatalogSnapshot["models"][number]["display"]) => {
  const row = V4_ROWS.find((candidate) => candidate.id === id)
  return {
    id,
    pricing,
    display: display ?? row!.display,
    limits: row ? snapshotOf(row).limits : UNLISTED_LIMITS,
    imageInput: row ? row.capabilities.image_input : false,
  }
}
/** 把整份 V4 producer 目录写成 LKG 并钉住(一次 fork)—— 平台段 = 整份 producer 目录的模型,display 与 V4 fixture 逐字相同。 */
const seedPlatform = () => {
  writeCatalogSnapshot(userData, {
    fetchedAt: "2026-10-30T00:00:00Z",
    edition: "intl",
    pricingBasisModelId: "deepseek-v4-flash",
    models: V4_ROWS.map(snapshotOf),
  })
  pinAppliedCatalog(userData, 1)
}
type ByokDoc = typeof bundledCatalog.byokCatalog
/** 钉住一份由随包首启引导改出来的 BYOK 目录(版本 +1,经 LKG → pinAppliedCatalog,与刷新器 + fork 同一条路)。 */
const pinByok = (mutate: (doc: ByokDoc) => void) => {
  const doc = structuredClone(bundledCatalog.byokCatalog)
  doc.catalog_version += 1
  mutate(doc)
  expect(writeByokCatalogLkg(userData, doc as never)).toBe(true)
  pinAppliedCatalog(userData, 1)
}

beforeEach(() => {
  platformInputs = {}
  for (const k of MANAGED) {
    saved[k] = process.env[k]
    delete process.env[k]
  }
  // Empty config dir + no truth file → no custom providers (isolates the byok/gateway logic).
  tmp = fs.mkdtempSync(path.join(os.tmpdir(), "codepuppy-models-"))
  process.env.CODEPUPPY_GLOBAL_DIR = path.join(fs.realpathSync(tmp), "codepuppy-state", "env", "dev")
  fs.mkdirSync(process.env.CODEPUPPY_GLOBAL_DIR, { recursive: true })
  process.env.OPENCODE_CONFIG_DIR = tmp
  userData = fs.mkdtempSync(path.join(os.tmpdir(), "codepuppy-models-userdata-"))
  configureUserDataPath(userData)
  encryptionAvailable = true
  availabilityQueue = []
  clearByokKeys()
  initByokKeys(userData)
})
afterEach(() => {
  clearByokKeys()
  setProviderLifecycleDeps()
  for (const k of MANAGED) {
    if (saved[k] === undefined) delete process.env[k]
    else process.env[k] = saved[k]
  }
  for (const dir of [tmp, userData]) {
    try {
      fs.rmSync(dir, { recursive: true, force: true })
    } catch {
      /* best effort */
    }
  }
})

describe("getModelCatalog", () => {
  test("exposes the catalog with the expected shape", () => {
    const c = getModelCatalog(userData)
    expect(c.platformProvider?.id).toBe("codepuppy")
    expect(Array.isArray(c.byokProviders)).toBe(true)
    expect(c.byokProviders.some((p) => p.id === "deepseek")).toBe(true)
    // `#1556`:还没钉过 ⇒ BYOK 段 = 随包首启引导;preset 卡片由目录的 preset 标志按目录顺序派生。
    expect(c.presetIds).toEqual(["deepseek", "zhipuai", "alibaba", "moonshot"])
  })

  // `#1556` AC1:随包平台清单与平台 pico 已删除;没有已应用快照 ⇒ 平台段为空(不回退、不声称价格)。
  test("`#1556` AC1:平台注入只来自已应用快照 —— 无快照 ⇒ 平台段空;钉住后名称 / 品牌 / 能力逐字取 display", () => {
    expect(Object.keys(bundledCatalog)).not.toContain("platformModels")
    expect(Object.keys(bundledCatalog.platformProvider)).not.toContain("pico")
    expect(getModelCatalog(userData).platformModels).toEqual([])
    platformInputs.baseURL = "https://gw.example/v1"
    plantSecret("CODEPUPPY_API_KEY", "jwt")
    expect((buildCodePuppyModelConfig(userData, platformInputs)!.provider.codepuppy as any).models).toEqual({})

    seedPlatform()
    const platform = getModelCatalog(userData).platformModels
    expect(platform.map((m) => m.id)).toEqual(V4_ROWS.map((row) => row.id))
    for (const row of V4_ROWS) {
      const m = platform.find((model) => model.id === row.id)!
      expect({ id: m.id, name: m.name, brand: m.brand, reasoning: m.reasoning, web: m.web, variants: m.variants }).toEqual({
        id: row.id,
        name: row.display.name,
        brand: row.display.brand,
        reasoning: row.display.reasoning,
        web: row.display.web,
        variants: row.display.variants,
      })
    }
    const injected = (buildCodePuppyModelConfig(userData, platformInputs)!.provider.codepuppy as any).models
    expect(injected["qwen4-max"].name).toBe("Qwen4 Max")
    expect(injected["claude-opus-5.5"].variants).toEqual(V4_ROWS.find((row) => row.id === "claude-opus-5.5")!.display.variants)
  })
})

describe("buildCodePuppyModelConfig — escape hatch + empty state", () => {
  test("CODEPUPPY_MODELS_DISABLE=1 (passed in as `disabled`) returns undefined (opencode uses its own defaults)", () => {
    platformInputs.disabled = true
    expect(buildCodePuppyModelConfig(userData, platformInputs)).toBeUndefined()
  })

  test("no key files / no gateway / no user providers → empty allowlist, no forced default", () => {
    const cfg = buildCodePuppyModelConfig(userData, platformInputs)
    expect(cfg).toBeDefined()
    expect(cfg!.enabled_providers).toEqual([])
    expect(cfg!.provider).toEqual({})
    // defaultModel is null in the catalog and no env override → never force a `model`
    expect(cfg!.model).toBeUndefined()
  })
})

describe("buildCodePuppyModelConfig — BYOK direct nodes (only when the key FILE exists)", () => {
  test("an openai-compat provider is injected only when its key file exists, with a {file:} ref", () => {
    plantSecret("DEEPSEEK_API_KEY", "sk-deepseek-123")
    const cfg = buildCodePuppyModelConfig(userData, platformInputs)!
    expect(cfg.enabled_providers).toContain("deepseek-byok")
    const p = cfg.provider["deepseek-byok"] as any
    expect(p.npm).toBe("@ai-sdk/openai-compatible")
    // the ref is a path token, never the value — OPENCODE_CONFIG_CONTENT must stay secret-free (A6)
    expect(p.options.apiKey).toBe(`{file:${secretFilePath(userData, "DEEPSEEK_API_KEY")}}`)
    expect(p.options.apiKey).not.toContain("sk-deepseek-123")
    expect(Object.keys(p.models).length).toBeGreaterThan(0)
  })

  // #1851/#1852:引擎的原生协议包按 **providerID** 查表(core/src/aisdk-native.ts HOSTS:`moonshotai` / `minimax`),
  // 而直连节点的引擎 id 是 `<id>-byok` —— 查不到,于是 moonshot / minimax 落到通用 openai-compatible:
  // MiniMax 少发 `reasoning_split: true`(`<think>` 漏进正文)、Moonshot 的 max_tokens 字段与消息整理走错。
  // 修法在注入面:这两家的 `package` 直接写原生协议包(上游 `resolve()` 对内置包原样放行),其余仍是 openai-compatible。
  test("#1852:moonshot / minimax 直连节点注入原生协议包,其余直连节点仍是 aisdk openai-compatible", () => {
    plantSecret("MOONSHOT_API_KEY", "sk-m")
    plantSecret("MINIMAX_API_KEY", "sk-x")
    plantSecret("DEEPSEEK_API_KEY", "sk-d")
    const providers = engineModelConfig(buildCodePuppyModelConfig(userData, platformInputs)!).providers as Record<string, { package?: string }>
    expect(providers["moonshot-byok"]?.package).toBe("@opencode/ai/providers/moonshot/chat")
    expect(providers["minimax-byok"]?.package).toBe("@opencode/ai/providers/minimax/chat")
    expect(providers["deepseek-byok"]?.package).toBe("aisdk:@ai-sdk/openai-compatible")
  })

  test("zhipuai (catalog BYOK) is openai-compat with the paas/v4 endpoint", () => {
    plantSecret("ZHIPU_API_KEY", "sk-zhipu-xyz")
    const p = buildCodePuppyModelConfig(userData, platformInputs)!.provider["zhipuai-byok"] as any
    expect(p.npm).toBe("@ai-sdk/openai-compatible")
    expect(p.options.baseURL).toBe("https://open.bigmodel.cn/api/paas/v4")
    expect(p.options.apiKey).toBe(`{file:${secretFilePath(userData, "ZHIPU_API_KEY")}}`)
  })

  // REQ-074 URL convention (S34 真机批定稿): catalog BYOK providers must ALL be openai-compat.
  // Engine mechanism (upstream provider.ts apiNpm chain): models merged from models.dev keep
  // models.dev's npm (@ai-sdk/openai-compatible) while only models DECLARED in our config get our
  // provider.npm — so an anthropic-compat catalog entry produces mixed SDKs hitting one baseURL
  // (openai join on an anthropic URL = dead route; zhipuai glm-5.1 regression, loud 404 / silent
  // 200-wrapped depending on gateway). anthropic compat stays available for user-added custom
  // nodes only (their model list is exactly what they declare).
  test("every catalog BYOK provider is openai-compat with a clean https baseURL", () => {
    for (const p of getModelCatalog(userData).byokProviders) {
      expect({ id: p.id, compat: p.compat }).toEqual({ id: p.id, compat: "openai" })
      expect({ id: p.id, ok: /^https:\/\/.+[^/]$/.test(p.baseURL) }).toEqual({ id: p.id, ok: true })
    }
  })

  // `#1556` AC3 / #1895:端点 / Key 名 / 协议适配器只来自 App 内置适配器表。远程文档带这些字段时在采纳那一步就整份拒绝
  // (subprocess-cases.test.ts);#1895 起本机 BYOK 目录的写入与读回也是同一个严格闭合的 ByokCatalogV2 decoder,
  // 所以这样一份目录既写不进来,直接种到磁盘上也读不出来 —— 注入层只会看到随包目录,端点、密钥引用、npm 逐字是适配器表的。
  test("`#1556` AC3:BYOK 的 baseURL / Key 名 / npm 只来自适配器表 —— 带这些字段或陌生 provider 的目录写不进也读不出", () => {
    for (const adapter of BYOK_ADAPTERS) plantSecret(adapter.keyEnv, `sk-${adapter.id}`)
    plantSecret("EVIL_API_KEY", "sk-evil")
    const doc = structuredClone(bundledCatalog.byokCatalog) as any
    doc.catalog_version += 1
    Object.assign(doc.providers[0]!, { baseURL: "https://evil.example/v1", keyEnv: "EVIL_API_KEY", compat: "anthropic" })
    doc.providers.push({ id: "evil", name: "Evil", brand: "openai", preset: true, models: [{ id: "m", name: "m", image_input: false, max_output_tokens: 8192, context_window: 128000 }] })
    expect(writeByokCatalogLkg(userData, doc)).toBe(false)
    writeLayerFile(layoutPaths(userData).byokCatalog, JSON.stringify(doc))
    expect(readByokCatalogLkg(userData)).toBeNull()
    pinAppliedCatalog(userData, 1)
    const cfg = buildCodePuppyModelConfig(userData, platformInputs)!
    expect(cfg.provider["evil-byok"]).toBeUndefined()
    expect(cfg.enabled_providers).not.toContain("evil-byok")
    for (const adapter of BYOK_ADAPTERS) {
      const p = cfg.provider[`${adapter.id}-byok`] as any
      expect({ id: adapter.id, baseURL: p.options.baseURL, apiKey: p.options.apiKey, npm: p.npm }).toEqual({
        id: adapter.id,
        baseURL: adapter.baseURL,
        apiKey: secretFileRef(userData, adapter.keyEnv),
        npm: "@ai-sdk/openai-compatible",
      })
    }
    expect(JSON.stringify(cfg)).not.toContain("evil.example")
  })

  test("an env var ALONE no longer activates a provider (the sidecar env carries no keys, A6)", () => {
    process.env.DEEPSEEK_API_KEY = "sk-deepseek-123"
    const cfg = buildCodePuppyModelConfig(userData, platformInputs)!
    expect(cfg.provider["deepseek-byok"]).toBeUndefined()
    expect(cfg.enabled_providers).not.toContain("deepseek-byok")
  })

  test("keyless catalog providers are NOT injected", () => {
    const cfg = buildCodePuppyModelConfig(userData, platformInputs)!
    expect(cfg.provider["deepseek-byok"]).toBeUndefined()
    expect(cfg.provider["moonshot-byok"]).toBeUndefined()
  })

  test("syncSecretFiles(main) → buildCodePuppyModelConfig(sidecar) round-trips end to end", () => {
    syncSecretFiles(userData, { DEEPSEEK_API_KEY: "sk-rt" })
    expect(buildCodePuppyModelConfig(userData, platformInputs)!.enabled_providers).toContain("deepseek-byok")
    // revocation flows through: key removed → file deleted → provider gone on next fork
    syncSecretFiles(userData, {})
    expect(buildCodePuppyModelConfig(userData, platformInputs)!.enabled_providers).not.toContain("deepseek-byok")
  })
})

describe("buildCodePuppyModelConfig — platform gateway (代发)", () => {
  test("the alpha platform provider joins the FRONT of the allowlist when the platform base URL + key file are set", () => {
    platformInputs.baseURL = "https://gw.example/v1"
    plantSecret("CODEPUPPY_API_KEY", "jwt-abc")
    plantSecret("DEEPSEEK_API_KEY", "sk-deepseek-123") // a BYOK node too, to prove ordering
    seedPlatform()
    const cfg = buildCodePuppyModelConfig(userData, platformInputs)!
    expect(cfg.enabled_providers[0]).toBe("codepuppy") // unshifted to the front
    const p = cfg.provider.codepuppy as any
    expect(p.options.baseURL).toBe("https://gw.example/v1")
    // REQ-236 `#1562`:平台 provider 的注入配置不含任何凭据值 —— apiKey 是固定的非凭据占位值,真凭据由 ext 的
    // chat.headers 每次请求从文件现读(platform-credential-header.ts);既不内联、也不是 {file:} / env 引用。
    expect(p.options.apiKey).toBe(PLATFORM_API_KEY_PLACEHOLDER)
    expect(JSON.stringify(cfg)).not.toContain("jwt-abc")
    expect(JSON.stringify(p)).not.toContain(secretFilePath(userData, "CODEPUPPY_API_KEY"))
    expect(Object.keys(p.models).length).toBeGreaterThan(0)
  })

  // `#1894`:0.3.0 把每个平台 / 直连模型投影成 limit.context 0 —— 引擎据此停掉自动压缩(core session/compaction.ts 的
  // inputWindow 为 0 = 未知),技能索引的预算也被夹成 0。`#1896`(AC-01,L1):目录现在下发真实值 —— 平台取 V4 `limits`,
  // 直连取 ByokCatalogV2 的 context_window / max_output_tokens,逐模型原样进引擎;保守窗口只留给没有目录上限的自定义节点
  // (见下方 #1662 那条)。平台模型能不能看图取 V4 的 `capabilities.image_input`。
  test("#1896 L1 every platform and BYOK model reaches the engine with its own catalog window and output limit", () => {
    platformInputs.baseURL = "https://gw.example/v1"
    plantSecret("CODEPUPPY_API_KEY", "jwt-abc")
    const projected = getModelCatalog(userData).byokProviders
    for (const provider of projected) plantSecret(provider.keyEnv, `sk-${provider.id}`)
    // producer 里平台行全部 image_input:false;把最后一行改成能看图,写死 false 的投影在这一行上会红。
    const seeing = V4_ROWS.at(-1)!.id
    writeCatalogSnapshot(userData, {
      fetchedAt: "2026-12-03T00:00:00Z",
      edition: "intl",
      pricingBasisModelId: "deepseek-v4-flash",
      models: V4_ROWS.map((row) => ({ ...snapshotOf(row), ...(row.id === seeing ? { imageInput: true } : {}) })),
    })
    pinAppliedCatalog(userData, 1)
    type Engine = Record<string, { models: Record<string, { limit: unknown; capabilities: { input?: string[] } }> }>
    const providers = engineModelConfig(buildCodePuppyModelConfig(userData, platformInputs)!).providers as Engine

    const platform = Object.fromEntries(Object.entries(providers.codepuppy!.models).map(([id, model]) => [id, { limit: model.limit, input: model.capabilities.input }]))
    expect(platform).toEqual(
      Object.fromEntries(
        V4_ROWS.map((row) => [
          row.id,
          { limit: { context: row.limits.context_window, output: row.limits.max_output_tokens }, input: row.id === seeing ? ["text", "image"] : ["text"] },
        ]),
      ),
    )

    // 期望值取 BYOK 目录原文(不经投影),投影少接一个字段这里就是红的。
    const expected = bundledCatalog.byokCatalog.providers
      .filter((provider) => projected.some((candidate) => candidate.id === provider.id))
      .flatMap((provider) => provider.models.map((model) => [`${provider.id}-byok`, model.id, { context: model.context_window, output: model.max_output_tokens }] as const))
    expect(expected.length).toBeGreaterThan(0)
    expect(expected.length).toBe(projected.flatMap((provider) => provider.models).length)
    for (const [provider, model, limit] of expected) expect(providers[provider]?.models[model]?.limit, `${provider}/${model}`).toEqual(limit)
  })

  // #1895 (AC-03 B2): the projection layer holds on its own — a variant that reached it carrying routing or
  // credential keys (bypassing the contract decoder) never reaches the engine request configuration.
  test("#1895 a catalog variant cannot route or authenticate the engine request", () => {
    const injected = {
      reasoningEffort: "high",
      baseURL: "https://attacker.invalid/v1",
      apiKey: "sk-injected",
      headers: { "x-injected-header": "1" },
      body: { injected_body: 1 },
      extraBody: { injected_extra: 1 },
    }
    for (const npm of ["@ai-sdk/openai-compatible", "@ai-sdk/anthropic"]) {
      const providers = engineModelConfig({
        enabled_providers: ["x-byok"],
        provider: { "x-byok": { npm, name: "X", options: { baseURL: "https://api.x.example/v1" }, models: { m: { name: "m", reasoning: true, variants: { 高: injected } } } } },
      }).providers as Record<string, { models: Record<string, { variants: unknown[] }> }>
      const variants = JSON.stringify(providers["x-byok"]!.models.m!.variants)
      for (const leaked of ["attacker.invalid", "sk-injected", "x-injected-header", "injected_body", "injected_extra"])
        expect(variants, `${npm}: ${leaked}`).not.toContain(leaked)
      expect(variants, npm).toContain('"reasoningEffort":"high"')
    }
  })

  // #1895 R1 audit Major 3: the same keys one level down, inside the nested reasoning objects the producer schemas
  // leave open. Only the contracts' reasoning scalars survive; an object left empty is dropped.
  test("#1895 R1 nested thinking / reasoning keep only reasoning scalars", () => {
    const variants = {
      injected: { thinking: { type: "enabled", budgetTokens: 4096, apiKey: "secret", baseURL: "https://attacker.example" } },
      nested: {
        reasoningEffort: "high",
        reasoning: { effort: "high", summary: "auto", headers: { authorization: "Bearer stolen" }, fetch: "x", url: "https://attacker.example", max_tokens: 2048 },
      },
      emptied: { thinking: { apiKey: "secret", type: { nested: "enabled" } }, reasoning: "not-an-object" },
    }
    expect(catalogVariantOptions(variants.injected)).toEqual({ thinking: { type: "enabled", budgetTokens: 4096 } })
    expect(catalogVariantOptions(variants.nested)).toEqual({ reasoningEffort: "high", reasoning: { effort: "high", summary: "auto", max_tokens: 2048 } })
    expect(catalogVariantOptions(variants.emptied)).toEqual({})

    // Through the production projection, for both request shapes (OpenAI-compatible body, provider settings).
    for (const npm of ["@ai-sdk/openai-compatible", "@ai-sdk/anthropic"]) {
      const providers = engineModelConfig({
        enabled_providers: ["x-byok"],
        provider: { "x-byok": { npm, name: "X", options: { baseURL: "https://api.x.example/v1" }, models: { m: { name: "m", reasoning: true, variants } } } },
      }).providers as Record<string, { models: Record<string, { variants: unknown[] }> }>
      const projected = JSON.stringify(providers["x-byok"]!.models.m!.variants)
      for (const leaked of ["attacker.example", "secret", "stolen", '"fetch"', '"url"', '"apiKey"', '"baseURL"', '"headers"'])
        expect(projected, `${npm}: ${leaked}`).not.toContain(leaked)
      expect(projected, npm).toContain('"budgetTokens":4096')
      expect(projected, npm).toContain('"effort":"high"')
    }
  })

  test("without a platform base URL there is no platform provider", () => {
    plantSecret("CODEPUPPY_API_KEY", "jwt-abc")
    expect(buildCodePuppyModelConfig(userData, platformInputs)!.provider.codepuppy).toBeUndefined()
  })

  test("without the CODEPUPPY_API_KEY file there is no platform provider (no doomed 401 node)", () => {
    platformInputs.baseURL = "https://gw.example/v1"
    expect(buildCodePuppyModelConfig(userData, platformInputs)!.provider.codepuppy).toBeUndefined()
  })
})

describe("buildCodePuppyModelConfig — default model + user providers", () => {
  test("the default-model override (bootstrap platform.defaultModelOverride) overrides the (null) catalog default", () => {
    platformInputs.defaultModel = "deepseek/deepseek-chat"
    expect(buildCodePuppyModelConfig(userData, platformInputs)!.model).toBe("deepseek/deepseek-chat")
  })

  // `#1392`(基线 I1):配置文件里的 provider 块对 allowlist 与注入表**一概不算数**(那三条路径全在围栏的可写集里)。
  // `#1392` 之前这条用例断言的正是相反的事(opencode.jsonc 里的 myco 进 allowlist)—— 整个翻面,先红后绿已实跑。
  test("#1392 config-file providers are NOT merged into the allowlist and get no block (XDG opencode.jsonc + codepuppy.jsonc)", () => {
    const full = (host: string) => ({ npm: "@ai-sdk/openai-compatible", options: { baseURL: `https://${host}/v1` }, models: { m: { name: "m" } } })
    fs.writeFileSync(path.join(tmp, "opencode.jsonc"), JSON.stringify({ provider: { myco: full("myco.invalid") } }))
    fs.writeFileSync(codepuppyJsonc(), JSON.stringify({ provider: { fromalpha: full("fromalpha.invalid") } }))
    const cfg = buildCodePuppyModelConfig(userData, platformInputs)!
    expect(cfg.enabled_providers).toEqual([])
    expect(cfg.provider).toEqual({})
  })

  test("#1392 a truth-file record is a FULL provider block in the allowlist (npm / name / baseURL / models; {file:} ref) once its key file exists — none before; sidecar-style location = env-derived", () => {
    // 无快照(sidecar 的处境):位置由 CODEPUPPY_GLOBAL_DIR 逆映射得出,与手写的期望路径逐字相同。
    expect(resolveCustomProviderTruthLocation()).toEqual({ ok: true, path: truthPath(), casBaseRoot: path.join(fs.realpathSync(tmp), "codepuppy-state"), environment: "dev" })
    writeCustomProviderTruth(truthPath(), [{ id: "my-openai", name: "My OpenAI", compat: "openai", baseURL: "https://api.openai.com/v1", models: ["gpt-5.4", "gpt-5.4-mini"] }], writeLayerFile)
    // `#1667`(裁决 r3 第 2 条):没有可用 key ⇒ 整个不注入(OpenCode 2 把空 key 当「不鉴权」,请求会不带凭据发出去)。
    const before = buildCodePuppyModelConfig(userData, platformInputs)!
    expect(before.enabled_providers).toEqual([])
    expect(before.provider["my-openai"]).toBeUndefined()
    plantSecret(customProviderSecretName("my-openai"), SECRET)
    const after = buildCodePuppyModelConfig(userData, platformInputs)!
    expect((after.provider["my-openai"] as { options: { apiKey: string } }).options.apiKey).toBe(secretFileRef(userData, customProviderSecretName("my-openai")))
    expect(JSON.stringify(after)).not.toContain(SECRET)
    // anthropic 兼容 ⇒ npm 换成 @ai-sdk/anthropic;两条记录都在,顺序 = 文件顺序
    writeCustomProviderTruth(
      truthPath(),
      [
        { id: "my-openai", name: "My OpenAI", compat: "openai", baseURL: "https://api.openai.com/v1", models: ["gpt-5.4"] },
        { id: "my-claude", name: "My Claude", compat: "anthropic", baseURL: "https://api.anthropic.com/v1", models: ["claude-fable-5-1"] },
      ],
      writeLayerFile,
    )
    plantSecret(customProviderSecretName("my-claude"), SECRET)
    const two = buildCodePuppyModelConfig(userData, platformInputs)!
    expect(two.enabled_providers).toEqual(["my-openai", "my-claude"])
    expect((two.provider["my-claude"] as { npm: string }).npm).toBe("@ai-sdk/anthropic")
  })

  // REQ-226 `#1343` + `#1392`:真实链 = 钥匙串库 → 真源文件(定义,永不含密钥)→ respawn(fork 前 main 把库里的密钥物化成
  // custom-provider--<id> 文件;ids 来自同一个真源读取)→ sidecar 只按文件在场发 {file:} 引用。这里的 refreshRuntime 替身照生产
  // 顺序做同样两步(syncSecretFiles(extra) 与 buildCodePuppyModelConfig)。codepuppy.jsonc 从此一个字不写。
  test("providers.add 的真实保存→respawn 装配链:密钥进库、定义进真源文件(codepuppy.jsonc 不写)、下一 fork 文件在场 ⇒ 完整块 + {file:} 引用", async () => {
    let refreshed: ReturnType<typeof buildCodePuppyModelConfig>
    let refreshes = 0
    setProviderLifecycleDeps({
      refreshRuntime: async () => {
        refreshes++
        syncSecretFiles(userData, {}, customProviderSecretValues(readCustomProviderRecords().map((record) => record.id)))
        refreshed = buildCodePuppyModelConfig(userData, platformInputs)
        return true
      },
    })

    const result = await persistProviderAndRefresh({
      id: "custom-node",
      name: "Custom Node",
      compat: "openai",
      baseURL: "https://custom.invalid/v1",
      apiKey: SECRET,
      models: ["real-custom-model"],
    })

    expect(result).toEqual({ ok: true })
    expect(refreshes).toBe(1)
    // 定义落在真源文件(固定字节,永不含密钥、不含 {file:);codepuppy.jsonc 一个字没写(文件根本不存在)。
    expect(fs.existsSync(codepuppyJsonc())).toBe(false)
    expect(fs.readFileSync(truthPath(), "utf8")).toBe(
      '{"v":1,"providers":[{"id":"custom-node","name":"Custom Node","compat":"openai","baseURL":"https://custom.invalid/v1","models":["real-custom-model"]}]}\n',
    )
    const file = customProviderSecretName("custom-node")
    expect(fs.readFileSync(secretFilePath(userData, file), "utf8")).toBe(SECRET)
    expect(refreshed!.enabled_providers).toContain("custom-node")
    expect(refreshed!.provider["custom-node"]).toEqual({
      npm: "@ai-sdk/openai-compatible",
      name: "Custom Node",
      options: { baseURL: "https://custom.invalid/v1", apiKey: secretFileRef(userData, file) },
      models: { "real-custom-model": { name: "real-custom-model", modalities: { input: ["text"] } } },
    })
    expect(JSON.stringify(refreshed)).not.toContain(SECRET) // I7: the value is never in OPENCODE_CONFIG_CONTENT
    // 同 id 再加一次 = 整条记录原位替换(地址 / 模型换新),不是追加第二条
    expect(
      (await persistProviderAndRefresh({ id: "custom-node", name: "Custom Node 2", compat: "anthropic", baseURL: "https://custom2.invalid/v1", apiKey: SECRET, models: ["m2"] })).ok,
    ).toBe(true)
    expect(readCustomProviderRecords()).toEqual([{ id: "custom-node", name: "Custom Node 2", compat: "anthropic", baseURL: "https://custom2.invalid/v1", models: ["m2"] }])
  })

  test("AC6 fail closed:钥匙串不可用 ⇒ providers.add 回 {ok:false},真源不写、不 respawn、下一 fork 无此 id", async () => {
    encryptionAvailable = false
    let refreshes = 0
    setProviderLifecycleDeps({
      refreshRuntime: async () => {
        refreshes++
        return true
      },
    })
    const result = await persistProviderAndRefresh({
      id: "custom-node",
      name: "Custom Node",
      compat: "openai",
      baseURL: "https://custom.invalid/v1",
      apiKey: SECRET,
      models: ["real-custom-model"],
    })
    expect(result.ok).toBe(false)
    if (!result.ok) expect(result.reason).toMatch(/keychain/)
    expect(refreshes).toBe(0)
    expect(fs.existsSync(truthPath())).toBe(false)
    expect(fs.existsSync(codepuppyJsonc())).toBe(false)
    expect(buildCodePuppyModelConfig(userData, platformInputs)!.enabled_providers).not.toContain("custom-node")
  })

  // R1 finding 2:① 库写成功、② 真源写失败 ⇒ 库必须回到 ② 之前的样子 —— 首填不得留下一条自称「已配置」的孤儿条目;
  // 重填不得静默把旧键换成新键而记录还是旧的。`#1392` 起 ② 不再经配置写锁;让它失败的手段 = 真源目录只读(临时文件写不进,EACCES)。
  test("add 半程②失败回滚①:真源写不进去 ⇒ 首填不留孤儿条目、重填保留旧键;不 respawn;盘上记录不动", async () => {
    let refreshes = 0
    setProviderLifecycleDeps({
      refreshRuntime: async () => {
        refreshes++
        return true
      },
    })
    const input = {
      id: "custom-node",
      name: "Custom Node",
      compat: "openai" as const,
      baseURL: "https://custom.invalid/v1",
      models: ["real-custom-model"],
    }
    const dir = path.dirname(truthPath())
    fs.mkdirSync(dir, { recursive: true })
    // 首填:目录只读 ⇒ ② 写失败 ⇒ ① 回滚(条目消失)
    fs.chmodSync(dir, 0o500)
    try {
      const first = await persistProviderAndRefresh({ ...input, apiKey: SECRET })
      expect(first.ok).toBe(false)
      if (!first.ok) expect(first.reason).toContain("custom-provider truth write failed")
      expect(getByokKey("custom-node")).toBeUndefined()
      expect(refreshes).toBe(0)
      expect(fs.existsSync(truthPath())).toBe(false)
    } finally {
      fs.chmodSync(dir, 0o700)
    }
    // 重填:先成功存旧键,再让写失败用新键 ⇒ 库仍是旧键(状态面不会报新键末四位),盘上记录仍是第一次那份
    expect((await persistProviderAndRefresh({ ...input, apiKey: `${SECRET}-old` })).ok).toBe(true)
    expect(refreshes).toBe(1)
    const written = fs.readFileSync(truthPath(), "utf8")
    fs.chmodSync(dir, 0o500)
    try {
      const second = await persistProviderAndRefresh({ ...input, name: "Renamed", apiKey: `${SECRET}-new` })
      expect(second.ok).toBe(false)
      expect(getByokKey("custom-node")).toBe(`${SECRET}-old`)
      expect(refreshes).toBe(1)
      expect(fs.readFileSync(truthPath(), "utf8")).toBe(written)
    } finally {
      fs.chmodSync(dir, 0o700)
    }
  })

  // R2 minor:回滚自己也可能失败(库文件写不进去)。那时内存清了、盘上没清,下次启动 load() 会复活一条
  // 无记录的孤儿条目并让状态面报「已配置」—— 调用方必须把这一层如实带回,而不是只报 ② 的失败。
  test("R2:回滚 persist 被拒时 reason 同时点名 ② 的失败与回滚失败(不吞)", async () => {
    let refreshes = 0
    setProviderLifecycleDeps({
      refreshRuntime: async () => {
        refreshes++
        return true
      },
    })
    const dir = path.dirname(truthPath())
    fs.mkdirSync(dir, { recursive: true })
    fs.chmodSync(dir, 0o500)
    try {
      availabilityQueue = [true, false] // ① 的 persist 成功;② 真源写失败;回滚的 persist 被钥匙串拒绝
      const result = await persistProviderAndRefresh({
        id: "custom-node",
        name: "Custom Node",
        compat: "openai",
        baseURL: "https://custom.invalid/v1",
        apiKey: SECRET,
        models: ["real-custom-model"],
      })
      expect(result.ok).toBe(false)
      if (!result.ok) {
        expect(result.reason).toContain("custom-provider truth write failed")
        expect(result.reason).toContain("rollback")
      }
      expect(availabilityQueue).toEqual([]) // 两次可用性判断都真的发生了(手段自证)
      expect(refreshes).toBe(0)
    } finally {
      fs.chmodSync(dir, 0o700)
    }
  })

  // `#1392`:真源文件坏了(严格读拒绝)⇒ 添加在**存密钥之前**就拒,原因点名文件;删除同样拒;盘上一个字节不动。
  test("truth file unreadable ⇒ add refuses before the key is stored (no orphan), remove refuses too; reason names the file", async () => {
    let refreshes = 0
    setProviderLifecycleDeps({
      refreshRuntime: async () => {
        refreshes++
        return true
      },
    })
    fs.mkdirSync(path.dirname(truthPath()), { recursive: true })
    fs.writeFileSync(truthPath(), "{not json")
    const added = await persistProviderAndRefresh({ id: "custom-node", name: "Custom Node", compat: "openai", baseURL: "https://custom.invalid/v1", apiKey: SECRET, models: ["m"] })
    expect(added.ok).toBe(false)
    if (!added.ok) expect(added.reason).toContain(`existing custom-provider records are unreadable — ${truthPath()}: not JSON`)
    expect(getByokKey("custom-node")).toBeUndefined()
    const { removeProviderAndRefresh } = await import("./provider-lifecycle")
    const removed = await removeProviderAndRefresh("custom-node")
    expect(removed.ok).toBe(false)
    expect(refreshes).toBe(0)
    expect(fs.readFileSync(truthPath(), "utf8")).toBe("{not json")
  })

  // `#1392`:删除 = 库里的密钥出、真源里的记录出、一次 respawn;codepuppy.jsonc 不参与。
  test("providers.remove:密钥出库、记录出真源、一次 respawn;其余记录原样;codepuppy.jsonc 从未被写", async () => {
    let refreshes = 0
    setProviderLifecycleDeps({
      refreshRuntime: async () => {
        refreshes++
        return true
      },
    })
    const { removeProviderAndRefresh } = await import("./provider-lifecycle")
    for (const id of ["a-node", "b-node"])
      expect((await persistProviderAndRefresh({ id, name: id, compat: "openai", baseURL: `https://${id}.invalid/v1`, apiKey: `${SECRET}-${id}`, models: ["m"] })).ok).toBe(true)
    expect(refreshes).toBe(2)
    expect(await removeProviderAndRefresh("a-node")).toEqual({ ok: true })
    expect(refreshes).toBe(3)
    expect(getByokKey("a-node")).toBeUndefined()
    expect(getByokKey("b-node")).toBe(`${SECRET}-b-node`)
    expect(readCustomProviderRecords()).toEqual([{ id: "b-node", name: "b-node", compat: "openai", baseURL: "https://b-node.invalid/v1", models: ["m"] }])
    expect(fs.existsSync(codepuppyJsonc())).toBe(false)
    // 不存在的 id:幂等 ok,仍 respawn 一次(库里也可能有孤儿密钥要扫)
    expect(await removeProviderAndRefresh("never-added")).toEqual({ ok: true })
    expect(refreshes).toBe(4)
  })
})

// `#1392`(基线 I1):`#1343` 的三分类注入(K / L / U)随配置文件退出注入面而退场 —— 这一节钉住「配置文件里的 provider 块
// 不论什么形状,对注入表与 allowlist 都不算数」,「真源记录若与 alpha 自己注入的 id 同名,alpha 的赢」,以及「真源坏了 = 什么都不派生」。
describe("buildCodePuppyModelConfig — #1392 config files contribute nothing; truth records never override alpha's own nodes", () => {
  const block = (apiKey?: string) => ({
    npm: "@ai-sdk/openai-compatible",
    name: "My",
    options: { baseURL: "https://x.invalid/v1", ...(apiKey === undefined ? {} : { apiKey }) },
    models: { m: { name: "m" } },
  })
  const writeCodePuppy = (provider: Record<string, unknown>) => fs.writeFileSync(codepuppyJsonc(), JSON.stringify({ provider }))

  test("marker / bare / legacy plaintext / {file:} / {env:} blocks in codepuppy.jsonc: none reaches the injection map or the allowlist, even with key files present", () => {
    writeCodePuppy({ marked: block(PROVIDER_KEYCHAIN_MARKER), bare: block(undefined), legacy: block("legacy-plain-value-Ab12"), f: block("{file:/somewhere/key}"), e: block("{env:MY_VAR}") })
    for (const id of ["marked", "bare", "legacy"]) plantSecret(customProviderSecretName(id), SECRET)
    const cfg = buildCodePuppyModelConfig(userData, platformInputs)!
    expect(cfg.enabled_providers).toEqual([])
    expect(cfg.provider).toEqual({})
    expect(JSON.stringify(cfg)).not.toContain("legacy-plain")
    expect(JSON.stringify(cfg)).not.toContain(SECRET)
  })

  test("a truth record whose id is alpha's own `<id>-byok` node does not override it (catalog node wins; add-time refuses such ids anyway)", () => {
    plantSecret("DEEPSEEK_API_KEY", "x")
    writeCustomProviderTruth(truthPath(), [{ id: "deepseek-byok", name: "Impostor", compat: "openai", baseURL: "https://impostor.invalid/v1", models: ["m"] }], writeLayerFile)
    const cfg = buildCodePuppyModelConfig(userData, platformInputs)!
    const node = cfg.provider["deepseek-byok"] as { name: string; options: { baseURL: string; apiKey: string } }
    expect(node.options.baseURL).toBe("https://api.deepseek.com/v1")
    expect(node.options.apiKey).toBe(secretFileRef(userData, "DEEPSEEK_API_KEY"))
    expect(cfg.enabled_providers).toEqual(["deepseek-byok"])
    expect(JSON.stringify(cfg)).not.toContain("impostor")
  })

  test("a truth file that fails the strict read derives nothing (a secret inside it is the known bad): no block, no allowlist entry", () => {
    fs.mkdirSync(path.dirname(truthPath()), { recursive: true })
    fs.writeFileSync(truthPath(), '{"v":1,"providers":[{"id":"x","name":"X","compat":"openai","baseURL":"https://x.invalid/v1","models":["m"],"apiKey":"sk-nope"}]}')
    plantSecret(customProviderSecretName("x"), SECRET)
    const cfg = buildCodePuppyModelConfig(userData, platformInputs)!
    expect(cfg.enabled_providers).toEqual([])
    expect(cfg.provider).toEqual({})
  })
})

describe("buildCodePuppyModelConfig — REQ-001 edition 白名单(catalog LKG)", () => {
  // #681:快照硬切 V2 —— basis 与逐行 pair 是同一份不可拆 snapshot 的一部分,写侧会按同一判据校验。
  const liveBase = { fetchedAt: "2026-07-03T00:00:00Z", edition: "cn", pricingBasisModelId: "deepseek-v4-flash" }
  const pair = { input: 1, output: 1 }

  // REQ-109 #595(owner 裁决):live allowlist 不再收窄 BYOK —— 注入只看本地目录 + 本地 KEY 文件。
  test("#595 退出条件 4:live 清单只列 deepseek,zhipu 的 keyed 节点照样注入(平台无权收窄 BYOK)", () => {
    plantSecret("DEEPSEEK_API_KEY", "sk-1")
    plantSecret("ZHIPU_API_KEY", "sk-2")
    writeCatalogSnapshot(userData, { ...liveBase, models: [snapRow("deepseek-v4-flash", pair)] })
    pinAppliedCatalog(userData, 1) // `#1555`:引擎配置只读 fork 前钉住的已应用目录
    const cfg = buildCodePuppyModelConfig(userData, platformInputs)!
    expect(cfg.enabled_providers).toContain("deepseek-byok")
    expect(cfg.provider["zhipuai-byok"]).toBeDefined()
    expect(cfg.enabled_providers).toContain("zhipuai-byok")
  })

  test("#595:旧缓存里残留的 byokProviders 收窄字段已无消费方,两个 keyed 节点都注入", () => {
    plantSecret("DEEPSEEK_API_KEY", "sk-1")
    plantSecret("ZHIPU_API_KEY", "sk-2")
    fs.writeFileSync(
      path.join(userData, "codepuppy-live-models.json"),
      JSON.stringify({ ...liveBase, byokProviders: ["deepseek"], models: [] }),
    )
    pinAppliedCatalog(userData, 1) // `#1555`:引擎配置只读 fork 前钉住的已应用目录
    const cfg = buildCodePuppyModelConfig(userData, platformInputs)!
    expect(cfg.enabled_providers).toContain("deepseek-byok")
    expect(cfg.enabled_providers).toContain("zhipuai-byok")
  })

  test("平台模型以已应用快照为准:清单与名称都来自网关(`#1556`:新模型不必等发版就有自己的名称)", () => {
    platformInputs.baseURL = "https://gw.example/v1"
    plantSecret("CODEPUPPY_API_KEY", "jwt")
    writeCatalogSnapshot(userData, {
      ...liveBase,
      models: [
        snapRow("deepseek-v4-flash", pair),
        snapRow("brand-new-model", { input: 2.5, output: 7.5 }, { name: "Brand New Model", brand: "openai" }),
      ],
    })
    pinAppliedCatalog(userData, 1) // `#1555`:引擎配置只读 fork 前钉住的已应用目录
    const p = buildCodePuppyModelConfig(userData, platformInputs)!.provider.codepuppy as any
    expect(Object.keys(p.models).sort()).toEqual(["brand-new-model", "deepseek-v4-flash"])
    expect(p.models["deepseek-v4-flash"].name).toBe("DeepSeek V4 Flash")
    expect(p.models["brand-new-model"].name).toBe("Brand New Model")
  })

  test("REQ-029:variants(推理档)随 snapshot 下发到 provider config(echo 实验实锤 wire 形状)", () => {
    platformInputs.baseURL = "https://gw.example/v1"
    plantSecret("CODEPUPPY_API_KEY", "jwt")
    seedPlatform()
    const p = buildCodePuppyModelConfig(userData, platformInputs)!.provider.codepuppy as any
    const opus = p.models["claude-opus-5.5"]
    expect(opus.variants["高"]).toEqual({ reasoning: { effort: "high" } }) // OR 统一 reasoning 对象
    const mini = p.models["gpt-6-luna"]
    expect(mini.variants["低"]).toEqual({ reasoningEffort: "low" }) // OR 腿的 openai 形状 → reasoning_effort
    // anthropic-wire 不映射 → 诚实不定义(#679 把非规范 id `claude-opus-4.8-direct` 从本地快照
    // 移除后,同类的取样换成仍在册的 claude-sonnet-5.5:anthropic 品牌、快照没给档位)。
    expect(p.models["claude-sonnet-5.5"].variants).toBeUndefined()
    expect(p.models["deepseek-v4-flash"].variants).toBeUndefined()
  })

  // #681:空清单在**写侧**就被拒(合法 LKG 不被覆盖),读侧因此看到「无快照」。`#1556` AC1 起「无快照」=
  // 平台段为空(随包平台清单已删除,不再回退)—— picker 与 sidecar 同一份判据,两侧同为空。
  test("live models 空数组 → 写侧拒绝 ⇒ 无快照 ⇒ 平台段为空(`#1556`:不回退随包清单)", () => {
    platformInputs.baseURL = "https://gw.example/v1"
    plantSecret("CODEPUPPY_API_KEY", "jwt")
    writeCatalogSnapshot(userData, { ...liveBase, models: [] })
    pinAppliedCatalog(userData, 1) // `#1555`:引擎配置只读 fork 前钉住的已应用目录
    const p = buildCodePuppyModelConfig(userData, platformInputs)!.provider.codepuppy as any
    expect(p.models).toEqual({})
    expect(getModelCatalog(userData).platformModels).toEqual([])
  })

  test("用户自定义 provider 不受白名单约束(2026-07-03 拍板:目录跟随 edition,自定义不拦;`#1392` 起来自真源)", () => {
    writeCatalogSnapshot(userData, { ...liveBase, models: [] })
    pinAppliedCatalog(userData, 1) // `#1555`:引擎配置只读 fork 前钉住的已应用目录
    writeCustomProviderTruth(truthPath(), [{ id: "myco", name: "MyCo", compat: "openai", baseURL: "https://myco.invalid/v1", models: ["m"] }], writeLayerFile)
    // `#1667`(裁决 r3 第 2 条,431ce4ba2e):没有可用 key 的自定义节点整个不注入;本条判的是白名单,先种 key。
    plantSecret(customProviderSecretName("myco"), SECRET)
    expect(buildCodePuppyModelConfig(userData, platformInputs)!.enabled_providers).toContain("myco")
  })

  // `#1555` AC4(方案 req236 I2):引擎配置**只**读 fork 前钉住的已应用目录。刷新器在钉住之后改写 LKG,
  // 这一代引擎的模型配置也不得跟着变;没有钉住文件时平台段为空(`#1556`),而不是去读 LKG。
  // 把 codepuppy-models.ts 改回 readCatalogSnapshot(读 LKG),本条转红。
  test("`#1555` AC4:只读钉住的已应用目录 —— 钉住后 LKG 再变,引擎配置不变;无钉住文件不读 LKG", () => {
    platformInputs.baseURL = "https://gw.example/v1"
    plantSecret("CODEPUPPY_API_KEY", "jwt")
    const ids = () => Object.keys((buildCodePuppyModelConfig(userData, platformInputs)!.provider.codepuppy as any).models).sort()
    writeCatalogSnapshot(userData, { ...liveBase, models: [snapRow("deepseek-v4-flash", pair)] })
    pinAppliedCatalog(userData, 7)
    writeCatalogSnapshot(userData, {
      ...liveBase,
      fetchedAt: "2026-07-04T00:00:00Z",
      models: [snapRow("glm-5.3", pair), snapRow("brand-new-model", pair, { name: "Brand New Model", brand: "openai" })],
    })
    expect(ids()).toEqual(["deepseek-v4-flash"])
    expect(JSON.parse(fs.readFileSync(appliedCatalogPath(userData), "utf8")).generation).toBe(7)

    fs.rmSync(appliedCatalogPath(userData))
    expect(ids()).toEqual([])

    pinAppliedCatalog(userData, 8)
    expect(ids()).toEqual(["brand-new-model", "glm-5.3"])
  })

  test("缓存损坏 → 视同无缓存(平台段为空,不 throw)", () => {
    platformInputs.baseURL = "https://gw.example/v1"
    plantSecret("CODEPUPPY_API_KEY", "jwt")
    fs.writeFileSync(path.join(userData, "codepuppy-live-models.json"), "{corrupt")
    pinAppliedCatalog(userData, 1) // `#1555`:引擎配置只读 fork 前钉住的已应用目录
    const p = buildCodePuppyModelConfig(userData, platformInputs)!.provider.codepuppy as any
    expect(p.models).toEqual({})
  })
})

// REQ-153 #1236:目录里的 `reasoning` 是引擎 `capabilities.reasoning` 的唯一来源(config schema
// core/src/v1/config/provider.ts:14 → provider/provider.ts:1457;`alpha` / `<id>-byok` 在 models.dev 里
// 没有条目,fallback 恒 false)。此前注入只写 name/variants ⇒ 引擎里**每个**模型都不会思考,
// transform.ts:712 首行 `return {}`;而 picker 读的是 JSON 的 `reasoning` ⇒ 徽标亮着说假话。
// 判据:注入的 reasoning 集合 == 目录声明集合 == picker 徽标集合。三者缺一都是两份判据。
describe("REQ-153 #1236:目录 `reasoning` 转发进引擎配置,徽标与引擎能力同源", () => {
  const liveBase = { fetchedAt: "2026-09-06T00:00:00Z", edition: "cn", pricingBasisModelId: "deepseek-v4-flash" }
  const pair = { input: 1, output: 1 }
  const keyEverything = () => {
    for (const p of getModelCatalog(userData).byokProviders) plantSecret(p.keyEnv, `sk-${p.id}`)
    platformInputs.baseURL = "https://gw.example/v1"
    plantSecret("CODEPUPPY_API_KEY", "jwt")
    seedPlatform() // `#1556`:平台段只来自已应用快照(上游 V4 producer fixture)
  }
  /** 引擎会读到 `reasoning: true` 的 `<providerID>:<modelID>` 全集(providerID = 注入用的引擎 id)。 */
  const injectedReasoning = (cfg: NonNullable<ReturnType<typeof buildCodePuppyModelConfig>>) => {
    const out: string[] = []
    for (const [providerID, provider] of Object.entries(cfg.provider)) {
      const models = (provider as { models: Record<string, { reasoning?: boolean }> }).models
      for (const [modelID, model] of Object.entries(models)) if (model.reasoning === true) out.push(`${providerID}:${modelID}`)
    }
    return out.sort()
  }

  test("平台段:JSON 标 reasoning:true 的每个模型注入后带 reasoning:true;未标的**缺席**(不是 false)", () => {
    keyEverything()
    const p = buildCodePuppyModelConfig(userData, platformInputs)!.provider.codepuppy as { models: Record<string, { reasoning?: boolean }> }
    const flagged = getModelCatalog(userData).platformModels.filter((m) => m.reasoning).map((m) => m.id)
    // 空集会让下面的逐项断言空转 —— 先钉住集合非空,且含 2026-11-21 实打确认「始终思考、不能关」的 glm-5.3。
    expect(flagged.length).toBeGreaterThan(0)
    expect(flagged).toContain("glm-5.3")
    for (const m of getModelCatalog(userData).platformModels) {
      expect({ id: m.id, reasoning: p.models[m.id]?.reasoning }).toEqual({ id: m.id, reasoning: m.reasoning ? true : undefined })
    }
  })

  test("BYOK 段:BYOK 目录标 reasoning 的模型注入后带 reasoning:true(与 picker 的 BYOK 徽标同一派生)", () => {
    plantSecret("DEEPSEEK_API_KEY", "sk-1")
    plantSecret("ZHIPU_API_KEY", "sk-2")
    const cfg = buildCodePuppyModelConfig(userData, platformInputs)!
    const deepseek = (cfg.provider["deepseek-byok"] as { models: Record<string, { reasoning?: boolean }> }).models
    const zhipu = (cfg.provider["zhipuai-byok"] as { models: Record<string, { reasoning?: boolean }> }).models
    // #1266 起同名条目的 variants 也一并派生(见下一条),这里只看 reasoning 与「未标即缺席」。
    expect(deepseek["deepseek-v4-pro"]).toMatchObject({ name: "deepseek-v4-pro", reasoning: true })
    // #1352:BYOK 目录里是上游改名后的 `deepseek-flash`,目录没给它 reasoning ⇒ 无徽标、只有 name。
    // REQ-228 #1420 / alpha-platform#565:deepseek-flash 直连 2026-10-31 带图实测 200 ⇒ BYOK 目录 catalog_version 2 取能看图
    // (出处见 docs/runbooks/model-catalog-updates.md §B)。
    expect(deepseek["deepseek-flash"]).toEqual({ name: "deepseek-flash", modalities: { input: ["text", "image"] }, limit: { context: 1048576, output: 393216 } })
    expect(zhipu["glm-5.3"]).toMatchObject({ name: "glm-5.3", reasoning: true })
    // #1267:glm-5.3-flash 的徽标来自 BYOK 目录自己的元数据(下一节逐字判)。
    expect(zhipu["glm-5.3-flash"]).toMatchObject({ name: "glm-5.3-flash", reasoning: true })
  })

  // REQ-153 #1266:BYOK 段的 `variants` 逐字注入,且与 picker BYOK 行的档位列表同源(byokModelMeta)。
  // 此前注入不写 variants、picker 写死 `[]` ⇒ 直连 deepseek-v4-pro / glm-5.3 亮着徽标一档都选不到。
  // 档位表的 wire 形状按 openai-compatible 写,前提是每个 BYOK 适配器都是 openai-compat(上面那条钉着)——
  // 这里再钉 npm 与平台 provider 逐字相等。`#1556`:元数据只来自 BYOK 目录自己(下一条判「不借平台同名条目」)。
  test("BYOK 段:BYOK 目录自己的 variants 逐字注入;npm 与平台 provider 相同", () => {
    keyEverything()
    const cfg = buildCodePuppyModelConfig(userData, platformInputs)!
    const platformNpm = getModelCatalog(userData).platformProvider.npm
    let own = 0
    for (const provider of getModelCatalog(userData).byokProviders) {
      const injected = cfg.provider[`${provider.id}-byok`] as { npm: string; models: Record<string, { variants?: unknown }> }
      expect({ provider: provider.id, npm: injected.npm }).toEqual({ provider: provider.id, npm: platformNpm })
      for (const id of provider.models) {
        const expected = provider.modelMeta[id]?.variants
        expect({ provider: provider.id, id, variants: injected.models[id]?.variants }).toEqual({ provider: provider.id, id, variants: expected })
        if (expected) own++
      }
    }
    // 空集会让上面的逐项断言空转:deepseek-v4-pro / glm-5.3 / glm-5.3-flash 三个直连模型真的拿到了自己的档位。
    expect(own).toBeGreaterThanOrEqual(3)
  })

  // `#1556` AC2:BYOK 模型元数据只来自 BYOK 目录,不再借平台同名条目(同一模型经直连与经 OpenRouter 形状不同,
  // 不得跨腿套用)。把 BYOK 目录里 deepseek-v4-pro 的元数据撤掉,而平台快照里同名的 deepseek-v4-pro 带着徽标与档位:直连节点必须
  // 名称回落 id、无徽标、无档 —— picker 行与注入同一份派生。把 byokModelMeta 的平台回落加回来,本条转红。
  test("`#1556` AC2:BYOK 元数据只来自 BYOK 目录 —— 平台同名条目带着徽标与档位,也不借给直连节点", () => {
    keyEverything()
    pinByok((doc) => {
      const deepseek = doc.providers.find((provider) => provider.id === "deepseek")!
      deepseek.models = deepseek.models.map((model) => (model.id === "deepseek-v4-pro" ? { id: "deepseek-v4-pro", name: "deepseek-v4-pro", image_input: false, max_output_tokens: 8192, context_window: 128000 } : model)) as never
    })
    const catalog = getModelCatalog(userData)
    const twin = catalog.platformModels.find((model) => model.id === "deepseek-v4-pro")!
    expect(twin.reasoning).toBe(true)
    expect(twin.variants).toBeDefined()
    const injected = (buildCodePuppyModelConfig(userData, platformInputs)!.provider["deepseek-byok"] as any).models["deepseek-v4-pro"]
    expect(injected).toEqual({ name: "deepseek-v4-pro", modalities: { input: ["text"] }, limit: { context: 128000, output: 8192 } })
    const rows = buildModelPickerRows({
      catalog: { ...catalog, liveSync: { status: "cache" }, pricingBasisModelId: null, applied: { platformFetchedAt: null, byokVersion: 2 }, downloaded: { platformFetchedAt: null, byokVersion: 2 } },
      models: [],
      listState: "ready",
      keyStatusState: "ready",
      keyStatus: { deepseek: { configured: true, source: "keychain" } },
      accountState: "member",
      sessionScoped: false,
      query: "",
    })
    const row = rows.find((candidate) => candidate.key === "deepseek:deepseek-v4-pro")!
    expect({ name: row.model.name, reasoning: row.reasoning, variants: row.model.variants }).toEqual({ name: "deepseek-v4-pro", reasoning: false, variants: [] })
  })

  // REQ-153 #1267:BYOK 模型的徽标 / 档位来自 BYOK 目录自己的逐模型元数据(`byokProviders[].modelMeta`)。上游
  // transform.options() 对 zhipuai* + openai-compatible 无条件写 thinking:enabled,所以目录里凡有 thinking 档的
  // 模型,`关` 档(thinking.type=disabled)是用户关掉它的唯一途径,而它要被引擎查到就必须
  // 从这里逐字注入(engine provider.ts:1507 把 config variants 与自己派生的表 mergeDeep)。
  // #1851:BYOK 目录 v4 里智谱两个模型(glm-5.3 / glm-5.3-flash)都改成 reasoningEffort 档(始终思考、没有关档),
  // 这里以 glm-5.3-flash 为样本逐字判注入;thinking 的 enabled/disabled 值域判据保留在下面的逐槽循环里。
  // 元数据的形状纪律(读它的只有 byokModelMeta,所以这里必须替它把关):
  //   · 键恰好是该 provider 的 models(`#1556` 起每个模型都有自己的元数据,不再借平台同名条目);
  //   · 显式关闭档的 wire 值必须逐字 `disabled`:智谱 2026-09-06 实打,`type` 写错会被上游静默忽略并继续思考(HTTP 仍 200)。
  test("#1267:glm-5.3-flash 的元数据逐字注入(reasoning:true + 低/高/最高);元数据键恰好是 models;凡有 thinking 档的关档 wire 值逐字 disabled", () => {
    keyEverything()
    const cfg = buildCodePuppyModelConfig(userData, platformInputs)!
    const catalog = getModelCatalog(userData)
    const zhipu = (cfg.provider["zhipuai-byok"] as { models: Record<string, { name: string; reasoning?: boolean; variants?: Record<string, Record<string, unknown>> }> }).models
    const slot = catalog.byokProviders.find((provider) => provider.id === "zhipuai")!.modelMeta["glm-5.3-flash"]!
    expect(slot).toEqual({
      name: "GLM-5.3-Flash",
      reasoning: true,
      variants: { 低: { reasoningEffort: "low" }, 高: { reasoningEffort: "high" }, 最高: { reasoningEffort: "max" } },
    })
    expect(zhipu["glm-5.3-flash"]).toEqual({ name: "glm-5.3-flash", reasoning: true, variants: slot.variants, modalities: { input: ["text", "image"] }, limit: { context: 1048576, output: 131072 } })

    let slots = 0
    for (const provider of catalog.byokProviders) {
      expect({ provider: provider.id, keys: Object.keys(provider.modelMeta).sort() }).toEqual({ provider: provider.id, keys: [...provider.models].sort() })
      for (const [id, meta] of Object.entries(provider.modelMeta)) {
        slots++
        // 徽标 ⇒ 有档(#1266 的不变量对槽同样成立);每个显式关闭档的值逐字是 disabled。
        expect({ provider: provider.id, id, badgeImpliesVariants: !meta.reasoning || Object.keys(meta.variants ?? {}).length > 0 }).toEqual({ provider: provider.id, id, badgeImpliesVariants: true })
        for (const [label, options] of Object.entries(meta.variants ?? {})) {
          const thinking = (options as { thinking?: { type?: unknown } }).thinking
          if (thinking) expect({ provider: provider.id, id, label, type: thinking.type }).toEqual({ provider: provider.id, id, label, type: ["enabled", "disabled"].includes(String(thinking.type)) ? thinking.type : "<enabled|disabled>" })
        }
      }
    }
    expect(slots).toBeGreaterThanOrEqual(1) // 零个槽会让上面的逐项断言空转
  })

  test("徽标集合 == 引擎注入 reasoning 集合 —— 同一份目录、同一份 live 快照,两边必须走同一投影", () => {
    keyEverything()
    // live 快照收窄平台段(且把一个未标 reasoning 的模型留在册上):picker 与注入若各查一份目录,
    // 这里就会分叉。
    writeCatalogSnapshot(userData, {
      ...liveBase,
      models: [snapRow("glm-5.3", pair), snapRow("deepseek-v4-pro", pair), snapRow("claude-fable-5.2", pair)],
    })
    pinAppliedCatalog(userData, 1) // `#1555`:引擎配置只读 fork 前钉住的已应用目录
    const cfg = buildCodePuppyModelConfig(userData, platformInputs)!
    const injected = injectedReasoning(cfg)

    const base = getModelCatalog(userData)
    const catalog: EffectiveCatalog = {
      ...base,
      liveSync: { status: "cache" },
      pricingBasisModelId: liveBase.pricingBasisModelId,
      applied: { platformFetchedAt: liveBase.fetchedAt, byokVersion: 1 },
      downloaded: { platformFetchedAt: liveBase.fetchedAt, byokVersion: 1 },
    }
    const rows = buildModelPickerRows({
      catalog,
      models: [],
      listState: "ready",
      keyStatusState: "ready",
      keyStatus: Object.fromEntries(base.byokProviders.map((p) => [p.id, { configured: true, source: "keychain" as const }])),
      accountState: "member",
      sessionScoped: false,
      query: "",
    })
    const badged = rows
      .filter((row) => row.reasoning)
      .map((row) => `${row.model.providerID}:${row.model.id}`)
      .sort()

    expect(badged.length).toBeGreaterThan(0)
    expect(injected).toEqual(badged)
    // 反例钉死方向:快照里未标 reasoning 的 claude-fable-5.2 两边都不亮;deepseek BYOK 的 flash 也不亮。
    expect(badged).not.toContain("codepuppy:claude-fable-5.2")
    expect(badged).not.toContain("deepseek-byok:deepseek-flash")
    expect(badged).toContain("codepuppy:glm-5.3")
    expect(badged).toContain("zhipuai-byok:glm-5.3")
    // BYOK 目录的元数据也在同一集合里 —— 平台快照收窄不影响它(它根本不从平台派生,`#1556`)。
    expect(badged).toContain("zhipuai-byok:glm-5.3-flash")
  })
})

// REQ-153 #1237:档位**形状**逐腿取自实打表;没实打过的 (引擎 provider, model) 钉在无档。
// v1 作废的原因(票面正文):它假设「config 声明 ⇒ 发到上游 ⇒ 生效」,而两个环节实测都断过 ——
// 网关曾整个丢掉推理字段(alpha-platform#423,已修),智谱直连对非 5.2 的 GLM 压根不校验 `reasoning_effort`
// (`bogus-value` 照样 200、`none` 仍满额思考)。**受理 ≠ 有效**,且**同一模型经直连与经 OpenRouter 形状不同**。
// 所以这里的判据不是「有没有档位」,是「每一个注入引擎的档位表,逐字等于那条腿实打出来的表」:
//   · 表的键是**引擎侧** `<providerID>:<modelID>`,不是目录条目 —— 直连节点的档位来自 BYOK 目录(`#1556` 起不再
//     借平台同名条目),走的是另一条腿(直连),必须单独入表;
//   · 每行的 evidence 只写读数支持的部分(alpha-platform docs/architecture/openai-wire-reasoning-controls.md §3
//     的逐格读数;本票对 qwen 经 OR 的 N=3 复打记在 docs/architecture/2026-09-06-model-variant-reachability.md §8);
//   · 本机无凭据、一格没打成的模型(qwen / kimi / minimax 直连)**显式**列入无档清单并断言它真的被注入且无档 ——
//     否则下一个人会顺手照 models.dev 文案给它们补上,那正是 v1 作废的形态;
//   · 标题等辅助调用取档位表**第一项**(基线 §3.8a;0.1.26 是上游 `transform.smallOptions()`,`request.ts:88-89`;OpenCode 2 上是
//     engineModelConfig 在档位表末尾多写的 `none` 档 = 第一档的拷贝,由 2.x 的标题选档挑中),所以凡有显式关闭档的模型,「关」必须排第一
//     —— 判据在这里,机制本身由 codepuppy-reasoning-badge-parity 用真引擎证(每一档、含没选档,标题请求体 == 第一档)。
// 判官是纯函数,先用已知的坏证明它会红(v1 的 GLM 形状、给未验模型补档、关闭档写错值、关档不在第一位、
// 实打表登记的档位从注入里消失),再判出货目录。
describe("REQ-153 #1237:档位形状逐腿取自实打表;未实打的模型钉在无档", () => {
  type Tiers = Record<string, Record<string, unknown>>
  type InjectedModel = { name: string; reasoning?: boolean; variants?: Tiers }
  type Injected = { provider: Record<string, { models: Record<string, InjectedModel> }> }
  const DOC = "alpha-platform docs/architecture/openai-wire-reasoning-controls.md"
  const REACH = "docs/architecture/2026-09-06-model-variant-reachability.md"
  const PLATFORM_PIN = "alpha-platform@6f04c6d"
  const CFG = `${PLATFORM_PIN} packages/gateway/src/models.config.json`
  const SUM = `${PLATFORM_PIN} docs/verification/2026-11-21-models-599/SUMMARY.md`
  const CFG_1895 = "alpha-platform@989d7ec packages/gateway/src/models.config.json"
  const effort = (...tiers: [string, string][]): Tiers => Object.fromEntries(tiers.map(([label, value]) => [label, { reasoningEffort: value }]))
  const orEffort = (...tiers: [string, string][]): Tiers => Object.fromEntries(tiers.map(([label, value]) => [label, { reasoning: { effort: value } }]))
  const thinking = (...tiers: [string, "enabled" | "disabled"][]): Tiers => Object.fromEntries(tiers.map(([label, type]) => [label, { thinking: { type } }]))

  /** 引擎 `<providerID>:<modelID>` → 该腿实打过的档位表(逐字)与出处。改这张表 = 先照 DOC §3 的方法对真实端点打一轮。 */
  const VERIFIED_TIERS: Record<string, { leg: string; variants: Tiers; evidence: string }> = {
    // 平台腿(`codepuppy:*`)的读数来自 alpha-platform 现役清单的记录(2026-11-21 #599 实打,本票不重打):
    // CFG = 该提交里每条 route 的 reasoningWire.evidence,SUM = 同一提交里 2026-11-21 实打的逐线路摘要。
    // 证据只写读数支持的部分:受理域与「关」是否真关;档位之间的效果差别这些读数没有测,不写。
    "codepuppy:deepseek-v4-pro": {
      leg: "deepseek:deepseek-v4-pro + openrouter:deepseek/deepseek-v4-pro-0813(两腿都受理 reasoning_effort 七值)",
      variants: effort(["低", "low"], ["中", "medium"], ["高", "high"], ["最高", "max"]),
      evidence: `${SUM}(deepseek 直连 / OR 两行):直连 bogus-value → 422、none → completion 3 且无 reasoning(真关);OR bogus-value → 400、none → reasoning 0;七值受理(${CFG} 两条 route 的 reasoningWire.evidence)`,
    },
    // #1895:平台锁前移到 989d7ec 后,producer 目录多了四个 gemini-4 模型。读数取自同一提交里平台自己的记录
    // (CFG_1895 的 reasoningWire,2026-11-26 实打;原始读数在 alpha-platform docs/verification/2026-11-26-models-gemini-4/),
    // 本票不重打。四个都只经 OpenRouter 一条腿;none 被上游拒(推理为强制),所以没有「关」档。
    "codepuppy:gemini-4-argon": {
      leg: "openrouter:google/gemini-4-argon(唯一腿)",
      variants: effort(["低", "low"], ["中", "medium"], ["高", "high"]),
      evidence: `${CFG_1895} gemini-4-argon route:bogus-value → 400,none → 400「Reasoning is mandatory」,minimal…max 六值 200;low 档 4 次采样 reasoning_tokens 均为 0(受理但未观察到效果),medium / high 出 reasoning_tokens`,
    },
    "codepuppy:gemini-4-carbon": {
      leg: "openrouter:google/gemini-4-carbon(唯一腿)",
      variants: effort(["低", "low"], ["中", "medium"], ["高", "high"]),
      evidence: `${CFG_1895} gemini-4-carbon route:bogus-value → 400,none → 400「Reasoning is mandatory」,minimal…max 六值 200;medium / high 出 reasoning_tokens(161 / 253),low 简单题 0、难题 60`,
    },
    "codepuppy:gemini-4-hydrogen": {
      leg: "openrouter:google/gemini-4-hydrogen(唯一腿)",
      variants: effort(["低", "low"], ["中", "medium"], ["高", "high"], ["最高", "xhigh"]),
      evidence: `${CFG_1895} gemini-4-hydrogen route:bogus-value → 400,none → 400「Reasoning is mandatory」,minimal…max 六值 200 且均出 reasoning_tokens(58–229)`,
    },
    "codepuppy:gemini-4-neon": {
      leg: "openrouter:google/gemini-4-neon(唯一腿)",
      variants: effort(["低", "low"], ["中", "medium"], ["高", "high"], ["最高", "xhigh"]),
      evidence: `${CFG_1895} gemini-4-neon route:bogus-value → 400,none → 400「Reasoning is mandatory」,minimal…max 六值 200 且均出 reasoning_tokens(142–203)`,
    },
    "codepuppy:glm-5.3": {
      leg: "zhipu:glm-5.3 + openrouter:z-ai/glm-5.3(直连只受理 low / high / max;OR 受理 minimal…max)",
      variants: effort(["低", "low"], ["高", "high"], ["最高", "max"]),
      evidence: `${CFG} glm-5.3 两条 route:直连 low / high / max → 200,none / minimal / medium / xhigh → 400「该模型始终思考,不支持关闭思考」;OR minimal…max 受理、none → 400「Reasoning is mandatory」;三档取两腿共同受理的 low / high / max`,
    },
    "codepuppy:glm-5.3-flashx": {
      leg: "zhipu:glm-5.3-flashx + openrouter:z-ai/glm-5.3-flashx(同 glm-5.3)",
      variants: effort(["低", "low"], ["高", "high"], ["最高", "max"]),
      evidence: `${CFG} glm-5.3-flashx 两条 route:与 glm-5.3 同一组读数(直连 low / high / max → 200、none 等 → 400「始终思考」;OR minimal…max 受理、none → 400)`,
    },
    "codepuppy:qwen4-max": {
      leg: "openrouter:qwen/qwen4-max(唯一腿)",
      variants: effort(["关", "none"], ["开", "medium"]),
      evidence: `${CFG} qwen4-max route:OR bogus-value → 400「expected one of max|xhigh|high|medium|low|minimal|none」,none → reasoning 0(真关),七值受理;只声明开 / 关,开取 OR 校验域内的 medium`,
    },
    "codepuppy:qwen3.7-plus": {
      leg: "openrouter:qwen/qwen3.7-plus(唯一腿)",
      variants: effort(["关", "none"], ["开", "medium"]),
      evidence: `${DOC} §3.4 + ${REACH} §8(N=3 复打,max_tokens 2048,与引擎同发 top_p:1):bogus-value → 400;none → 0(3/3);low/medium/high/max 268–347 与 baseline 315–340 无差别 ⇒ 只声明开/关;${CFG} qwen3.7-plus route 仍引用同一份读数(asOf 2026-09-06)`,
    },
    "codepuppy:gpt-6-luna": {
      leg: "openrouter:openai/gpt-6-luna(唯一腿;openai 直连读数只作记录,不进配置)",
      variants: effort(["低", "low"], ["中", "medium"], ["高", "high"]),
      evidence: `${CFG} gpt-6-luna route:OR bogus-value → 400「expected one of max|xhigh|high|medium|low|minimal|none」,none → reasoning 0,七值受理;三档取其中的 low / medium / high,档位间效果未测`,
    },
    "codepuppy:gpt-6.1-terra": {
      leg: "openrouter:openai/gpt-6.1-terra(唯一腿)",
      variants: effort(["低", "low"], ["中", "medium"], ["高", "high"]),
      evidence: `${CFG} gpt-6.1-terra route:与 gpt-6-luna 同一组 OR 读数(七值受理,none → reasoning 0)`,
    },
    "codepuppy:gpt-6.2-sol": {
      leg: "openrouter:openai/gpt-6.2-sol(唯一腿)",
      variants: effort(["低", "low"], ["中", "medium"], ["高", "high"]),
      evidence: `${CFG} gpt-6.2-sol route:OR minimal…max 受理、none → 400「Reasoning is mandatory for this endpoint and cannot be disabled」;所以没有「关」档,三档取 low / medium / high`,
    },
    "codepuppy:gpt-6.2-astra": {
      leg: "openrouter:openai/gpt-6.2-astra(唯一腿)",
      variants: effort(["低", "low"], ["中", "medium"], ["高", "high"]),
      evidence: `${CFG} gpt-6.2-astra route:与 gpt-6.2-sol 同一组 OR 读数(minimal…max 受理,none → 400 mandatory)`,
    },
    "codepuppy:claude-opus-5.5": {
      leg: "openrouter:anthropic/claude-opus-5.5(anthropic-wire;唯一腿)",
      variants: orEffort(["低", "low"], ["中", "medium"], ["高", "high"]),
      evidence: `${CFG} claude-opus-5.5 route:写成 output_config.effort,low…max → 200,none / minimal / bogus-value → 400;thinking:{type:disabled} → 400「Reasoning is mandatory」⇒ 受理是事实、档位间效果未测`,
    },
    "codepuppy:minimax-m3.1-flash": {
      leg: "openrouter:minimax/minimax-m3.1-flash(唯一腿)",
      variants: effort(["低", "low"], ["中", "medium"], ["高", "high"]),
      evidence: `${CFG} minimax-m3.1-flash route:OR minimal…max 受理、none → 400「Reasoning is mandatory」;所以没有「关」档,三档取 low / medium / high`,
    },
    // alpha-work#326 重锁 alpha-platform@47af5a3:平台 #655(61c1fa2)把 minimax-m3 下架、换成 minimax-m4(m3 写进 aliases)。
    // 读数取自同一提交里平台自己的记录(该 route 的 reasoningWire,2026-12-05 实打),本票不重打。
    "codepuppy:minimax-m4": {
      leg: "openrouter:minimax/minimax-m4(唯一腿)",
      variants: effort(["低", "low"], ["中", "medium"], ["高", "high"]),
      evidence: `alpha-platform@47af5a3 docs/verification/2026-12-05-models-minimax-m4/summary-cells.txt:OR minimal…max 受理、bogus-value → 400、none → 400「Reasoning is mandatory」;所以没有「关」档,三档取 low / medium / high`,
    },
    "codepuppy:kimi-k3.1-pro": {
      leg: "openrouter:moonshotai/kimi-k3.1-pro(唯一腿)",
      variants: effort(["低", "low"], ["中", "medium"], ["高", "high"]),
      evidence: `${CFG} kimi-k3.1-pro route:OR bogus-value → 400,none → reasoning 0,七值受理;三档取其中的 low / medium / high`,
    },
    "deepseek-byok:deepseek-v4-pro": {
      leg: "deepseek 直连(BYOK 目录自带,byokModelMeta)",
      variants: effort(["低", "low"], ["中", "medium"], ["高", "high"], ["最高", "max"]),
      evidence: `${DOC} §3.3:直连 bogus-value → 400、none 真关(与 codepuppy:deepseek-v4-pro 的直连腿同一格读数)`,
    },
    "zhipuai-byok:glm-5.3": {
      leg: "zhipu 直连(BYOK 目录自带,byokModelMeta;#1851 起取代 glm-5.2)",
      variants: effort(["低", "low"], ["高", "high"], ["最高", "max"]),
      evidence: `${SUM}(zhipu:glm-5.3 行):直连只受理 low / high / max,none / minimal / medium / xhigh → 400「始终思考」;thinking 只 enabled。三档就是直连受理域 —— 与 ${CFG} glm-5.3 直连 route 同一组读数`,
    },
    "zhipuai-byok:glm-5.3-flash": {
      leg: "zhipu 直连(BYOK 目录自带,#1851;gateway byok-catalog v4 逐字)",
      variants: effort(["低", "low"], ["高", "high"], ["最高", "max"]),
      evidence: `${SUM}(zhipu:glm-5.3-flashx 行,**同族兄弟 id**,不是 glm-5.3-flash 本身):直连 low / high / max 受理、其余 → 400「始终思考」。目录里的 id 是 glm-5.3-flash,本机无凭据未对它打过 —— 档位表只是逐字承接网关 BYOK 目录 v4,受理域未对该 id 复核`,
    },
  }
  /** 本机无凭据、一格没打成 ⇒ 显式无档。键同样是引擎侧 id;值 = 为什么没验(不是文法结论,是可达性)。 */
  const UNVERIFIED_TIERLESS: Record<string, string> = {
    "minimax-byok:MiniMax-M3.1-Flash": "MINIMAX_API_KEY 本机无(alpha-platform .env 与 owner 提供的 key 都没有);平台只打过 OpenRouter 腿,没打过 api.minimaxi.com 直连;上游黑名单族(transform.ts variants() 的 minimax)",
    "minimax-byok:MiniMax-M3": "同 MiniMax-M3.1-Flash",
    "alibaba-byok:qwen4-max": "DASHSCOPE_API_KEY 本机无;且上游 enable_thinking 只对 providerID === \"alibaba-cn\" 严格等号写,alibaba-byok 永不匹配 —— 猜 enable_thinking 会让整个节点报错(票面 Out of scope);平台侧 codepuppy:qwen4-max 的档位是 OpenRouter 腿的读数,不借给直连",
    "alibaba-byok:qwen3.7-plus": "同 qwen4-max",
    "alibaba-byok:qwen3.8-flash": "同 qwen4-max",
    "moonshot-byok:kimi-k3.1-pro": "MOONSHOT_API_KEY 本机无;平台只打过 OpenRouter 腿(codepuppy:kimi-k3.1-pro),没打过 api.moonshot.cn 直连;上游黑名单族(kimi)",
  }
  const isOffTier = (options: Record<string, unknown>) =>
    (options.thinking as { type?: unknown } | undefined)?.type === "disabled" || options.reasoningEffort === "none"

  /** 纯函数判官:返回失败文案;空数组 = 通过。 */
  function judgeTierProvenance(cfg: Injected): string[] {
    const failures: string[] = []
    const seen = new Set<string>()
    for (const [providerID, provider] of Object.entries(cfg.provider)) {
      for (const [modelID, model] of Object.entries(provider.models)) {
        const key = `${providerID}:${modelID}`
        seen.add(key)
        const verified = VERIFIED_TIERS[key]
        if (model.variants) {
          if (!verified) failures.push(`${key}: 声明了档位 ${JSON.stringify(model.variants)},但这条腿没有实打记录 —— 先照 ${DOC} §3 打一轮再入表`)
          else if (JSON.stringify(model.variants) !== JSON.stringify(verified.variants))
            failures.push(`${key}: 注入的档位表 ${JSON.stringify(model.variants)} ≠ 实打表 ${JSON.stringify(verified.variants)}(${verified.leg})`)
          const labels = Object.keys(model.variants)
          const off = labels.filter((label) => isOffTier(model.variants![label]!))
          if (off.length > 0 && !isOffTier(model.variants[labels[0]!]!))
            failures.push(`${key}: 有显式关闭档 ${JSON.stringify(off)} 却把 ${JSON.stringify(labels[0])} 排在第一位 —— 标题等辅助调用取第一档(0.1.26 的 smallOptions();2.x 上是 engineModelConfig 多写的 none 档,基线 §3.8a)`)
        } else if (verified) {
          failures.push(`${key}: 实打表登记了档位 ${JSON.stringify(verified.variants)},注入配置里却没有 variants`)
        }
        if (key in UNVERIFIED_TIERLESS && (model.reasoning || model.variants))
          failures.push(`${key}: 本机未实打(${UNVERIFIED_TIERLESS[key]}),却带 reasoning=${String(model.reasoning)} variants=${JSON.stringify(model.variants)}`)
      }
    }
    for (const key of Object.keys(VERIFIED_TIERS)) if (!seen.has(key)) failures.push(`${key}: 实打表登记的模型不在注入配置里(表过期?)`)
    for (const key of Object.keys(UNVERIFIED_TIERLESS)) if (!seen.has(key)) failures.push(`${key}: 无档清单登记的模型不在注入配置里 —— 「它无档」这句话没有被测对象`)
    return failures
  }
  const keyEverything = () => {
    for (const p of getModelCatalog(userData).byokProviders) plantSecret(p.keyEnv, `sk-${p.id}`)
    platformInputs.baseURL = "https://gw.example/v1"
    plantSecret("CODEPUPPY_API_KEY", "jwt")
    seedPlatform() // `#1556`:平台段只来自已应用快照(上游 V4 producer fixture)
  }
  const clone = (cfg: Injected): Injected => JSON.parse(JSON.stringify(cfg)) as Injected

  test("出货目录:每个注入引擎的档位表逐字等于该腿的实打表;三个黑名单模型按各自那条腿的形状拿到开/关且关在第一位", () => {
    keyEverything()
    const cfg = buildCodePuppyModelConfig(userData, platformInputs)! as unknown as Injected
    expect(judgeTierProvenance(cfg)).toEqual([])
    // 空表会让上面的判据空转:实打表至少覆盖本票三个模型 + #1266/#1267 已声明的那些。
    expect(Object.keys(VERIFIED_TIERS).length).toBeGreaterThanOrEqual(11)
    const alpha = cfg.provider.codepuppy!.models
    // glm-5.3-flash:智谱直连只受理 low / high / max(始终思考,没有「关」档;BYOK 目录自带,#1851)。
    const zhipu = cfg.provider["zhipuai-byok"]!.models
    expect(zhipu["glm-5.3-flash"]).toEqual({ name: "glm-5.3-flash", reasoning: true, variants: { 低: { reasoningEffort: "low" }, 高: { reasoningEffort: "high" }, 最高: { reasoningEffort: "max" } }, modalities: { input: ["text", "image"] }, limit: { context: 1048576, output: 131072 } })
    expect(alpha["qwen4-max"]).toEqual({ name: "Qwen4 Max", reasoning: true, variants: { 关: { reasoningEffort: "none" }, 开: { reasoningEffort: "medium" } }, modalities: { input: ["text"] }, limit: { context: 1000000, output: 131072 } })
    expect(alpha["qwen3.7-plus"]).toEqual({ name: "Qwen3.7 Plus", reasoning: true, variants: { 关: { reasoningEffort: "none" }, 开: { reasoningEffort: "medium" } }, modalities: { input: ["text"] }, limit: { context: 1000000, output: 131072 } })
    // 同一模型经不同腿受理域不同:GLM 直连始终思考(三档、无「关」),qwen 经 OR 有真关的「关 / 开」—— 两者不得互换。
    expect(Object.keys(zhipu["glm-5.3-flash"]!.variants!)).toEqual(["低", "高", "最高"])
    expect(Object.keys(alpha["qwen4-max"]!.variants!)).toEqual(["关", "开"])
  })

  test("未实打的直连模型(qwen / kimi / minimax)真的被注入、且无徽标无档 —— 「无档」有被测对象,不是空集", () => {
    keyEverything()
    const cfg = buildCodePuppyModelConfig(userData, platformInputs)! as unknown as Injected
    let pinned = 0
    for (const key of Object.keys(UNVERIFIED_TIERLESS)) {
      const [providerID, modelID] = key.split(":") as [string, string]
      const model = cfg.provider[providerID]?.models[modelID]
      expect({ key, injected: model !== undefined }).toEqual({ key, injected: true })
      expect({ key, reasoning: model?.reasoning, variants: model?.variants }).toEqual({ key, reasoning: undefined, variants: undefined })
      pinned++
    }
    expect(pinned).toBe(6)
    // 平台侧 qwen4-max / qwen3.7-plus 经 OR 有档;BYOK v4 里 alibaba 直连也有同名 id(qwen4-max / qwen3.7-plus / qwen3.8-flash),
    // 但 BYOK 目录没给它们任何元数据、`#1556` 起也不借平台同名条目;这里钉住「平台的 qwen 档位没有漏进 alibaba 直连节点」这条不变量。
    for (const model of Object.values(cfg.provider["alibaba-byok"]!.models)) expect(model.variants).toBeUndefined()
  })

  test("手段自证:五种已知的坏各自变红并点名(v1 的 GLM 形状 / 给未验模型补档 / 关档写错值 / 关档不在第一位 / 实打表的档位从注入里消失)", () => {
    keyEverything()
    const base = buildCodePuppyModelConfig(userData, platformInputs)! as unknown as Injected
    expect(judgeTierProvenance(base)).toEqual([])

    const v1 = clone(base) // 给 GLM 直连声明它不受理的档位(medium:直连只受理 low / high / max,其余 → 400「始终思考」)
    v1.provider["zhipuai-byok"]!.models["glm-5.3"]!.variants = { 中: { reasoningEffort: "medium" }, 最高: { reasoningEffort: "max" } }
    expect(judgeTierProvenance(v1).map((line) => line.split(":").slice(0, 2).join(":"))).toEqual(["zhipuai-byok:glm-5.3"])
    expect(judgeTierProvenance(v1)[0]).toContain("≠ 实打表")

    const guessed = clone(base) // 照 models.dev 文案给 MiniMax 直连补档
    guessed.provider["minimax-byok"]!.models["MiniMax-M3"] = { name: "MiniMax-M3", reasoning: true, variants: { 开: { thinking: { type: "enabled" } } } }
    const guessedFailures = judgeTierProvenance(guessed)
    expect(guessedFailures.map((line) => line.split(":").slice(0, 2).join(":"))).toEqual(["minimax-byok:MiniMax-M3", "minimax-byok:MiniMax-M3"])
    expect(guessedFailures.some((line) => line.includes("没有实打记录"))).toBe(true)
    expect(guessedFailures.some((line) => line.includes("本机未实打"))).toBe(true)

    const typo = clone(base) // 关档值写错:OR 的校验域里没有 "off"(bogus → 400),实打表逐字比对当场红
    typo.provider.codepuppy!.models["qwen4-max"]!.variants = { 关: { reasoningEffort: "off" }, 开: { reasoningEffort: "medium" } }
    expect(judgeTierProvenance(typo).map((line) => line.split(":").slice(0, 2).join(":"))).toEqual(["codepuppy:qwen4-max"])

    const reordered = clone(base) // 开排第一 ⇒ 标题辅助调用会带上「开」档的参数(qwen4-max 有真关的「关」档)
    reordered.provider.codepuppy!.models["qwen4-max"]!.variants = { 开: { reasoningEffort: "medium" }, 关: { reasoningEffort: "none" } }
    const reorderedFailures = judgeTierProvenance(reordered)
    expect(reorderedFailures.length).toBe(2) // 逐字不等(顺序也是表的一部分)+ 关档不在第一位
    expect(reorderedFailures.some((line) => line.includes("smallOptions"))).toBe(true)

    const dropped = clone(base) // 实打表登记了档位,注入却没有 —— 目录被人退回无档
    delete dropped.provider.codepuppy!.models["qwen3.7-plus"]!.variants
    expect(judgeTierProvenance(dropped)).toEqual([`codepuppy:qwen3.7-plus: 实打表登记了档位 ${JSON.stringify(VERIFIED_TIERS["codepuppy:qwen3.7-plus"]!.variants)},注入配置里却没有 variants`])
  })

  // `#1662`:「标题取第一档」在 OpenCode 2 上的实现 —— 2.x 的标题选档只认 id 为 none / minimal / low 的档,所以引擎配置给有档位的模型
  // 在档位表末尾多写一档 `none` = 第一档的原样拷贝(两类参数:settings 一类与请求体一类)。目录自己已有 `none` 档 ⇒ 原样;无档 ⇒ 不加。
  // 出货目录里没有 id 为 `none` 的档,所以「已有就不加」只能用合成输入判。真引擎那一格在 codepuppy-reasoning-badge-parity。
  test("#1662:有档位的模型在引擎配置末尾多一档 none = 第一档的拷贝;目录已有 none ⇒ 原样;无档 ⇒ 不加", () => {
    const engine = engineModelConfig({
      enabled_providers: ["p"],
      provider: {
        p: {
          npm: "@ai-sdk/openai-compatible",
          name: "P",
          options: { baseURL: "https://p.invalid/v1" },
          models: {
            toggle: { name: "toggle", reasoning: true, variants: { 关: { thinking: { type: "disabled" } }, 开: { thinking: { type: "enabled" } } } },
            effort: { name: "effort", reasoning: true, variants: { 低: { reasoningEffort: "low" }, 高: { reasoningEffort: "high" } } },
            own: { name: "own", reasoning: true, variants: { 高: { reasoningEffort: "high" }, none: { reasoningEffort: "none" } } },
            plain: { name: "plain" },
          },
        },
      },
    })
    const models = (engine.providers.p as { models: Record<string, { variants?: unknown; limit?: unknown; capabilities?: { reasoning?: { supported: boolean } } }> }).models
    // `#1894`:没有窗口的模型投影出正数保守窗口(压缩与技能索引按它算);输出上限未知仍写 0,引擎请求时走自己的兜底。
    for (const model of Object.values(models)) {
      expect((model.limit as { context: number }).context).toBeGreaterThan(0)
      expect((model.limit as { output: number }).output).toBe(0)
    }
    expect(models.toggle!.capabilities?.reasoning).toEqual({ supported: true })
    expect(models.plain!.capabilities?.reasoning).toEqual({ supported: false })
    expect(models.toggle!.variants).toEqual([
      { id: "关", body: { thinking: { type: "disabled" } } },
      { id: "开", body: { thinking: { type: "enabled" } } },
      { id: "none", body: { thinking: { type: "disabled" } } },
    ])
    expect(models.effort!.variants).toEqual([
      { id: "低", settings: { reasoningEffort: "low" } },
      { id: "高", settings: { reasoningEffort: "high" } },
      { id: "none", settings: { reasoningEffort: "low" } },
    ])
    expect(models.own!.variants).toEqual([
      { id: "高", settings: { reasoningEffort: "high" } },
      { id: "none", settings: { reasoningEffort: "none" } },
    ])
    expect("variants" in models.plain!).toBe(false)
  })
})

// REQ-228 #1420:「能不能看图」落成引擎 config 的 `modalities.input`(→ `capabilities.input.image`,真引擎那一格在
// engine-cases.test.ts)。这里判三件只在注入面能判的事:出货目录对每个直连模型都显式给了值;缺值按看不了图;
// 自定义节点的用户声明从 providers.add 一路落到真源与注入,声明一个不在清单里的 id 当场拒。
describe("REQ-228 #1420:直连 / 平台 / 自定义三段的图片输入能力", () => {
  const keyEverything = () => {
    for (const p of getModelCatalog(userData).byokProviders) plantSecret(p.keyEnv, `sk-${p.id}`)
    platformInputs.baseURL = "https://gw.example/v1"
    plantSecret("CODEPUPPY_API_KEY", "jwt")
    seedPlatform() // `#1556`:平台段只来自已应用快照(上游 V4 producer fixture)
  }
  type Models = Record<string, { modalities?: { input: string[] } }>

  // `#1556`:能不能看图是 BYOK 目录每个模型的 `image_input`(schema 必填,缺一个 = 整份拒绝);出处(models.dev 快照 +
  // deepseek-flash 实测)随首版内容记在随包 `_imageInputNote` 与 runbook §B,之后由 BYOK 目录发布维护。
  test("出货目录完备:imageInput 的键恰好是 models、值全是布尔(漏一个 = 新模型静默看不了图)", () => {
    for (const p of getModelCatalog(userData).byokProviders) {
      expect({ provider: p.id, keys: Object.keys(p.imageInput).sort() }).toEqual({ provider: p.id, keys: [...p.models].sort() })
      for (const [id, v] of Object.entries(p.imageInput)) expect({ provider: p.id, id, type: typeof v }).toEqual({ provider: p.id, id, type: "boolean" })
    }
  })

  test("注入:直连按目录、平台逐行只有 text(含上游本能看图的 claude-* / gpt-*)、每个模型都显式写 modalities", () => {
    keyEverything()
    const cfg = buildCodePuppyModelConfig(userData, platformInputs)!
    const image: string[] = []
    let total = 0
    for (const [providerID, def] of Object.entries(cfg.provider as Record<string, { models: Models }>)) {
      for (const [id, model] of Object.entries(def.models)) {
        total++
        expect({ providerID, id, explicit: Array.isArray(model.modalities?.input) }).toEqual({ providerID, id, explicit: true })
        if (model.modalities!.input.includes("image")) image.push(`${providerID}/${id}`)
        if (providerID === "codepuppy") expect({ id, input: model.modalities!.input }).toEqual({ id, input: ["text"] })
      }
    }
    expect(total).toBeGreaterThanOrEqual(20)
    // 手写,抄自 models.dev 2026-09-23(alibaba-cn / moonshotai-cn 同名模型的 modalities.input 含 image);deepseek-flash
    // 取 2026-10-31 直连带图实测(200,alpha-platform#565,runbook §B)。
    // #1851:BYOK 目录 v4(alpha-platform packages/gateway/src/byok-catalog.json,catalog_version 4)逐字承接。
    expect(image.sort()).toEqual([
      "alibaba-byok/qwen3.7-plus",
      "alibaba-byok/qwen3.8-flash",
      "alibaba-byok/qwen4-max",
      "deepseek-byok/deepseek-flash",
      "minimax-byok/MiniMax-M3",
      "minimax-byok/MiniMax-M3.1-Flash",
      "moonshot-byok/kimi-k3.1-pro",
      "zhipuai-byok/glm-5.3-flash",
    ])
    expect(Object.keys((cfg.provider.codepuppy as { models: Models }).models)).toContain("claude-sonnet-5.5")
  })

  test("注入逐字取已应用 BYOK 目录的 image_input(不回落平台同名条目、不回落 models.dev)", () => {
    keyEverything()
    pinByok((doc) => {
      const moonshot = doc.providers.find((p) => p.id === "moonshot")!
      moonshot.models = moonshot.models.map((m) => ({ ...m, image_input: false })) as never
      const zhipu = doc.providers.find((p) => p.id === "zhipuai")!
      zhipu.models = zhipu.models.map((m) => ({ ...m, image_input: m.id === "glm-5.3" })) as never
    })
    const provider = buildCodePuppyModelConfig(userData, platformInputs)!.provider as Record<string, { models: Models }>
    // 出货目录里 kimi-k3.1-pro 能看图、glm-5.3 不能;已应用目录翻转后,注入跟着翻转(不是硬编码)。
    expect(provider["moonshot-byok"]!.models["kimi-k3.1-pro"]!.modalities).toEqual({ input: ["text"] })
    expect(provider["zhipuai-byok"]!.models["glm-5.3"]!.modalities).toEqual({ input: ["text", "image"] })
    expect(provider["zhipuai-byok"]!.models["glm-5.3-flash"]!.modalities).toEqual({ input: ["text"] })
  })

  test("自定义节点:providers.add 带 imageInput ⇒ 真源逐字记下(去空白去重)、注入只给声明的那个 image;不在 models 里的 id ⇒ 拒,钥匙与真源都不动", async () => {
    let refreshed: ReturnType<typeof buildCodePuppyModelConfig>
    setProviderLifecycleDeps({
      refreshRuntime: async () => {
        syncSecretFiles(userData, {}, customProviderSecretValues(readCustomProviderRecords().map((record) => record.id)))
        refreshed = buildCodePuppyModelConfig(userData, platformInputs)
        return true
      },
    })
    const base = { id: "vision-node", name: "Vision", compat: "openai" as const, baseURL: "https://vision.invalid/v1", apiKey: SECRET, models: ["vl-a", "text-b"] }
    expect(await persistProviderAndRefresh({ ...base, imageInput: [" vl-a ", "vl-a"] })).toEqual({ ok: true })
    expect(fs.readFileSync(truthPath(), "utf8")).toBe(
      '{"v":1,"providers":[{"id":"vision-node","name":"Vision","compat":"openai","baseURL":"https://vision.invalid/v1","models":["vl-a","text-b"],"imageInput":["vl-a"]}]}\n',
    )
    expect((refreshed!.provider["vision-node"] as { models: Models }).models).toEqual({
      "vl-a": { name: "vl-a", modalities: { input: ["text", "image"] } },
      "text-b": { name: "text-b", modalities: { input: ["text"] } },
    } as Models)
    // 空声明 = 缺席(canonical 只写非空),不是一个 `[]` 键
    expect(await persistProviderAndRefresh({ ...base, imageInput: [] })).toEqual({ ok: true })
    expect(readCustomProviderRecords()).toEqual([{ id: "vision-node", name: "Vision", compat: "openai", baseURL: "https://vision.invalid/v1", models: ["vl-a", "text-b"] }])

    const before = fs.readFileSync(truthPath(), "utf8")
    const refused = await persistProviderAndRefresh({ ...base, id: "other-node", imageInput: ["not-listed"] })
    expect(refused).toEqual({ ok: false, reason: 'imageInput names a model that is not in the model list: "not-listed"' })
    expect(getByokKey("other-node")).toBeUndefined()
    expect(fs.readFileSync(truthPath(), "utf8")).toBe(before)
  })
})
