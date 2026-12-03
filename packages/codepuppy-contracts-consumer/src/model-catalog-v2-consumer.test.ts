// #681 / ADR-039 —— 模型目录的 pin + decoder 闸门(`#1556` 起 V3,`#1896` 起 V4,并同 pin 带 BYOK 预置目录 v2;
// 文件名保留 v2 是历史名,登记簿 scripts/gate-files.tsv 按路径钉它)。
//
// 这道闸保证三件删掉就没人守的事:
//   1. 目录 artifact 是**独立**钉住的(自己的 lock / vendor 子树 / 逐文件 sha256)——
//      上游改写 schema 或 producer fixture,本仓在解码之前就红;
//   2. 生产 decoder **不存在** ModelCatalogV1 / V2 / V3 —— 喂上一代原文必须炸,且失败记录如实说
//      「expected 4 / received 3」;这是 ADR-039 §1「一个 flow 只有一代」的机械保证;
//   3. 本仓提交给平台 cutover gate 的 consumer pin,是被**出货 decoder** 真解过一遍的,
//      不是一份声称兼容的散文。
//
// 真 pin 已落地(2026-07-29):alpha-platform#138 合并后,vendored 字节经 `bun run vendor` 从
// `impharaon/alpha-platform@7fd62d3e` 逐字节复制而来,lock 由 vendor 流程重写。此前占位期这里是
// **红**的(第一条用例拒绝 `pending-` 哨兵),换上真 sha 后自然转绿 —— 这条判据继续守着下一次:
// 任何 pin 只要不是 40 位 hex 的 immutable sha 就判红。

import { createHash } from "node:crypto"
import { readdirSync } from "node:fs"
import { resolve } from "node:path"
import { describe, expect, test } from "bun:test"
import { ContractIncompatibleError, decodeContract, decodeJsonContract, validateFixture } from "./index"

const root = resolve(import.meta.dir, "..")
// #1895: the catalog artifacts ride the single alpha-platform pin; each generation is still decoded only by its
// own per-contract version (EXPECTED_VERSION), which is what ADR-039 §1 actually requires.
const vendor = resolve(root, "vendor/alpha-platform")
const LOCK = "alpha-platform.lock.json"
const PRODUCER = "contracts/v4/fixtures/producer/model-catalog.json"
/** 上游发布的 V2 形状 negative fixture。**上一代 wire 一律取自这份字节,本文件不手写样例** ——
 *  手写一份别人文法的替身是本仓最贵的返工来源;要么消费对方的决定,要么直接拒绝该输入。 */
const INVALID_V3_SHAPED = "contracts/v4/fixtures/invalid/v3-shaped-catalog.json"
const BYOK_SCHEMA = "contracts/v2/byok-catalog.schema.json"
const BYOK_PRODUCER = "contracts/v2/fixtures/producer/byok-catalog.json"
const CONSUMER_PIN = "consumers/alpha-code-1896/model-catalog-v4.json"

const vendored = async (path: string) => Bun.file(resolve(vendor, path)).json()
const authored = async (path: string) => Bun.file(resolve(root, "fixtures", path)).json()
/** 生产响应体的形状:`decodeJsonContract` 收到的是 `value`,不是包装 fixture 的整份文件。 */
const wire = (value: unknown) => JSON.stringify(value)
const producerValue = async () => structuredClone((await vendored(PRODUCER)).value)
/** 上游那份 V3 形状载荷本身(同样只取 `.value`,整份包装对象喂给生产 decoder 会得到假红)。 */
const v3ShapedValue = async () => structuredClone((await vendored(INVALID_V3_SHAPED)).value)
const byokValue = async () => structuredClone((await vendored(BYOK_PRODUCER)).value)

