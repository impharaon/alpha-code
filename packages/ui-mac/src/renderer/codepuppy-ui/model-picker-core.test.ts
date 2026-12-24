import { describe, expect, test } from "bun:test"
import type { ModelInfo as ModelV2Info } from "../../shared/engine-types"
import type { EffectiveCatalog, ProviderKeyStatus } from "../../../../ext/host/shared/codepuppy-model-types"
import { byokEngineId } from "../../../../ext/host/shared/codepuppy-model-types"
import { setLocale, t } from "../i18n"
import { PROVIDER_MARKS } from "../design-system/provider-marks"
import {
  brandIconId,
  buildModelPickerRows,
  composerModelFromRef,
  modelBrandOf,
  modelRefOf,
  pricingStatusText,
  withModelVariant,
} from "./model-picker-core"
import { projectPlatformModels } from "../../../../ext/host/main/codepuppy-live-allowlist"
import {
  effectiveCatalogFixture,
  v4Snapshot,
  V4_PRODUCER_CATALOG,
} from "../../../test-component/effective-catalog.fixture"

// `#1556`:已应用目录 = 上游 producer 快照(`#1896` 起 V4,平台段)+ 随包首启引导(BYOK 段),经生产投影装配。
const catalog = effectiveCatalogFixture()

const info = (
  providerID: string,
  id: string,
  enabled = true,
  status: ModelV2Info["status"] = "active",
): ModelV2Info => ({
  id,
  providerID,
  name: id,
  api: { id: providerID, type: "aisdk", package: "@ai-sdk/openai-compatible" },
  capabilities: { tools: true, input: ["text"], output: ["text"] },
  request: { headers: {}, body: {} },
  variants: [],
  time: { released: 0 },
  cost: [],
  status,
  enabled,
  limit: { context: 128_000, output: 8_192 },
})

const platformModels = catalog.platformModels.map((model) => info(catalog.platformProvider.id, model.id))
const keys: ProviderKeyStatus = Object.fromEntries(
  catalog.byokProviders.map((provider) => [
    provider.id,
    { configured: provider.id === "deepseek", source: provider.id === "deepseek" ? "keychain" : "none" },
  ]),
)

const rows = (over: Partial<Parameters<typeof buildModelPickerRows>[0]> = {}) =>
  buildModelPickerRows({
    catalog,
    models: [
      ...platformModels,
      // The engine lists injected BYOK models under the engine id (`<id>-byok`), not the display id.
      ...catalog.byokProviders.flatMap((provider) => provider.models.map((id) => info(byokEngineId(provider.id), id))),
    ],
    listState: "ready",
    keyStatusState: "ready",
    keyStatus: keys,
    accountState: "member",
    sessionScoped: false,
    query: "",
    ...over,
  })

