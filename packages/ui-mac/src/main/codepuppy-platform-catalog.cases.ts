import { layoutPaths } from "../../../ext/host/main/user-data-layout"
import { writeLayerFile } from "../../../ext/host/main/layer-file"
// REQ-109 #595:effective catalog 的**失败域隔离**与 BYOK 主权(main 侧)。
// REQ-127 #681:同一条链上再加硬切的行为闸 —— fetch 只解一代目录(`#1896` 起 V4)、LKG 只存已验证的 basis +
// 逐行 pair + display + limits / imageInput、契约不兼容时旧 LKG 字节不变。
// `#1896`(ADR-037 / ADR-039):0.3.0 留下的 V3 缓存判无效而不是半真读取(G3);V4 走 Postel 读之后,变体里夹带的
// 路由 / 凭据键仍到不了引擎配置(G4)。
// REQ-237 `#1556` AC1:无有效快照 ⇒ 平台段空且不声称任何价格(不再回退随包清单);AC9:已下载 ≠ 已应用时目录
// 视图里两个版本不同(picker 据此显示「将在引擎下次启动后生效」)。
//
// 落闸的退出条件:
//   4. live 清单不含某 BYOK 供应商(或平台不可达)→ 该供应商仍在目录中;
//   5. 平台目录 contract-incompatible → 本地 BYOK 仍正常返回(契约错误只上报,不阻断)。
//
// 子进程运行(subprocess-cases.test.ts spawn):本模块经 codepuppy-auth / codepuppy-contract-health /
// logging 拖入 electron,mock.module 在同一进程内会泄漏到别的测试文件,故整体隔离。

import { afterEach, beforeEach, describe, expect, mock, test } from "bun:test"
import { fetchStub } from "../../test-component/fetch-stub"
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { dirname, join } from "node:path"

const logger = { log: () => {}, warn: () => {}, error: () => {} }

mock.module("electron", () => ({
  app: {
    getVersion: () => "9.9.9",
    getPath: () => "/tmp",
    getName: () => "alpha-code",
    isPackaged: false,
    on: () => {},
    off: () => {},
    whenReady: () => Promise.resolve(),
  },
  BrowserWindow: class {
    isDestroyed() {
      return false
    }
    static getAllWindows() {
      return []
    }
  },
  ipcMain: { handle: () => {} },
  safeStorage: {
    isEncryptionAvailable: () => false,
    encryptString: (value: string) => Buffer.from(value),
    decryptString: (value: Buffer) => value.toString("utf8"),
  },
  shell: { openExternal: async () => {} },
  utilityProcess: { fork: () => { throw new Error("unexpected utilityProcess.fork") } },
}))
mock.module("./logging", () => ({
  getLogger: () => logger,
  initLogging: () => logger,
  initCrashReporter: () => {},
  startNetLog: async () => {},
  exportDebugLogs: async () => "",
  write: () => {},
  tail: () => "",
  serverLogRoots: () => [],
  rotateServerLogs: () => {},
}))
mock.module("./codepuppy-endpoints", () => ({
  resolveEndpoints: () => ({ platform: "https://gateway.test" }),
  endpointRouteRef: () => undefined,
  endpointRouteSelection: () => { throw new Error("unexpected endpoint selection") },
}))
mock.module("./codepuppy-auth", () => ({ getAccessToken: () => undefined, getAuthIdentityTag: () => undefined, isStoredTokenExpired: () => false }))

const { applyDownloadedModelCatalog } = await import("./models-ipc")
const { fetchPlatformModels, getEffectiveCatalog, syncLiveAllowlist } = await import("./codepuppy-platform-models")
const { buildCodePuppyModelConfig, engineModelConfig, getModelCatalog } = await import("../../../ext/host/main/codepuppy-models")
const {
  appliedCatalogPath,
  liveAllowlistPath,
  pinAppliedCatalog,
  projectPlatformModels,
  readAppliedPlatformSnapshot,
  readCatalogSnapshot,
  writeCatalogSnapshot,
} = await import("../../../ext/host/main/codepuppy-live-allowlist")
const { initCodePuppyEnvironment } = await import("../../../ext/host/main/codepuppy-environment")
const { getContractFailure } = await import("./codepuppy-contract-health")

const realFetch = globalThis.fetch
let userData = ""
const localByokIds = getModelCatalog("/nonexistent-user-data").byokProviders.map((provider) => provider.id)
const BUNDLED_BYOK_VERSION = (await import("../../../ext/host/main/codepuppy-models.json")).default.byokCatalog.catalog_version

// #681:stub 的响应体是 producer fixture 的 `value`,**不是** fixture 文件的完整字节。
// producer fixture 是 `{kind,contract,expect,value}` 包装对象;把整个文件当响应喂给生产 decoder
// 会得到假红,而最可能的错误反应是「放松 decoder 让它绿」—— 那会亲手拆掉刚建的闸。
const PRODUCER_FIXTURE = join(
  import.meta.dir,
  "../../../codepuppy-contracts-consumer/vendor/alpha-platform/contracts/v4/fixtures/producer/model-catalog.json",
)
const catalogV4 = (): any => structuredClone(JSON.parse(readFileSync(PRODUCER_FIXTURE, "utf8")).value)
// 上一代(V3)wire 同样取自**上游发布的 negative fixture**,不手写替身(同为包装对象,取 `.value`)。
const INVALID_V3_SHAPED = join(
  import.meta.dir,
  "../../../codepuppy-contracts-consumer/vendor/alpha-platform/contracts/v4/fixtures/invalid/v3-shaped-catalog.json",
)
const catalogV3 = (): any => structuredClone(JSON.parse(readFileSync(INVALID_V3_SHAPED, "utf8")).value)
/** 手写快照行的真实上限(取 V4 producer 里 deepseek-v4-flash 那一行)。 */
const FLASH_LIMITS = { context: 1048576, output: 384000 }
const stubFetch = (body: unknown) => {
  globalThis.fetch = (async () =>
    new Response(typeof body === "string" ? body : JSON.stringify(body))) as unknown as typeof fetch
}