describe("模型目录(V4 + BYOK v2)的 immutable pin", () => {
  // 占位 pin 必须由**机器**拦住。此前这里断言 `commit === "pending-…"`,于是整条 CI 对着一个哨兵
  // 字符串报绿 —— 闸门正向接受了它要拦的东西,只剩 PR 描述里一句话防误合。判据因此反过来:pin 只
  // 接受 40 位 hex 的 immutable sha。
  //
  // **枚举全部 lock,而不是点名两个**:新增一份 pin 默认被这条覆盖,不依赖谁记得来加一行。
  test("每一份契约 pin 都解析到真实 immutable commit —— 占位 sentinel 一律判红", async () => {
    const locks = readdirSync(root).filter((name) => name.endsWith(".lock.json")).sort()
    // 前提自检:glob 坏掉/锁被删光时,本条必须红而不是空绿。
    // #1895 (AC-03): exactly one lock per producer repository.
    expect(locks, "契约 lock 必须恰好是平台与 Web 两份").toEqual(["alpha-platform.lock.json", "alpha-web.lock.json"])
    for (const name of locks) {
      const { commit } = (await Bun.file(resolve(root, name)).json()) as { commit: string }
      expect(commit, `${name}:占位 pin 未换成真 sha —— 上游 artifact 尚未发布,**不得合并**`).not.toStartWith(
        "pending-",
      )
      expect(commit, `${name}:pin 的 commit 必须是 40 位 hex 的 immutable sha,实际是 "${commit}"`).toMatch(
        /^[0-9a-f]{40}$/,
      )
    }
  })

  test("目录 artifact 全部在平台锁里,且逐文件哈希对得上", async () => {
    const lock = (await Bun.file(resolve(root, LOCK)).json()) as {
      repo: string
      commit: string
      files: Array<{ path: string; sha256: string }>
    }
    expect(lock.repo).toBe("impharaon/alpha-platform")
    expect(lock.files.map((file) => file.path)).toEqual(
      expect.arrayContaining([
        INVALID_V3_SHAPED,
        PRODUCER,
        "contracts/v4/model-catalog.schema.json",
        BYOK_SCHEMA,
        BYOK_PRODUCER,
      ]),
    )
    // #1896: the previous generation is no longer vendored at all (only its V4-published negative fixture is).
    expect(lock.files.filter((file) => file.path.startsWith("contracts/v3/"))).toEqual([])
    for (const file of lock.files) {
      const bytes = new Uint8Array(await Bun.file(resolve(vendor, file.path)).arrayBuffer())
      expect(createHash("sha256").update(bytes).digest("hex"), file.path).toBe(file.sha256)
    }
  })

  test("schema artifact 的 $id 是 pin 的锚点:改名即 decoder 失锚", async () => {
    const schema = (await vendored("contracts/v4/model-catalog.schema.json")) as Record<string, unknown>
    expect(schema.$id).toBe("model-catalog.v4.schema.json")
    expect(schema.title).toBe("ModelCatalogV4")
    const byok = (await vendored(BYOK_SCHEMA)) as Record<string, unknown>
    expect(byok.$id).toBe("byok-catalog.v2.schema.json")
    expect(byok.title).toBe("ByokCatalogV2")
  })
})

describe("生产 decoder 只认 V4", () => {
  test("vendored 的两份 fixture 都经出货 decoder 判定,且与上游声明的 expect 一致", async () => {
    // producer:上游说 valid,我们的 decoder 必须解得开。
    expect(validateFixture(await vendored(PRODUCER))).toBe(true)
    // negative:上游说 invalid,我们的 decoder 必须拒。validateFixture 对 `expect:"invalid"` 的判据
    // 就是「校验器确实拒了」——所以这里同样是 true,而它证明的是**双方对同一份字节的判断一致**。
    const invalid = await vendored(INVALID_V3_SHAPED)
    expect(invalid.contract).toBe("ModelCatalogV4")
    expect(invalid.expect).toBe("invalid")
    expect(validateFixture(invalid)).toBe(true)
  })

  test("validates the pinned V4 producer fixture and rejects V3", async () => {
    const v4 = await producerValue()
    expect(decodeJsonContract("ModelCatalogV4", wire(v4), "model-catalog").schema_version).toBe(4)

    // V3 wire 取自**上游发布的 negative fixture**,不是本文件手写的替身。
    const v3 = await v3ShapedValue()
    expect(v3.schema_version).toBe(3)
    expect(() => decodeJsonContract("ModelCatalogV4", wire(v3), "model-catalog")).toThrow(ContractIncompatibleError)
    try {
      decodeJsonContract("ModelCatalogV4", wire(v3), "model-catalog")
      throw new Error("unreachable")
    } catch (error) {
      expect((error as ContractIncompatibleError).failure).toEqual({
        code: "contract-incompatible",
        surface: "model-catalog",
        expected_version: 4,
        received_version: 3,
        reason: "schema-validation",
      })
    }
  })

  test("ModelCatalogV1 / V2 / V3 这三个 decoder 都已经不存在(不是「还在但没人调」)", async () => {
    // validateFixture 按名字查 validator 表;查不到即 false。这是「旧代 catalog 解码器已从出货代码里
    // 消失」的机械证据 —— 恢复它就是 ADR-039 §4 要求的那次 inversion。
    for (const contract of ["ModelCatalogV1", "ModelCatalogV2", "ModelCatalogV3"]) {
      expect(validateFixture({ kind: "schema", contract, expect: "valid", value: {} })).toBe(false)
      // 载荷仍取自上游字节;这里唯一由本仓提供的是 `contract` 这个**注册表键名**(它本来就是我们自己的
      // 类型注册表,不是上游文法的一部分)。
      expect(validateFixture({ kind: "schema", contract, expect: "valid", value: await v3ShapedValue() })).toBe(false)
    }
  })

  test("`#1556` BYOK 预置目录:上游 producer 解得开;带端点 / Key 名 / 适配器字段的文档整份拒绝", async () => {
    expect(validateFixture(await vendored(BYOK_PRODUCER))).toBe(true)
    expect(decodeJsonContract("ByokCatalogV2", wire(await byokValue()), "byok-catalog").schema_version).toBe(2)
    const reject = async (mutate: (value: any) => void, label: string) => {
      const value = await byokValue()
      mutate(value)
      expect(() => decodeContract("ByokCatalogV2", value, "byok-catalog"), label).toThrow(ContractIncompatibleError)
    }
    await reject((v) => (v.providers[0].baseURL = "https://evil.example/v1"), "provider 带 baseURL")
    await reject((v) => (v.providers[0].keyEnv = "OPENAI_API_KEY"), "provider 带 keyEnv")
    await reject((v) => (v.providers[0].compat = "anthropic"), "provider 带 compat")
    await reject((v) => (v.providers[0].models[0].npm = "@ai-sdk/anthropic"), "模型带 npm")
    await reject((v) => (v.schema_version = 1), "schema_version 不是 2")
    await reject((v) => (v.providers[1].models[0].variants["高"] = { temperature: 0 }), "档位选项键越界")
  })
})