describe("已应用目录 → picker 两组", () => {
  // REQ-153 #1236:徽标与引擎注入同一派生(shared/codepuppy-model-types byokModelMeta)。
  test("推理徽标:平台行按快照 display.reasoning;BYOK 行按 BYOK 目录(deepseek-v4-pro 亮、deepseek-flash 不亮)", () => {
    const actual = rows()
    const platform = actual.filter((row) => row.group === "platform")
    expect(platform.filter((row) => row.reasoning).map((row) => row.model.id)).toEqual(
      catalog.platformModels.filter((model) => model.reasoning).map((model) => model.id),
    )
    expect(platform.find((row) => row.model.id === "glm-5.3")?.reasoning).toBe(true)
    const deepseek = actual.filter((row) => row.model.providerID === byokEngineId("deepseek"))
    expect(deepseek.find((row) => row.model.id === "deepseek-v4-pro")?.reasoning).toBe(true)
    expect(deepseek.find((row) => row.model.id === "deepseek-flash")?.reasoning).toBe(false)
  })

  test("平台代理模型与供应商逐项取自目录，不发明 id", () => {
    const actual = rows()
    const platform = actual.filter((row) => row.group === "platform")
    const byok = actual.filter((row) => row.group === "byok")

    expect(platform.map((row) => row.model.id)).toEqual(catalog.platformModels.map((model) => model.id))
    expect(platform.find((row) => row.model.id === "claude-opus-5.5")?.model.variants).toEqual(["低", "中", "高"])
    expect(byok.filter((row) => row.model.providerID === byokEngineId("deepseek")).map((row) => row.model.id)).toEqual(
      catalog.byokProviders.find((provider) => provider.id === "deepseek")?.models ?? [],
    )
    expect(byok.filter((row) => row.availability === "needs-key").map((row) => row.model.providerID)).toEqual(
      catalog.byokProviders.filter((provider) => provider.id !== "deepseek").map((provider) => provider.id),
    )
  })

  test("disabled/deprecated 与需 KEY 都按真实状态禁用或引导", () => {
    const disabled = rows({
      models: platformModels.map((model) => (model.id === "claude-opus-5.5" ? { ...model, enabled: false } : model)),
    })
    expect(disabled.find((row) => row.model.id === "claude-opus-5.5")?.availability).toBe("unavailable")

    const loggedOut = rows({ accountState: "out", keyStatus: {} })
    expect(loggedOut.filter((row) => row.group === "platform")).toEqual([])
    expect(loggedOut.filter((row) => row.group === "byok").every((row) => row.availability === "needs-key")).toBe(true)
  })

  test("KEY 状态未知或失败不伪装成未配置", () => {
    const loading = rows({ keyStatusState: "loading", keyStatus: {} })
    const failed = rows({ keyStatusState: "failed", keyStatus: {} })

    expect(loading.filter((row) => row.group === "byok").every((row) => row.reason === t("codepuppy.model.keyLoading"))).toBe(true)
    expect(failed.filter((row) => row.group === "byok").every((row) => row.reason === t("codepuppy.model.keyFailed"))).toBe(true)
    expect([...loading, ...failed].some((row) => row.availability === "needs-key")).toBe(false)
  })

  test("已配置的 off-catalog provider 只从正式 list 派生真实模型行", () => {
    const custom = info("my-endpoint", "real-custom-model")
    custom.name = "Real Custom Model"
    custom.variants = [{ id: "fast", headers: {}, body: {} }]
    const actual = rows({
      keyStatus: { ...keys, "my-endpoint": { configured: true, source: "config" } },
      models: [...platformModels, custom],
    }).filter((row) => row.model.providerID === "my-endpoint")

    expect(actual).toHaveLength(1)
    expect(actual[0]?.model).toEqual({
      providerID: "my-endpoint",
      id: "real-custom-model",
      name: "Real Custom Model",
      variants: ["fast"],
    })
  })

  // REQ-226 `#1343` AC6:密钥需重填的自定义节点**保留在列表里**但不可用,并说明怎么修;`none` 仍整组消失。
  test("needs-reentry 的 off-catalog provider 行可见、不可用、带重填文案(引擎恢复中也不改成 loading);none 仍整组消失", () => {
    setLocale("zh")
    const custom = info("my-endpoint", "real-custom-model")
    const models = [...platformModels, custom]
    const keyStatus: ProviderKeyStatus = { ...keys, "my-endpoint": { configured: false, source: "needs-reentry" } }
    const reentry = rows({ keyStatus, models }).filter((row) => row.model.providerID === "my-endpoint")
    expect(reentry).toHaveLength(1)
    expect(reentry[0]?.availability).toBe("unavailable")
    // 独立字面量,不与 t() 同源:文案本身是 AC 的一部分。
    expect(reentry[0]?.reason).toBe("密钥需重填：重新添加同名服务即可覆盖")
    expect(reentry[0]?.reason).toBe(t("codepuppy.model.keyReentry"))
    const recovering = rows({ keyStatus, models, listState: "recovering" }).filter((row) => row.model.providerID === "my-endpoint")
    expect(recovering[0]?.availability).toBe("unavailable")
    expect(recovering[0]?.reason).toBe(t("codepuppy.model.keyReentry"))
    const none = rows({ keyStatus: { ...keys, "my-endpoint": { configured: false, source: "none" } }, models }).filter(
      (row) => row.model.providerID === "my-endpoint",
    )
    expect(none).toHaveLength(0)
  })

  test("contract 加载失败时平台侧 fail-closed：目录仍可辨认，但没有代理模型伪装可用", () => {
    const failed = rows({ listState: "failed", models: [] })
    const platform = failed.filter((row) => row.group === "platform")
    expect(platform.some((row) => row.availability === "available")).toBe(false)
    expect(failed.find((row) => row.model.providerID === "codepuppy")?.reason).toBe(t("codepuppy.model.listUnavailable"))
    // 未配 KEY 的 BYOK 供应商仍是「点击配置」,不被引擎故障改写成「暂不可用」。
    expect(failed.find((row) => row.model.providerID === "zhipuai")?.availability).toBe("needs-key")
  })

  test("恢复窗口保留已渲染目录行；平台行标为同步中", () => {
    const ready = rows()
    const recovering = rows({ listState: "recovering" })
    const previouslyAvailable = ready.filter((row) => row.group === "platform" && row.availability === "available")
    const recoveringAvailable = recovering.filter((row) =>
      previouslyAvailable.some((previous) => previous.key === row.key),
    )

    expect(recovering.map((row) => row.key)).toEqual(ready.map((row) => row.key))
    expect(recoveringAvailable.length).toBeGreaterThan(0)
    expect(recoveringAvailable.every((row) => row.availability === "loading")).toBe(true)
    expect(recoveringAvailable.every((row) => row.reason === t("codepuppy.model.syncing"))).toBe(true)
  })

  test("搜索无匹配时返回真实空态，而非回退到全量或假条目", () => {
    expect(rows({ query: "definitely-not-a-real-model" })).toEqual([])
  })
})