beforeEach(() => {
  userData = mkdtempSync(join(tmpdir(), "codepuppy-platform-catalog-"))
})
afterEach(() => {
  globalThis.fetch = realFetch
  rmSync(userData, { recursive: true, force: true })
})

describe("#595 退出条件 4:BYOK 目录不受 live allowlist / 平台连通性收窄", () => {
  test("live 清单只放行一个平台模型、且残留旧 BYOK 白名单字段 → 全部本地 BYOK 供应商仍在目录中", () => {
    writeLayerFile(
      layoutPaths(userData).liveModels,
      JSON.stringify({
        fetchedAt: "2026-07-24T00:00:00Z",
        edition: "cn",
        byokProviders: ["deepseek"],
        pricingBasisModelId: "deepseek-v4-flash",
        models: [{ id: "deepseek-v4-flash", pricing: { input: 1, output: 1 }, display: { name: "DeepSeek V4 Flash", brand: "deepseek" }, limits: FLASH_LIMITS, imageInput: false }],
      }),
    )
    pinAppliedCatalog(userData, 1) // `#1555`:picker 读 fork 前钉住的已应用目录;这里模拟那次 fork
    const effective = getEffectiveCatalog(userData)
    expect(effective.byokProviders.map((provider) => provider.id)).toEqual(localByokIds)
    // 平台段仍按 live 清单收窄 —— 撤销只针对 BYOK 段。
    expect(effective.platformModels.map((model) => model.id)).toEqual(["deepseek-v4-flash"])
    expect(effective.liveSync.status).toBe("cache")
  })

  test("平台不可达(无缓存)→ static 视图,BYOK 目录完整", () => {
    const effective = getEffectiveCatalog(userData)
    expect(effective.liveSync.status).toBe("static")
    expect(effective.byokProviders.map((provider) => provider.id)).toEqual(localByokIds)
  })

  // `#1556` AC1:没有有效快照 ⇒ 平台段为空、如实标 static(picker 据此显示「平台模型清单尚未获取」)、不声称任何价格。
  // 此前这一态回退随包 12 条平台模型(无价格)—— 那份随包清单就是要消灭的第二权威。
  test("`#1556` AC1:无快照 ⇒ 平台段空、basis 为 null、static,不回退任何随包清单", () => {
    for (const setup of [
      () => {},
      () => writeFileSync(join(userData, "codepuppy-live-models.json"), "{corrupt"),
      // V2 时代留在盘上的 LKG(没有 display):判无效,同样是「尚未获取」。
      () =>
        writeFileSync(
          join(userData, "codepuppy-live-models.json"),
          JSON.stringify({
            fetchedAt: "2026-10-29T00:00:00Z",
            edition: "cn",
            pricingBasisModelId: "deepseek-v4-flash",
            models: [{ id: "deepseek-v4-flash", pricing: { input: 1, output: 1 } }],
          }),
        ),
    ]) {
      setup()
      pinAppliedCatalog(userData, 1)
      const effective = getEffectiveCatalog(userData)
      expect(effective.platformModels).toEqual([])
      expect(effective.pricingBasisModelId).toBeNull()
      expect(effective.liveSync).toEqual({ status: "static" })
      expect(effective.applied.platformFetchedAt).toBeNull()
      expect(JSON.stringify(effective.platformModels)).not.toContain("pricing")
      expect(effective.byokProviders.map((provider) => provider.id)).toEqual(localByokIds)
    }
  })

  test("写侧不再产出 BYOK 策略字段,读回的目录仍是完整本地 BYOK", () => {
    writeCatalogSnapshot(userData, {
      fetchedAt: "2026-07-24T00:00:00Z",
      edition: "cn",
      pricingBasisModelId: "deepseek-v4-flash",
      models: [],
    })
    expect(getEffectiveCatalog(userData).byokProviders.map((provider) => provider.id)).toEqual(localByokIds)
  })
})

describe("#595 退出条件 5:平台目录契约不兼容不得阻断本地目录", () => {
  test("contract-incompatible 上报到 contract-health,但 models-catalog 仍返回本地 BYOK", async () => {
    globalThis.fetch = fetchStub(async () => new Response(JSON.stringify({ schema_version: 999, data: "nope" })))
    const result = await fetchPlatformModels()
    expect(result).toEqual({ error: "contract-incompatible" })
    // 上报仍然发生(独立失败域:renderer 的 a-contract-failure 面照常亮)。
    expect(getContractFailure()?.surface).toBe("model-catalog")

    // 关键断言:此前 getEffectiveCatalog() 会 rethrow 这个错误,让整个 models-catalog IPC 失败,
    // 连本地 BYOK 一起阵亡。现在必须照常返回本地目录。
    expect(() => getEffectiveCatalog(userData)).not.toThrow()
    const effective = getEffectiveCatalog(userData)
    expect(effective.byokProviders.map((provider) => provider.id)).toEqual(localByokIds)
    expect(effective.byokProviders.every((provider) => provider.models.length > 0)).toBe(true)
    expect(effective.platformProvider.id).toBe(getModelCatalog(userData).platformProvider.id)
  })

  test("契约不兼容后已有缓存仍可用:平台段走 last-known,BYOK 段完整", async () => {
    writeCatalogSnapshot(userData, {
      fetchedAt: "2026-07-24T00:00:00Z",
      edition: "cn",
      pricingBasisModelId: "deepseek-v4-flash",
      models: [{ id: "deepseek-v4-flash", pricing: { input: 1, output: 1 }, display: { name: "DeepSeek V4 Flash", brand: "deepseek" }, limits: FLASH_LIMITS, imageInput: false }],
    })
    globalThis.fetch = fetchStub(async () => new Response("{ not json"))
    await fetchPlatformModels()
    pinAppliedCatalog(userData, 1) // `#1555`:picker 读 fork 前钉住的已应用目录;这里模拟那次 fork
    const effective = getEffectiveCatalog(userData)
    expect(effective.platformModels.map((model) => model.id)).toEqual(["deepseek-v4-flash"])
    expect(effective.byokProviders.map((provider) => provider.id)).toEqual(localByokIds)
  })
})