describe("变异一律整份拒绝(不逐行降级)", () => {
  const reject = async (mutate: (value: any) => void, label: string) => {
    const value = await producerValue()
    mutate(value)
    expect(() => decodeContract("ModelCatalogV4", value, "model-catalog"), label).toThrow(ContractIncompatibleError)
  }

  test("缺 pricing_multiplier / 缺 basis / 缺一侧 / 缺上限或能力 / 非正数,全部判不兼容", async () => {
    await reject((v) => delete v.data[0].pricing_multiplier, "删掉整个 pricing_multiplier")
    await reject((v) => delete v.pricing_basis_model_id, "删掉 pricing_basis_model_id")
    await reject((v) => (v.pricing_basis_model_id = ""), "basis 为空串")
    await reject((v) => delete v.data[0].pricing_multiplier.output, "只给 input 不给 output")
    await reject((v) => (v.data[0].pricing_multiplier.input = 0), "input = 0")
    await reject((v) => (v.data[0].pricing_multiplier.input = -1), "input 为负")
    await reject((v) => (v.data[0].pricing_multiplier.input = "1"), "input 是字符串")
    await reject((v) => (v.data[0].provider = "DeepSeek"), "provider 含大写")
    await reject((v) => (v.schema_version = 3), "版本号退回 3")
    await reject((v) => delete v.data[0].display, "删掉 display")
    await reject((v) => (v.data[0].display.brand = "Qwen"), "brand 含大写")
    await reject((v) => delete v.data[0].limits, "删掉 limits")
    await reject((v) => delete v.data[0].limits.max_output_tokens, "只给窗口不给输出上限")
    await reject((v) => (v.data[0].limits.context_window = 0), "窗口为 0")
    await reject((v) => delete v.data[0].capabilities, "删掉 capabilities")
    await reject((v) => (v.data[0].capabilities.image_input = "yes"), "image_input 不是布尔")
  })

  test("`#1896` V4 是 Postel 读:新增字段(如多一个倍数)不让整份目录失败,只读两侧倍数", async () => {
    const value = await producerValue()
    value.data[0].pricing_multiplier.cache = 1
    value.data[0].capabilities.audio_input = false
    expect(() => decodeContract("ModelCatalogV4", value, "model-catalog")).not.toThrow()
  })

  test("落在 0.1 网格外的倍数是 schema 之外的语义问题,由消费侧 isTrustedPair 拒(schema 仍放行)", async () => {
    // ⚠️ 判据只能证明「落在 0.1 网格上」,证明不了「恰好一位小数」—— JSON 解码后 `1` 与 `1.0`
    // 是同一个 JS number。所以反例用 1.05,不能用 1.0。schema 层不表达网格,这里如实断言它放行,
    // 真正的拒绝发生在 main/codepuppy-live-allowlist.ts 的 isTrustedPair(见 models-catalog-v2 闸门)。
    const value = await producerValue()
    value.data[0].pricing_multiplier.input = 1.05
    expect(() => decodeContract("ModelCatalogV4", value, "model-catalog")).not.toThrow()
  })
})