// REQ-153 #1266:BYOK 行的档位与 sidecar 注入同一派生(byokModelMeta)。
// 此前这里写死 `variants: []` —— 直连 deepseek-v4-pro / glm-5.3 亮着徽标却一档都选不到。
// REQ-237 `#1556`:徽标 / 档位 / 展示名只来自 BYOK 目录自己的逐模型元数据,不再借平台同名条目。
describe("BYOK 行的推理档位只从 BYOK 目录派生(#1266 / #1267 / `#1556`)", () => {
  test("有徽标的直连模型列出 BYOK 目录给的档位;未标推理的直连模型零档", () => {
    const actual = rows({
      keyStatus: Object.fromEntries(catalog.byokProviders.map((provider) => [provider.id, { configured: true, source: "keychain" as const }])),
    }).filter((row) => row.group === "byok")
    const own = (key: string) => {
      const [providerID, id] = key.split(":")
      return catalog.byokProviders.find((provider) => provider.id === providerID)?.modelMeta[id!]
    }
    expect(Object.keys(own("deepseek:deepseek-v4-pro")?.variants ?? {}).length).toBeGreaterThan(0) // 夹具自证:目录真有档位
    expect(Object.keys(own("zhipuai:glm-5.3-flash")?.variants ?? {}).length).toBeGreaterThan(0)
    for (const row of actual) {
      const expected = Object.keys(own(row.key)?.variants ?? {})
      expect({ key: row.key, variants: row.model.variants }).toEqual({ key: row.key, variants: expected })
      // 徽标 ⇒ 有档;无档 ⇒ 无徽标(目录里徽标与档位同一个条目给出)。
      expect({ key: row.key, badgeImpliesVariants: !row.reasoning || row.model.variants.length > 0 }).toEqual({ key: row.key, badgeImpliesVariants: true })
    }
    expect(actual.find((row) => row.key === "deepseek:deepseek-v4-pro")?.model.variants).toEqual(["低", "中", "高", "最高"])
    expect(actual.find((row) => row.key === "deepseek:deepseek-flash")?.model.variants).toEqual([])
    const flash = actual.find((row) => row.key === "zhipuai:glm-5.3-flash")!
    expect({ reasoning: flash.reasoning, name: flash.model.name, variants: flash.model.variants, providerID: flash.model.providerID }).toEqual({
      reasoning: true,
      name: "GLM-5.3-Flash",
      variants: ["低", "高", "最高"], // #1851:BYOK 目录 v4 —— 智谱直连始终思考,没有「关」档
      providerID: byokEngineId("zhipuai"),
    })
  })

  test("会话投影(composerModelFromRef)对直连 BYOK ref 给出同一份档位,不再回到「不支持」", () => {
    const projected = composerModelFromRef({ providerID: byokEngineId("deepseek"), id: "deepseek-v4-pro", variant: "最高" }, catalog)
    expect(projected.variants).toEqual(Object.keys(catalog.byokProviders.find((provider) => provider.id === "deepseek")!.modelMeta["deepseek-v4-pro"]!.variants!))
    expect(projected.variant).toBe("最高")
    expect(withModelVariant(projected, "不存在").variant).toBeUndefined()
    // 无目录(冷启动首次投影)时仍是空档,不发明。
    expect(composerModelFromRef({ providerID: byokEngineId("deepseek"), id: "deepseek-v4-pro" }, null).variants).toEqual([])
    // #1267:glm-5.3-flash 的会话投影从 BYOK 目录拿档位 —— 否则进会话后 chip 又变回「不支持」。
    expect(composerModelFromRef({ providerID: byokEngineId("zhipuai"), id: "glm-5.3-flash", variant: "高" }, catalog)).toMatchObject({
      name: "glm-5.3-flash",
      variants: ["低", "高", "最高"],
      variant: "高",
    })
  })
})