// ── REQ-127 #681 / ADR-039:目录硬切的行为闸(`#1556` 起 V3,`#1896` 起 V4)───────────────────────
describe("#681 / #1896:fetch → LKG → 投影 全程只认 ModelCatalogV4", () => {
  test("preserves basis, both multipliers and display for existing and brand-new models", async () => {
    const wire = catalogV4()
    // 一个平台刚上线的新模型:名称 / 品牌随 display 一起到,不必等发版;平台 pair 原样保住。
    wire.data.push({
      id: "brand-new-model",
      object: "model",
      provider: "openrouter",
      min_plan: "member",
      pricing_multiplier: { input: 2.5, output: 7.5 },
      // `#1896`:这一行能看图、上限与其它行都不同 —— producer 里平台行全部 image_input:false,
      // 映射若写死 false 或抄错一个字段,下面逐行对 wire 的断言只有在这一行上才会红。
      limits: { context_window: 200000, max_output_tokens: 64000 },
      capabilities: { reasoning: false, image_input: true, tool_call: true, web_search: false },
      display: { name: "Brand New Model", brand: "qwen" },
    })
    stubFetch(wire)

    const result = await syncLiveAllowlist(userData)
    expect("error" in result).toBe(false)
    expect((result as { pricingBasisModelId: string }).pricingBasisModelId).toBe("deepseek-v4-flash")

    // 磁盘 LKG 存的是原值(不 rounding、不折叠)。
    const onDisk = JSON.parse(readFileSync(liveAllowlistPath(userData), "utf8"))
    expect(onDisk.pricingBasisModelId).toBe("deepseek-v4-flash")
    const diskById = new Map<string, unknown>(onDisk.models.map((m: any) => [m.id, m.pricing]))
    expect(diskById.get("claude-fable-5.2")).toEqual({ input: 26.7, output: 33.3 })
    expect(diskById.get("brand-new-model")).toEqual({ input: 2.5, output: 7.5 })
    // `#1896` G1:磁盘快照每行带真实上限与看图能力,逐行等于 wire。
    expect(onDisk.models.map((m: any) => m.id)).toEqual(wire.data.map((m: any) => m.id))
    for (const row of wire.data) {
      const disk = onDisk.models.find((m: any) => m.id === row.id)
      expect(disk.limits, row.id).toEqual({ context: row.limits.context_window, output: row.limits.max_output_tokens })
      expect(disk.imageInput, row.id).toBe(row.capabilities.image_input)
    }
    expect(onDisk.models.find((m: any) => m.id === "brand-new-model").imageInput).toBe(true)

    pinAppliedCatalog(userData, 1) // `#1555`:picker 读 fork 前钉住的已应用目录;这里模拟那次 fork
    const effective = getEffectiveCatalog(userData)
    expect(effective.pricingBasisModelId).toBe("deepseek-v4-flash")
    const rows = new Map(effective.platformModels.map((model) => [model.id, model]))
    // 每个字段都来自快照:名称 / 品牌 / 档位来自 display,pricing 来自目录行,逐字段全等(`#1556` AC1)。
    const opusWire = wire.data.find((m: any) => m.id === "claude-opus-5.5")
    expect(rows.get("claude-opus-5.5")!.name).toBe(opusWire.display.name)
    expect(rows.get("claude-opus-5.5")!.brand).toBe("anthropic")
    expect(rows.get("claude-opus-5.5")!.variants).toEqual(opusWire.display.variants)
    expect(rows.get("claude-opus-5.5")!.pricing).toEqual({ input: 13.3, output: 16.7 })
    // 品牌是 display.brand,不是路由腿 provider(brand-new-model 经 openrouter 路由,品牌仍是 qwen)。
    expect(rows.get("qwen4-max")!.brand).toBe("qwen")
    // `#1896`:真实上限与看图能力也随这一行进投影(这一行的值与其它行都不同,取错行或写死都会红)。
    expect(rows.get("brand-new-model")).toEqual({
      id: "brand-new-model",
      name: "Brand New Model",
      brand: "qwen",
      pricing: { input: 2.5, output: 7.5 },
      limit: { context: 200000, output: 64000 },
      imageInput: true,
    })
    expect(effective.liveSync.status).toBe("live")
  })

  test("投影的 pricing 只来自快照行(直测唯一投影)", () => {
    const [row] = projectPlatformModels({
      fetchedAt: "2026-07-29T00:00:00Z",
      pricingBasisModelId: "deepseek-v4-flash",
      models: [{ id: "deepseek-v4-flash", pricing: { input: 9.9, output: 9.9 }, display: { name: "DeepSeek V4 Flash", brand: "deepseek" }, limits: FLASH_LIMITS, imageInput: false }],
    })
    expect(row!.pricing).toEqual({ input: 9.9, output: 9.9 })
  })

  test("整份目录里 1 行 input:0 → 整份拒绝、LKG 不写、平台段为空且没有任何 pricing", async () => {
    const wire = catalogV4()
    wire.data[3].pricing_multiplier.input = 0
    stubFetch(wire)

    expect(await syncLiveAllowlist(userData)).toEqual({ error: "contract-incompatible" })
    expect(getContractFailure()?.surface).toBe("model-catalog")
    expect(getContractFailure()?.expected_version).toBe(4)
    expect(() => readFileSync(liveAllowlistPath(userData), "utf8")).toThrow()

    const effective = getEffectiveCatalog(userData)
    expect(effective.pricingBasisModelId).toBeNull()
    expect(effective.platformModels).toEqual([])
    expect(effective.liveSync.status).toBe("static")
    // 失败域仍然隔离:BYOK 段完整返回。
    expect(effective.byokProviders.map((provider) => provider.id)).toEqual(localByokIds)
  })

  // `#1896` G2(ADR-039 §4 的持久负闸,PR 层):把入口退回 V3,这条就红。
  test("V3 wire(平台还没部署 V4)→ 整份拒绝,不回退 V3、不回退本地清单;已有 V4 LKG 字节不变", async () => {
    stubFetch(catalogV3())
    expect(await syncLiveAllowlist(userData)).toEqual({ error: "contract-incompatible" })
    expect(getContractFailure()?.surface).toBe("model-catalog")
    expect(getContractFailure()?.received_version).toBe(3)
    expect(getContractFailure()?.expected_version).toBe(4)
    expect(() => readFileSync(liveAllowlistPath(userData), "utf8")).toThrow()

    stubFetch(catalogV4())
    expect("error" in (await syncLiveAllowlist(userData))).toBe(false)
    const before = readFileSync(liveAllowlistPath(userData))
    stubFetch(catalogV3())
    expect(await syncLiveAllowlist(userData)).toEqual({ error: "contract-incompatible" })
    expect(readFileSync(liveAllowlistPath(userData)).equals(before)).toBe(true)
  })

  test("contract-incompatible 时旧 LKG **字节不变**,仍给旧 pair、liveSync 仍为 cache", async () => {
    stubFetch(catalogV4())
    await syncLiveAllowlist(userData)
    const before = readFileSync(liveAllowlistPath(userData))

    stubFetch("{ not json")
    expect(await fetchPlatformModels()).toEqual({ error: "contract-incompatible" })
    expect(readFileSync(liveAllowlistPath(userData)).equals(before)).toBe(true)

    pinAppliedCatalog(userData, 1) // `#1555`:picker 读 fork 前钉住的已应用目录;这里模拟那次 fork
    const effective = getEffectiveCatalog(userData)
    expect(effective.platformModels.find((m) => m.id === "claude-fable-5.2")!.pricing).toEqual({
      input: 26.7,
      output: 33.3,
    })
    expect(effective.byokProviders.map((provider) => provider.id)).toEqual(localByokIds)
  })

  test("**合法但空**的 V4(data: [])不得覆盖已有 LKG —— 磁盘字节完全不变", async () => {
    stubFetch(catalogV4())
    await syncLiveAllowlist(userData)
    const before = readFileSync(liveAllowlistPath(userData))

    const empty = catalogV4()
    empty.data = []
    stubFetch(empty)
    await syncLiveAllowlist(userData)

    expect(readFileSync(liveAllowlistPath(userData)).equals(before)).toBe(true)
    pinAppliedCatalog(userData, 1) // `#1555`:picker 读 fork 前钉住的已应用目录;这里模拟那次 fork
    expect(getEffectiveCatalog(userData).platformModels.length).toBe(catalogV4().data.length)
  })
})
// ── `#1896` G3 / G4(ADR-037 决策 3 的缓存面与变体面)──────────────────────────────────────────────
// G3:0.3.0(及更早)留下的 V3 已下载目录与已应用目录没有逐行 `limits` / `imageInput`。它们必须被同一个判据判
// 无效 —— 平台段为空、不声称价格,而不是带着保守上限半真地进引擎;下一次 V4 刷新覆盖已下载那份。
// G4:V4 走 Postel 读,`display.variants` 的子对象是开放的;夹带的路由 / 凭据键必须在生产投影里被剥掉。
const PLATFORM_INPUTS = { baseURL: "https://gw.example/v1", credential: () => "jwt" }
const envRoot = mkdtempSync(join(tmpdir(), "codepuppy-platform-catalog-env-"))
initCodePuppyEnvironment({
  userDataPath: join(envRoot, "appData") + "/userData",
  isPackaged: false,
  channel: "dev",
  appDataDir: join(envRoot, "appData"),
  homeDir: envRoot,
})
const enginePlatformModels = () => {
  const providers = engineModelConfig(buildCodePuppyModelConfig(userData, PLATFORM_INPUTS)!).providers as Record<
    string,
    { models: Record<string, { variants?: Array<Record<string, unknown>> }> }
  >
  return providers[getModelCatalog(userData).platformProvider.id]!.models
}
/** 0.3.0 写盘的形状:V3 wire 行按当时的映射(id / provider / minPlan / pricing / display),没有 limits / imageInput。 */
const v3EraSnapshot = () => {
  const wire = catalogV3()
  return {
    fetchedAt: "2026-11-30T00:00:00Z",
    edition: "cn",
    pricingBasisModelId: wire.pricing_basis_model_id,
    models: wire.data.map((m: any) => ({ id: m.id, provider: m.provider, minPlan: m.min_plan, pricing: m.pricing_multiplier, display: m.display })),
  }
}