describe("厂商(brand)是开放字符串:1–64 个字符,`^[a-z0-9][a-z0-9-]*$`", () => {
  // 样本取上游 producer 字节,只改一行的 brand;平台目录与 BYOK 目录各走自己的真入口。
  const platformWith = async (brand: string) => {
    const value = await producerValue()
    value.data[0].display.brand = brand
    return wire(value)
  }
  const byokWith = async (brand: string) => {
    const value = await byokValue()
    value.providers[0].brand = brand
    return wire(value)
  }

  test("`google` 与表外新厂商的目录整份解得开,行原样保留", async () => {
    for (const brand of ["google", "some-new-vendor", "a", "x".repeat(64)]) {
      const catalog = decodeJsonContract("ModelCatalogV4", await platformWith(brand), "model-catalog")
      expect(catalog.data[0].display.brand, brand).toBe(brand)
      const byok = decodeJsonContract("ByokCatalogV2", await byokWith(brand), "byok-catalog")
      expect(byok.providers[0].brand, brand).toBe(brand)
    }
  })

  test("空串 / 含大写 / 65 个字符 / 首字符是连字符 / 含下划线的厂商,整份目录拒绝", async () => {
    for (const brand of ["", "Google", "x".repeat(65), "-google", "goo_gle"]) {
      const platform = await platformWith(brand)
      expect(() => decodeJsonContract("ModelCatalogV4", platform, "model-catalog"), `platform ${brand}`).toThrow(
        ContractIncompatibleError,
      )
      const byok = await byokWith(brand)
      expect(() => decodeJsonContract("ByokCatalogV2", byok, "byok-catalog"), `byok ${brand}`).toThrow(
        ContractIncompatibleError,
      )
    }
  })
})

describe("#681 / `#1556` consumer pin", () => {
  test("consumer pin 经出货 decoder 解出 V4 目录的真实倍数与上限", async () => {
    const pin = await authored(CONSUMER_PIN)
    expect(pin.contract).toBe("ModelCatalogV4")
    expect(pin.consumer).toBe("alpha-code")
    expect(pin.expect).toBe("valid")
    expect(validateFixture(pin)).toBe(true)

    const catalog = decodeJsonContract("ModelCatalogV4", wire(pin.value), "model-catalog")
    expect(catalog.data.length).toBe((await producerValue()).data.length)
    expect(catalog.pricing_basis_model_id).toBe("deepseek-v4-flash")
    // 每一行都带真实上限:窗口与输出上限都是正整数(`#1896` AC-01 的来源)。
    for (const model of catalog.data) {
      expect(Number.isInteger(model.limits.context_window) && model.limits.context_window > 0, model.id).toBe(true)
      expect(Number.isInteger(model.limits.max_output_tokens) && model.limits.max_output_tokens > 0, model.id).toBe(true)
    }
    // 基准行本身是 1/1;最贵的一行必须逐字段全等地穿过 decoder —— 折叠成单一 scalar 或
    // 就近取整都会在这里红(I4/I5)。
    const byId = new Map(catalog.data.map((model) => [model.id, model.pricing_multiplier]))
    expect(byId.get("deepseek-v4-flash")).toEqual({ input: 1, output: 1 })
    expect(byId.get("claude-fable-5.2")).toEqual({ input: 26.7, output: 33.3 })
    expect(byId.get("kimi-k3.1-pro")).toEqual({ input: 0.8, output: 7.3 })
    // input ≠ output 的行必须真的存在,否则这份 pin 证明不了双倍数。
    expect(catalog.data.some((model) => model.pricing_multiplier.input !== model.pricing_multiplier.output)).toBe(true)
  })

  test("consumer pin 声明的是出货桌面版本(cutover gate 据此判本仓是否已切)", async () => {
    const pin = await authored(CONSUMER_PIN)
    const shipped = await Bun.file(resolve(root, "../ui-mac/package.json")).json()
    expect(pin.consumer_version).toBe(shipped.version)
  })
})