describe("Model.Ref 统一与 session 真值投影", () => {
  test("上游 session ref 覆盖 UI 旧投影，variant 与 id/providerID 不拆成两份", () => {
    const upstream = { providerID: "codepuppy", id: "claude-opus-5.5", variant: "高" }
    const projected = composerModelFromRef(upstream, catalog)
    expect(projected).toMatchObject({ ...upstream, name: "Claude Opus 5.5", variants: ["低", "中", "高"] })
    expect(modelRefOf(projected)).toEqual(upstream)
    expect(withModelVariant(projected, "低")).toMatchObject({
      id: upstream.id,
      providerID: upstream.providerID,
      variant: "低",
    })
    expect(withModelVariant(projected, "不存在").variant).toBeUndefined()
  })
})

// ── REQ-109 #595:两个独立谓词 ───────────────────────────────────────────────────────────────────
//   「BYOK 本地可选择」= 本地目录存在模型 + 本地 KEY 已配置;
//   「当前可执行」     = 引擎已恢复。
// 登录态、账户额度、平台连通、live allowlist、引擎 model.list 内容一律不得否定前者。
// 契约:docs/contracts/byok-availability.md。
describe("BYOK 可选择性脱离登录 / 平台 / 引擎清单(#595)", () => {
  const deepseekModels = catalog.byokProviders.find((provider) => provider.id === "deepseek")!.models
  const deepseekRows = (over: Partial<Parameters<typeof buildModelPickerRows>[0]> = {}) =>
    rows(over).filter((row) => row.model.providerID === byokEngineId("deepseek"))

  test("退出条件 1:未登录 + KEY 已配置 → BYOK 行可见可选,不是「正在同步」", () => {
    const actual = deepseekRows({ accountState: "out" })
    expect(actual.map((row) => row.model.id)).toEqual(deepseekModels)
    expect(actual.every((row) => row.availability === "available")).toBe(true)
    expect(actual.every((row) => row.engineIndependent === true)).toBe(true)
    expect(actual.some((row) => row.reason === t("codepuppy.model.syncing"))).toBe(false)
    expect(actual.every((row) => row.reason === undefined)).toBe(true)
  })

  test("退出条件 2:listState recovering + KEY 已配置 → 仍可选,行内状态是「引擎重启中」而非「正在同步」", () => {
    const actual = deepseekRows({ listState: "recovering" })
    expect(actual.map((row) => row.model.id)).toEqual(deepseekModels)
    expect(actual.every((row) => row.availability === "available")).toBe(true)
    expect(actual.every((row) => row.reason === t("codepuppy.model.byokEngineRestarting"))).toBe(true)
    expect(actual.some((row) => row.reason === t("codepuppy.model.syncing"))).toBe(false)
  })

  test("退出条件 3:引擎清单缺 `<id>-byok` 全部行(甚至 listState failed)→ BYOK 行仍可选", () => {
    const missing = deepseekRows({ models: platformModels })
    expect(missing.map((row) => row.model.id)).toEqual(deepseekModels)
    expect(missing.every((row) => row.availability === "available")).toBe(true)

    // 引擎明确回报 disabled / deprecated 也不再撤销可选择性 —— 引擎不是最终裁判。
    const disabled = deepseekRows({
      models: [
        ...platformModels,
        ...deepseekModels.map((id) => info(byokEngineId("deepseek"), id, false, "deprecated")),
      ],
    })
    expect(disabled.every((row) => row.availability === "available")).toBe(true)

    const failed = deepseekRows({ listState: "failed", models: [] })
    expect(failed.map((row) => row.model.id)).toEqual(deepseekModels)
    expect(failed.every((row) => row.availability === "available")).toBe(true)
  })

  test("封闭输入集:平台/账户/引擎的任何状态组合都不改变 BYOK 行(只有本地 KEY 与本地目录说话)", () => {
    const baseline = deepseekRows()
    const shape = (list: ReturnType<typeof deepseekRows>) =>
      list.map((row) => `${row.key}|${row.model.providerID}|${row.availability}`)
    const accountStates = ["member", "balance", "empty", "out", "loading", "recovering", "failed"] as const
    for (const accountState of accountStates)
      expect(shape(deepseekRows({ accountState }))).toEqual(shape(baseline))
    // 平台段被 live 清单收窄到空(平台不可达 / edition 收窄)也不动 BYOK 段。
    expect(
      shape(deepseekRows({ catalog: { ...catalog, platformModels: [] }, models: [] })),
    ).toEqual(shape(baseline))

    // 反面:未配 KEY 仍然是 needs-key(主权不等于伪装已配 KEY)。
    const unkeyed = rows({ keyStatus: {} }).filter((row) => row.group === "byok")
    expect(unkeyed.every((row) => row.availability === "needs-key")).toBe(true)
    expect(unkeyed.some((row) => row.engineIndependent)).toBe(false)
  })

  test("#595 Minor:session 与 home 的恢复中文案分开 —— session 不得说「可先选择」", () => {
    const home = deepseekRows({ listState: "recovering" })
    const session = deepseekRows({ listState: "recovering", sessionScoped: true })
    expect(home.every((row) => row.reason === t("codepuppy.model.byokEngineRestarting"))).toBe(true)
    expect(session.every((row) => row.reason === t("codepuppy.model.byokEngineRestartingSession"))).toBe(true)
    expect(session.some((row) => row.reason === t("codepuppy.model.byokEngineRestarting"))).toBe(false)
    // 可选择性本身与模式无关(谓词 1 是行的属性,不是模式的属性)。
    expect(session.every((row) => row.availability === "available")).toBe(true)
    // 引擎 ready 时两种模式都不带恢复中文案。
    expect(deepseekRows({ sessionScoped: true }).every((row) => row.reason === undefined)).toBe(true)
  })

  test("engineIndependent 只标本地 BYOK 目录行:平台行与自定义节点行都不带", () => {
    const custom = info("my-endpoint", "real-custom-model")
    const actual = rows({
      keyStatus: { ...keys, "my-endpoint": { configured: true, source: "config" } },
      models: [...platformModels, custom],
    })
    expect(actual.filter((row) => row.engineIndependent).map((row) => row.model.providerID)).toEqual(
      deepseekModels.map(() => byokEngineId("deepseek")),
    )
    expect(actual.find((row) => row.model.providerID === "my-endpoint")?.engineIndependent).toBeUndefined()
    expect(actual.find((row) => row.group === "platform")?.engineIndependent).toBeUndefined()
  })
})