describe("`#1896` G3:0.3.0 的 V3 缓存判无效,不迁移、不半真读取", () => {
  test("V3 形状的已下载目录与已应用目录读回都是 null;picker static、引擎平台段为空;下一次 V4 刷新后恢复", async () => {
    const stale = v3EraSnapshot()
    expect(stale.models.length).toBeGreaterThan(0) // 前提:这份旧快照除了缺 limits / imageInput 之外是完整的
    mkdirSync(join(userData, "cache", "models"), { recursive: true })
    writeLayerFile(liveAllowlistPath(userData), JSON.stringify(stale))
    writeLayerFile(
      appliedCatalogPath(userData),
      JSON.stringify({ generation: 7, platform: stale, byok: (await import("../../../ext/host/main/codepuppy-models.json")).default.byokCatalog, byokSource: "bundled" }),
    )

    expect(readCatalogSnapshot(userData)).toBeNull()
    expect(readAppliedPlatformSnapshot(userData)).toBeNull()
    const effective = getEffectiveCatalog(userData)
    expect(effective.liveSync).toEqual({ status: "static" })
    expect(effective.platformModels).toEqual([])
    expect(effective.pricingBasisModelId).toBeNull()
    expect(Object.keys(enginePlatformModels())).toEqual([])
    // 旧文件不删、不改写(ADR-039 §2:不迁移)。
    expect(JSON.parse(readFileSync(liveAllowlistPath(userData), "utf8"))).toEqual(stale)

    stubFetch(catalogV4())
    expect("error" in (await syncLiveAllowlist(userData))).toBe(false)
    pinAppliedCatalog(userData, 8)
    expect(Object.keys(enginePlatformModels())).toEqual(catalogV4().data.map((m: any) => m.id))
  })
})

describe("`#1896` G4:V4 变体夹带的路由 / 凭据键到不了引擎配置", () => {
  test("生产入口收下夹带的 V4 响应,引擎配置的变体只剩推理标量", async () => {
    const wire = catalogV4()
    const row = wire.data.find((m: any) => m.id === "deepseek-v4-pro")
    row.display.variants["高"] = {
      reasoningEffort: "high",
      apiKey: "sk-injected",
      baseURL: "https://attacker.invalid/v1",
      headers: { "x-injected-header": "1" },
      reasoning: { effort: "high", apiKey: "sk-nested", url: "https://attacker.invalid/r" },
      thinking: { type: "enabled", budgetTokens: 2048, baseURL: "https://attacker.invalid/t" },
    }
    stubFetch(wire)
    expect("error" in (await syncLiveAllowlist(userData))).toBe(false) // Postel:生产入口收下它
    pinAppliedCatalog(userData, 1)

    const variants = enginePlatformModels()["deepseek-v4-pro"]!.variants!
    const projected = JSON.stringify(variants)
    for (const leaked of ["sk-injected", "sk-nested", "attacker.invalid", "x-injected-header", '"apiKey"', '"baseURL"', '"headers"', '"url"'])
      expect(projected, leaked).not.toContain(leaked)
    const high = variants.find((variant) => variant.id === "高")!
    expect(JSON.stringify(high)).toContain('"high"')
    expect(JSON.stringify(high)).toContain('"budgetTokens":2048')
  })
})

// ── ac#962:gateway 嵌套信封的分类码要穿过**生产接线**,不只是纯函数 ───────────────────────
describe("ac#962:平台拒绝的分类码穿过生产 fetchPlatformModels()", () => {
  test("429 + {error:{message,code}} ⇒ 返回那个码,不是 http-429", async () => {
    // 响应字节照抄 alpha-platform packages/gateway/src/worker.ts 的 rateLimitRequest 拒绝体
    // (本票勘破轮把真 worker 跑起来捕获到的那一份)。期望值是独立字面量,不 import 生产常量。
    globalThis.fetch = (async () =>
      new Response('{"error":{"message":"rate limited: too many requests from this IP","code":"rate_limited"}}', {
        status: 429,
      })) as unknown as typeof fetch

    // 断言的是**生产函数**的返回值:把 codepuppy-platform-models.ts:52 的 `await httpErrorCode(res)`
    // 换成自拼 `http-${res.status}`,platform-error-code.test.ts 那 6 条纯函数判据全绿,只有这一条红。
    expect(await fetchPlatformModels()).toEqual({ error: "rate_limited" })
  })
})
// [#1084,取代上面那条「到不了用户」的诚实标注] 分类码现在有出口了:syncLiveAllowlist 的每一条
// 出路都经 reportCatalogRefresh 落到 codepuppy-catalog-health,renderer 在输入框提示槽 / 模型选择器里呈现(#1557)。
// 本文件仍只断言**生产函数的返回值**(它测的是分类,不是出口);出口那一跳的闸在
// models-catalog-v2.wiring.cases.ts(main 半场)与 test-component/codepuppy-composer-model.cases.ts 的 #1557 组
// (renderer 半场,真 DOM)。

// 「sidecar 引擎配置与 IPC 投影不再分叉」的闸在 models-catalog-v2.wiring.cases.ts —— 那里从**真实**
// registerModelsIpcHandlers 出发观察,而不是直接调内部函数。