// ── REQ-127 #679:计价倍数是平台的,选择器只呈现,不发明 ─────────────────────────────────────
// 删掉的是本地那套写死档位(标准/高级/旗舰 → ×1/×3/×8)。它同时错两次:①对已收录的模型给的是
// 一个与真实倍数无关的数;②对平台刚上线、本地还没收录的模型一律合成最便宜的一档。真实差距是
// claude-fable 的 输入 71.4× / 输出 178.6×(当时的 claude-fable-5),而它当时显示「标准 ×1」;现役清单里同一行是 claude-fable-5.2,倍数取自 producer fixture。
describe("#679 平台计价二态:要么两个真倍数,要么明说不可用", () => {
  /** 带远端 pair 的目录:一个本地收录的模型 + 一个本地快照根本没听说过的模型。 */
  const priced = {
    ...catalog,
    pricingBasisModelId: "deepseek-v4-flash",
    platformModels: [
      ...catalog.platformModels,
      { id: "future-model-9", name: "future-model-9", pricing: { input: 2.5, output: 7.5 } },
      { id: "unit-model", name: "Unit", pricing: { input: 1, output: 1 } },
    ],
  } as EffectiveCatalog
  const pricedRows = (over: Partial<Parameters<typeof buildModelPickerRows>[0]> = {}) =>
    rows({
      catalog: priced,
      models: [
        ...priced.platformModels.map((model) => info(priced.platformProvider.id, model.id)),
        ...priced.byokProviders.flatMap((provider) => provider.models.map((id) => info(byokEngineId(provider.id), id))),
      ],
      ...over,
    })
  const rowOf = (id: string, over: Partial<Parameters<typeof buildModelPickerRows>[0]> = {}) =>
    pricedRows(over).find((row) => row.group === "platform" && row.model.id === id)!

  test("平台行原样带上双倍数,且行上不留任何本地档位字段", () => {
    const fable = rowOf("claude-fable-5.2")
    expect(fable.pricing).toEqual({ input: 26.7, output: 33.3 })
    // 本地快照没收录的线上模型:pair 照样是平台原值,**不合成、不 1×**。
    expect(rowOf("future-model-9").pricing).toEqual({ input: 2.5, output: 7.5 })
    // 结构级:行上不能再冒出任何档位轴 —— 有的话下一次就会有人拿它算价。
    for (const row of pricedRows().filter((entry) => entry.group === "platform"))
      expect(Object.keys(row)).not.toContain("tier")
    for (const row of pricedRows().filter((entry) => entry.group === "platform"))
      expect(Object.keys(row)).not.toContain("mult")
  })

  test("文案是两个倍数、两种语言都是,而且 1 渲染成 1.0(不折叠、不省略)", () => {
    const fable = rowOf("claude-fable-5.2")
    const unit = rowOf("unit-model")
    try {
      setLocale("zh")
      expect(pricingStatusText(fable)).toBe("输入 26.7× · 输出 33.3×")
      // 折叠成单一 scalar 对至少一侧必然错 —— 两个数必须都在。
      expect(pricingStatusText(fable)).toContain("33.3")
      expect(pricingStatusText(unit)).toBe("输入 1.0× · 输出 1.0×")
      setLocale("en")
      expect(pricingStatusText(fable)).toBe("In 26.7× · Out 33.3×")
      expect(pricingStatusText(unit)).toBe("In 1.0× · Out 1.0×")
    } finally {
      setLocale("zh")
    }
  })

  test("平台行的计价文案只有两个合法取值,没有第三种(白名单,不是「不含 × 与档位词」)", () => {
    // 黑名单挡不住新成员:R1 审计用 `1x`(拉丁字母 x)证明过,一个伪造倍率能同时躲开
    // 「含 ×」与「含档位词」两条。所以这里锁的是**取值本身** —— 平台行的计价文案要么逐字符
    // 等于那一对倍数、要么逐字符等于不可用文案,别的一律不合法。
    const allowed = (row: (typeof mixed)[number]) =>
      row.pricing
        ? t("codepuppy.model.pricingPair", {
            input: row.pricing.input.toFixed(1),
            output: row.pricing.output.toFixed(1),
          })
        : t("codepuppy.model.pricingUnavailable")
    // 无 pair 的行与有 pair 的行一起过同一条判据。`#1556` 起目录本身不再产出无 pair 的平台行(没有快照 ⇒ 平台段为空),
    // 这里把 pair 摘掉造一份,守住 pricingStatusText 对这一态的文案。
    const unpriced = { ...catalog, platformModels: catalog.platformModels.map(({ pricing: _pricing, ...model }) => model) } as EffectiveCatalog
    const mixed = [...rows({ catalog: unpriced }), ...pricedRows()].filter((row) => row.group === "platform")
    expect(mixed.length).toBeGreaterThan(0)
    try {
      for (const locale of ["zh", "en"] as const) {
        setLocale(locale)
        for (const row of mixed) expect(pricingStatusText(row), `${locale} ${row.model.id}`).toBe(allowed(row))
      }
    } finally {
      setLocale("zh")
    }
    // 前提自检:两种形态都真的出现在样本里,否则上面那圈可能只验了其中一种。
    expect(mixed.some((row) => !row.pricing)).toBe(true)
    expect(mixed.some((row) => row.pricing)).toBe(true)
  })

  test("BYOK 与自定义节点没有代理计价,两态一个都不给(给「不可用」也是在暗示它们参与代理计价)", () => {
    const custom = info("my-endpoint", "real-custom-model")
    const all = pricedRows({
      keyStatus: { ...keys, "my-endpoint": { configured: true, source: "config" } },
      models: [
        ...priced.platformModels.map((model) => info(priced.platformProvider.id, model.id)),
        ...priced.byokProviders.flatMap((provider) => provider.models.map((id) => info(byokEngineId(provider.id), id))),
        custom,
      ],
    })
    const nonPlatform = all.filter((row) => row.group !== "platform")
    expect(nonPlatform.length).toBeGreaterThan(0)
    for (const row of nonPlatform) expect(pricingStatusText(row)).toBeNull()
    // 反面:平台组一行都不许是 null —— 两态之一必须给得出来。
    for (const row of all.filter((entry) => entry.group === "platform")) expect(pricingStatusText(row)).not.toBeNull()
  })

  test("平台行带 operational reason 时,计价二态仍然给得出来(二态不被运行态遮住)", () => {
    // needs-credit / loading / unavailable 的平台行都**有** reason。旧实现是 `reason ?? 档位`,
    // 于是这些行两态都不显示。计价与运行态是两件独立的事,这里逐状态钉死。
    const states = ["empty", "loading", "recovering", "failed"] as const
    for (const accountState of states) {
      const platform = pricedRows({ accountState }).filter((row) => row.group === "platform")
      expect(platform.length, accountState).toBeGreaterThan(0)
      for (const row of platform) {
        expect(row.reason, `${accountState} ${row.model.id}`).toBeTruthy()
        expect(pricingStatusText(row), `${accountState} ${row.model.id}`).not.toBeNull()
      }
      expect(pricingStatusText(platform.find((row) => row.model.id === "claude-fable-5.2")!)).toContain("33.3")
    }
    // 引擎侧的失败态同理。
    for (const listState of ["loading", "recovering", "failed"] as const) {
      const platform = pricedRows({ listState, models: [] }).filter((row) => row.group === "platform")
      for (const row of platform) {
        expect(row.reason, `${listState} ${row.model.id}`).toBeTruthy()
        expect(pricingStatusText(row), `${listState} ${row.model.id}`).not.toBeNull()
      }
    }
  })
})