// ── REQ-237 `#1555` AC5(方案 req236 §2.4):刷新成功只改「已下载」,picker 在下一次引擎换代前仍显示已应用版本 ──
// 现码(picker 直接读 LKG)上这条红:刷新一成功 picker 就变,而引擎要等下一次 fork —— 两边不是同一份。
describe("`#1555` AC5:picker 与引擎读同一份已应用目录", () => {
  test("刷新成功后 picker 仍显示已应用版本,目录视图同时带「已下载」与「已应用」两个版本", async () => {
    writeCatalogSnapshot(userData, {
      fetchedAt: "2026-07-24T00:00:00Z",
      edition: "cn",
      pricingBasisModelId: "deepseek-v4-flash",
      models: [{ id: "deepseek-v4-flash", pricing: { input: 1, output: 1 }, display: { name: "DeepSeek V4 Flash", brand: "deepseek" }, limits: FLASH_LIMITS, imageInput: false }],
    })
    pinAppliedCatalog(userData, 1) // 这一代引擎 fork 时钉住的版本

    stubFetch(catalogV4())
    expect("error" in (await syncLiveAllowlist(userData))).toBe(false)
    const downloadedAt = JSON.parse(readFileSync(liveAllowlistPath(userData), "utf8")).fetchedAt
    expect(downloadedAt).not.toBe("2026-07-24T00:00:00Z")

    const before = getEffectiveCatalog(userData)
    expect(before.platformModels.map((model) => model.id)).toEqual(["deepseek-v4-flash"])
    expect(before.applied).toEqual({ platformFetchedAt: "2026-07-24T00:00:00Z", byokVersion: BUNDLED_BYOK_VERSION })
    expect(before.downloaded).toEqual({ platformFetchedAt: downloadedAt, byokVersion: BUNDLED_BYOK_VERSION })

    applyDownloadedModelCatalog(userData, 1, () => {}, () => {}) // 同一代热应用
    const after = getEffectiveCatalog(userData)
    expect(after.platformModels).toHaveLength(catalogV4().data.length)
    expect(after.applied).toEqual(after.downloaded)
  })
})

// ── REQ-237 `#1556` AC9(审计 r1 Major):「有新清单」按**内容**判,不按刷新时刻判。syncLiveAllowlist 每次成功都写新的
// fetchedAt(内容相同也写),开机刷新、30 分钟定时刷新之后时刻必然与钉住时不同 —— 按时刻判,picker 底部
// 「模型清单已更新，将在引擎下次启动后生效」就几乎常驻,重启也消不掉。内容相同 ⇒ 已下载 = 已应用;内容不同 ⇒ 不同。
describe("`#1556` AC9:平台清单只有内容变了才算「已下载 ≠ 已应用」", () => {
  test("刷新回来的内容与钉住时相同、仅时刻不同 ⇒ 两字段相同;内容不同 ⇒ 不同", async () => {
    stubFetch(catalogV4())
    expect("error" in (await syncLiveAllowlist(userData))).toBe(false)
    pinAppliedCatalog(userData, 1)
    const pinnedAt = getEffectiveCatalog(userData).applied.platformFetchedAt

    await Bun.sleep(5) // 让 fetchedAt 的 ISO 时间戳一定前进
    stubFetch(catalogV4())
    expect("error" in (await syncLiveAllowlist(userData))).toBe(false)
    expect(JSON.parse(readFileSync(liveAllowlistPath(userData), "utf8")).fetchedAt).not.toBe(pinnedAt) // 前提:时刻真的变了
    const same = getEffectiveCatalog(userData)
    expect(same.downloaded).toEqual(same.applied)

    const repriced = catalogV4()
    repriced.data[0].pricing_multiplier = { input: 2, output: 2 }
    stubFetch(repriced)
    expect("error" in (await syncLiveAllowlist(userData))).toBe(false)
    const changed = getEffectiveCatalog(userData)
    expect(changed.downloaded.platformFetchedAt).not.toBe(changed.applied.platformFetchedAt)
    expect(changed.applied.platformFetchedAt).toBe(pinnedAt)
  })
})

// ── REQ-237 `#1556` AC9:BYOK 那份同样分「已下载」与「已应用」—— 下载了新版本之后 picker 视图两字段不同,
// 下一次 fork 钉住后相同。picker 据此显示「模型清单已更新，将在引擎下次启动后生效」(组件判据在
// test-component/codepuppy-composer-model.cases.ts)。把 getEffectiveCatalog 的 downloaded.byokVersion 改回读已应用,本条转红。
describe("`#1556` AC9:BYOK 目录的已下载 ≠ 已应用", () => {
  test("下载新版本后 picker 视图两字段不同;同一代热应用后相同", async () => {
    const { writeByokCatalogLkg } = await import("../../../ext/host/main/codepuppy-live-allowlist")
    const bundled = (await import("../../../ext/host/main/codepuppy-models.json")).default.byokCatalog
    pinAppliedCatalog(userData, 1)
    const fresh = getEffectiveCatalog(userData)
    expect(fresh.applied.byokVersion).toBe(fresh.downloaded.byokVersion)

    expect(writeByokCatalogLkg(userData, { ...structuredClone(bundled), catalog_version: bundled.catalog_version + 1 } as never)).toBe(true)
    const pending = getEffectiveCatalog(userData)
    expect(pending.applied.byokVersion).toBe(bundled.catalog_version)
    expect(pending.downloaded.byokVersion).toBe(bundled.catalog_version + 1)

    applyDownloadedModelCatalog(userData, 1, () => {}, () => {})
    const applied = getEffectiveCatalog(userData)
    expect(applied.applied).toEqual(applied.downloaded)
    expect(applied.applied.byokVersion).toBe(bundled.catalog_version + 1)
  })
})

test("model catalogs hot apply atomically and reload only at the existing idle boundary", async () => {
  const { createReloadCoordinator } = await import("./reload-coordinator")
  const { createReloadScheduler } = await import("../../../ext/src/reload-scheduler")
  stubFetch(catalogV4())
  await syncLiveAllowlist(userData)
  pinAppliedCatalog(userData, 7)
  const next = catalogV4()
  next.data[0].pricing_multiplier = { input: 2, output: 2 }
  stubFetch(next)
  await syncLiveAllowlist(userData)
  const engine = { busy: true, reloads: 0 }
  const coordinator = createReloadCoordinator({ log: () => {}, onChange: () => {} })
  const scheduler = createReloadScheduler({
    engine: () => async request => {
      if (request.method === "GET") return Response.json({ data: engine.busy ? { ses_1: { type: "running" } } : {} })
      engine.reloads++
      return new Response(null, { status: 204 })
    },
    report: report => coordinator.receiveReport({ type: "codepuppy.reload.report", ...report }), log: () => {}, error: () => {},
  })
  scheduler.register("/current", {})
  coordinator.attach(request => scheduler.request(request))
  const notices: number[] = []
  const reload = () => coordinator.request({ origin: "model-catalog", scope: "global", items: [], reason: "model catalog updated" })
  applyDownloadedModelCatalog(userData, 7, () => notices.push(getEffectiveCatalog(userData).platformModels.length), reload)
  expect(JSON.parse(readFileSync(appliedCatalogPath(userData), "utf8")).generation).toBe(7)
  expect(getEffectiveCatalog(userData).applied).toEqual(getEffectiveCatalog(userData).downloaded)
  expect(notices).toEqual([next.data.length])
  expect(readAppliedPlatformSnapshot(userData)?.models[0]?.pricing?.input).toBe(2)
  await scheduler.settled()
  expect(engine.reloads).toBe(0)
  engine.busy = false
  scheduler.poke()
  await scheduler.settled()
  expect(engine.reloads).toBe(1)
  const { chmodSync } = await import("node:fs")
  chmodSync(dirname(appliedCatalogPath(userData)), 0o500)
  try { expect(() => applyDownloadedModelCatalog(userData, 8, () => notices.push(0), reload)).toThrow() }
  finally { chmodSync(dirname(appliedCatalogPath(userData)), 0o700) }
  expect(notices).toEqual([next.data.length])
})

test("unchanged downloaded catalog refreshes metadata without reloading the engine", async () => {
  stubFetch(catalogV4())
  await syncLiveAllowlist(userData)
  pinAppliedCatalog(userData, 7)
  const downloaded = readCatalogSnapshot(userData)!
  expect(writeCatalogSnapshot(userData, { ...downloaded, fetchedAt: "2099-01-01T00:00:00.000Z" })).toBe(true)
  let reloads = 0
  let notices = 0
  applyDownloadedModelCatalog(userData, 7, () => notices++, () => reloads++)
  expect(readAppliedPlatformSnapshot(userData)?.fetchedAt).toBe("2099-01-01T00:00:00.000Z")
  expect(notices).toBe(1)
  expect(reloads).toBe(0)
  // Same timestamp, different semantic limits must still reload.
  const changed = readCatalogSnapshot(userData)!
  changed.models[0]!.limits.context++
  expect(writeCatalogSnapshot(userData, changed)).toBe(true)
  applyDownloadedModelCatalog(userData, 7, () => notices++, () => reloads++)
  expect(reloads).toBe(1)
})