// alpha-code#1558(方案 req236 §2.6 / I7):行首图标按模型真实品牌出图。
describe("品牌图标:品牌从目录来,经固定映射落到现有图标集(#1558)", () => {
  test("AC1 平台行品牌取已应用快照的 display.brand,不取路由腿 provider:经 openrouter 路由的 qwen 行仍是 qwen", () => {
    // `#1896`:V4 producer 里已经没有经 OpenRouter 路由的行(qwen4-max 的 provider 现在是 qwen),于是「品牌 ≠ 路由腿」
    // 这条前提要在快照里造出来:把这一行的路由腿改成 openrouter(快照本来就写这个字段),判据不变。
    const base = v4Snapshot()
    const routed = { ...base, models: base.models.map((model) => (model.id === "qwen4-max" ? { ...model, provider: "openrouter" } : model)) }
    expect(routed.models.find((model) => model.id === "qwen4-max")!.provider).toBe("openrouter")
    const open = { ...catalog, platformModels: projectPlatformModels(routed) }
    const platform = buildModelPickerRows({
      catalog: open,
      models: open.platformModels.map((model) => info(catalog.platformProvider.id, model.id)),
      listState: "ready",
      keyStatusState: "ready",
      keyStatus: keys,
      accountState: "member",
      sessionScoped: false,
      query: "",
    }).filter((row) => row.group === "platform")
    expect(platform.map((row) => [row.model.id, row.brand])).toEqual(
      V4_PRODUCER_CATALOG.data.map((row) => [row.id, row.display.brand]),
    )
    const qwen = platform.find((row) => row.model.id === "qwen4-max")!
    expect(qwen.brand).toBe("qwen")
    expect(brandIconId(qwen.brand)).toBe("alibaba")
    expect(brandIconId(platform.find((row) => row.model.id === "claude-opus-5.5")!.brand)).toBe("anthropic")
  })

  test("AC2 BYOK 行品牌取 BYOK 目录 provider 的 brand(可选行、需 KEY 行、KEY 状态未知行同源)", () => {
    const brandOf = (providerID: string) => catalog.byokProviders.find((provider) => provider.id === providerID)!.brand
    expect(brandOf("zhipuai")).toBe("zhipu") // 目录 brand 与 provider id 不同名,防止退化成拿 id 当品牌
    const byok = rows().filter((row) => row.group === "byok")
    for (const row of byok) {
      const providerID = row.availability === "needs-key" ? row.model.providerID : row.model.providerID.replace(/-byok$/, "")
      expect(row.brand, row.key).toBe(brandOf(providerID))
    }
    expect(byok.find((row) => row.model.providerID === "zhipuai")?.brand).toBe("zhipu")
    expect(brandIconId(byok.find((row) => row.model.providerID === "zhipuai")?.brand)).toBe("zhipuai")
    expect(rows({ keyStatusState: "loading", keyStatus: {} }).find((row) => row.key === "moonshot:key-status")?.brand).toBe(
      brandOf("moonshot"),
    )
  })

  test("AC2 自定义节点不按名字猜品牌:名字里带 qwen / deepseek 也只给中性图形", () => {
    const custom = info("office-gateway", "qwen2.5-72b-instruct")
    const named = info("deepseek-proxy", "deepseek-chat")
    const actual = rows({
      keyStatus: {
        ...keys,
        "office-gateway": { configured: true, source: "config" },
        "deepseek-proxy": { configured: true, source: "config" },
      },
      models: [...platformModels, custom, named],
    }).filter((row) => row.model.providerID === "office-gateway" || row.model.providerID === "deepseek-proxy")
    expect(actual).toHaveLength(2)
    for (const row of actual) {
      expect(row.brand, row.key).toBeUndefined()
      expect(brandIconId(row.brand), row.key).toBe("synthetic")
    }
  })

  test("AC3 品牌 → 图标是固定八项映射,全部落在自有图标集 PROVIDER_MARKS 里;表外品牌回落通用图形", () => {
    const table = {
      anthropic: "anthropic",
      openai: "openai",
      deepseek: "deepseek",
      zhipu: "zhipuai",
      qwen: "alibaba",
      moonshot: "moonshotai",
      minimax: "minimax",
      google: "google",
    }
    for (const [brand, icon] of Object.entries(table)) {
      expect(brandIconId(brand), brand).toBe(icon)
      expect(Object.keys(PROVIDER_MARKS), icon).toContain(icon) // 映射的每一项都有图形
    }
    expect(Object.keys(PROVIDER_MARKS)).toContain("synthetic")
    for (const outside of ["some-new-vendor", "openrouter", "zhipuai", "alibaba", "constructor", "", undefined]) {
      expect(brandIconId(outside), String(outside)).toBe("synthetic")
    }
  })

  // 厂商是开放字符串。picker 实际渲染的投影(projectPlatformModels → buildModelPickerRows)
  // 对含 `google` 与表外新厂商的目录,行品牌原样保留,图标分别是 Google 的与通用的。
  test("含 google 与表外新厂商的平台目录:行品牌原样保留,google 出 Google 图标、新厂商出通用图形", () => {
    const base = v4Snapshot()
    const models = base.models.map((model, index) => ({
      ...model,
      display: { ...model.display, brand: index === 0 ? "google" : index === 1 ? "some-new-vendor" : model.display.brand },
    }))
    const platformModels = projectPlatformModels({ ...base, models })
    const open = { ...catalog, platformModels }
    const actual = buildModelPickerRows({
      catalog: open,
      models: platformModels.map((model) => info(catalog.platformProvider.id, model.id)),
      listState: "ready",
      keyStatusState: "ready",
      keyStatus: keys,
      accountState: "member",
      sessionScoped: false,
      query: "",
    }).filter((row) => row.group === "platform")
    expect(actual.map((row) => row.brand).slice(0, 2)).toEqual(["google", "some-new-vendor"])
    expect(brandIconId(actual[0]!.brand)).toBe("google")
    expect(brandIconId(actual[1]!.brand)).toBe("synthetic")
    expect(modelBrandOf({ providerID: catalog.platformProvider.id, id: platformModels[0]!.id }, open)).toBe("google")
  })

  test("AC4 模型按钮的品牌与行同源:平台 / 直连 BYOK 取目录品牌,自定义节点 / 未选 / 目录未到为中性", () => {
    expect(modelBrandOf({ providerID: catalog.platformProvider.id, id: "qwen4-max" }, catalog)).toBe("qwen")
    expect(modelBrandOf({ providerID: byokEngineId("zhipuai"), id: "glm-5.3" }, catalog)).toBe("zhipu")
    expect(modelBrandOf({ providerID: "office-gateway", id: "qwen2.5-72b-instruct" }, catalog)).toBeUndefined()
    expect(modelBrandOf({ providerID: "zhipuai", id: "glm-5.3" }, catalog)).toBeUndefined()
    expect(modelBrandOf(null, catalog)).toBeUndefined()
    expect(modelBrandOf({ providerID: catalog.platformProvider.id, id: "qwen4-max" }, null)).toBeUndefined()
  })
})

test("free users with zero wallet balance can use platform models; errors and debt cannot", async () => {
  const { accountSummaryUsable } = await import("./model-picker-core")
  expect(accountSummaryUsable({ plan: { status: "none" }, balanceFen: 0 })).toBe(true)
  expect(accountSummaryUsable({ plan: { status: "none" } })).toBe(true)
  expect(accountSummaryUsable({ balanceFen: -1 })).toBe(false)
  expect(accountSummaryUsable({ plan: { status: "active" }, balanceFen: -1 })).toBe(true)
  expect(accountSummaryUsable({ error: "network" })).toBe(false)
})