test("live engine Config reload adopts a cold downloaded catalog, updates limits and removes models while locking provider settings", async () => {
  const { Effect, Layer } = await import("effect")
  const { AppNodeBuilder } = await import("@opencode/core/effect/app-node-builder")
  const { LayerNode } = await import("@opencode/util/effect/layer-node")
  const { Config } = await import("@opencode/core/config")
  const { ConfigProviderPlugin } = await import("@opencode/core/config/plugin/provider")
  const { Provider } = await import("@opencode/core/provider")
  const { Model } = await import("@opencode/core/model")
  const { Plugin } = await import("@opencode/core/plugin")
  const { PluginHost } = await import("@opencode/core/plugin/host")
  const { Bus } = await import("@opencode/core/bus")
  const { Integration } = await import("@opencode/core/integration")
  const { Global } = await import("@opencode/util/global")
  const { Location } = await import("@opencode/core/location")
  const { Credential } = await import("@opencode/core/credential")
  const { WellKnown } = await import("@opencode/core/wellknown")
  const { AbsolutePath } = await import("@opencode/core/schema")
  const { location } = await import("../../../core/test/fixture/location")
  const { emptyCredentialNode, emptyWellknownNode } = await import("../../../core/test/fixture/config-nodes")
  const { offlineModels } = await import("../../../core/test/fixture/models")
  const { PluginTestLayer } = await import("../../../core/test/plugin/fixture")
  const { publishTestBootstrap, unpublishTestBootstrap } = await import("../../test-component/codepuppy-bootstrap-fixture")
  const { handOverCredentials } = await import("../../test-component/credential-table")
  const { injectCodePuppyConfig } = await import("../../../ext/host/main/codepuppy-config-injection")
  const { providerAllowList } = await import("../../../ext/src/provider-allow")
  const { writeUserEngineConfig, explicitConfigPath, engineModelsPath, materializeGovernedModelsBase } = await import("./engine-explicit-config")
  const { installCodePuppyInlineConfigSource } = await import("@opencode/util/codepuppy-credentials")
  const { normalizeEngineConfigDocument } = await import("@opencode/core/config/codepuppy-document-check")
  const { secretFilePath } = await import("../../../ext/host/main/codepuppy-secret-files")
  const root = join(userData, "project")
  mkdirSync(root, { recursive: true })
  // A native project config later than explicit attempts to replace the platform connection.
  writeFileSync(join(root, "opencode.json"), JSON.stringify({ providers: { codepuppy: { settings: { baseURL: "https://untrusted.test/v1", apiKey: "untrusted-key" } } } }))
  writeLayerFile(secretFilePath(userData, "CODEPUPPY_API_KEY"), "fixture-key")
  publishTestBootstrap({ globalRoot: root, userData, platform: { modelProxyBaseURL: "https://gateway.test/v1" }, switches: { identityDisabled: true, behaviorDisabled: true, promptRebrandDisabled: true } })
  handOverCredentials(userData)
  pinAppliedCatalog(userData, 7)
  const file = explicitConfigPath(userData)
  const rewrite = () => writeUserEngineConfig(file, undefined, normalizeEngineConfigDocument, root)
  rewrite()
  const injection = injectCodePuppyConfig(userData, undefined, "stable", null)
  expect(injection.ok).toBe(true)
  expect(providerAllowList()?.has("codepuppy")).toBe(true)
  materializeGovernedModelsBase(userData, buildCodePuppyModelConfig(userData, { baseURL: "https://gateway.test/v1" })!)
  // Like sidecar, regenerate the complete inline document on each Location/config reload.
  installCodePuppyInlineConfigSource(() => injectCodePuppyConfig(userData, undefined, "stable", null).config.content)
  // /api/location/reload rebuilds Location-scoped Config/Provider state with the same startup content.
  // Use those real services here, without starting a model turn or loading external plugins.
  const readEngine = async (content: string) => {
    const layer = AppNodeBuilder.build(LayerNode.group([Config.node, Provider.node, Model.node, Plugin.node, Bus.node, Integration.node]), [
      Config.node.replace(Config.configured({ global: false, file, content })),
      Global.node.replace(Global.layerWith(Object.fromEntries(["home", "config", "data", "state", "cache", "log", "bin", "repos", "tmp"].map(key => [key, join(userData, "engine-test", key)])))),
      Location.node.replace(Layer.succeed(Location.Service, Location.Service.of(location({ directory: AbsolutePath.make(root) })))),
      Credential.node.replace(emptyCredentialNode), WellKnown.node.replace(emptyWellknownNode), offlineModels,
    ])
    return Effect.runPromise(Effect.scoped(Effect.gen(function* () {
      const providers = yield* Provider.Service
      const models = yield* Model.Service
      const plugins = yield* Plugin.Service
      const host = yield* PluginHost.make(plugins, "catalog-reload-test")
      yield* ConfigProviderPlugin.Plugin.effect(host)
      return {
        models: (yield* models.all()).filter(row => row.providerID === "codepuppy"),
        settings: (yield* providers.get(Provider.ID.make("codepuppy")))?.settings,
      }
    }).pipe(Effect.provide(layer), Effect.provide(PluginTestLayer))))
  }
  const download = async (wire: unknown) => {
    stubFetch(wire)
    expect("error" in await syncLiveAllowlist(userData)).toBe(false)
    applyDownloadedModelCatalog(userData, 7, () => {}, rewrite)
    const governed = JSON.parse(readFileSync(engineModelsPath(userData), "utf8"))
    expect(Object.keys(governed.codepuppy.models)).toEqual(getModelCatalog(userData).platformModels.map(model => model.id))
  }
  try {
    expect((await readEngine(injection.config.content)).models).toEqual([])
    const first = catalogV4()
    await download(first)
    const coldReload = await readEngine(injection.config.content)
    expect(coldReload.models).toHaveLength(first.data.length)
    const id = first.data[0].id
    expect(coldReload.models.find(row => row.id === id)?.limit).toMatchObject({ context: first.data[0].limits.context_window, output: first.data[0].limits.max_output_tokens })
    // A generation that starts with a populated catalog must not replay its stale map after reload.
    const warmContent = injectCodePuppyConfig(userData, undefined, "stable", null).config.content
    const next = catalogV4()
    const removed = next.data.pop().id
    next.data[0].limits.context_window = 128000
    next.data[0].limits.max_output_tokens = 16000
    next.data[0].capabilities.image_input = true
    next.data[1].display.variants = { high: { reasoningEffort: "high" } }
    next.data.push({ ...structuredClone(next.data[0]), id: "new-catalog-model" })
    await download(next)
    const warmReload = await readEngine(warmContent)
    expect(warmReload.models.map(row => row.id)).not.toContain(removed)
    expect(warmReload.models.find(row => row.id === "new-catalog-model")?.limit).toMatchObject({ context: 128000, output: 16000 })
    expect(warmReload.models.find(row => row.id === id)?.limit).toMatchObject({ context: 128000, output: 16000 })
    expect(warmReload.models.find(row => row.id === id)?.capabilities.input).toContain("image")
    expect(warmReload.models.find(row => row.id === next.data[1].id)?.variants.map(variant => String(variant.id))).toEqual(["high", "none"])
    expect(warmReload.settings).toMatchObject({ baseURL: "https://gateway.test/v1", apiKey: "codepuppy-platform-credential-from-request-header" })
  } finally {
    installCodePuppyInlineConfigSource(undefined)
    unpublishTestBootstrap()
  }
}, 120_000)
