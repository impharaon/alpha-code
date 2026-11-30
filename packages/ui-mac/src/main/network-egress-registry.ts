// REQ-137 (`#1336`) —— 授权目的地注册表:**静态半场**(应用自己总会去连的那些地址)。
//
// 引擎 sidecar 那棵进程树的出网只有一条路:loopback 上的策略代理(network-egress-proxy.ts)。代理对每一条
// CONNECT 只问一个问题 ——「这个 `host:port` 授权了吗」—— 没授权就 403 并留下结构化记录。
//
// ── 授权有两个半场,合起来才是权威(`#1379` 起)────────────────────────────────────────
//   **静态半场 = shared/data/egress-static.v1.json**。随 bundle 内联、整份校验并冻结,每行保留出处。
//   本模块只持有准入与精确匹配判据,不另写一张地址表。
//   **动态半场 = network-egress-derived.ts**。BYOK 直连的目的地由**用户配置了谁**决定,没有静态值可登记
//   (见下方「刻意不在表里的」)。它不是第二张手写清单,而是从**引擎真正会去连的那个值**
//   (有效配置里 `provider.<id>.options.baseURL`,回退 `api`)派生出来的,每次 fork 前整份替换。
//   代理问的是两者的并集(`isEgressAuthorizedForSidecar`);本文件的 `isEgressAuthorized` 只答静态半场。
// 这是 `#1073` AC2 的形状:单一权威 + 咽喉点 —— 权威从「一张表」变成「一张表 + 一条派生规则」,
// 但仍然只有一处回答「这个目的地授权了吗」,而且两个半场用的是同一套匹配语义与同一个 host 形状判据。
//
// ── 行的来源 ────────────────────────────────────────────────────────────────────────
// 初值照勘破 `docs/architecture/2026-08-25-network-egress-seam.md` §2.2 那份清单(类别 × 出处),逐条
// 对着**今天树上的代码坐标**复核过再抄(全称命题跑一遍再写,不照散文立闸):
//   · §2.2 写 `models.dev:443`(引 models-dev.ts:154);今天 `packages/core/src/models-dev.ts:160` 的默认源是
//     `https://models.opencode.ai`(`OPENCODE_MODELS_URL` 可覆写)—— 登记的是代码里那个,不是散文里那个。
//   · Platform endpoints are registered dynamically from the generation route selection in server.ts.
//   · LSP 自动下载那一行 §2.2 说的出处是「packages/opencode/src/lsp/*.ts 静态枚举」;今天枚举出五个 host
//     (多了 `www.eclipse.org`,server.ts:1207 的 jdtls),按出处如实登记。
//   · 与 `#1334` Q4 代理侧实拍逐条对得上:registry.npmjs.org / codepuppy.cn / alpha-gateway.tidelabs.click /
//     github.com 都在表里。Q4 还拍到 `release-assets.githubusercontent.com:443`(shell 工具子进程)与
//     `example.com:443`(Q3 语料的探针目标)—— 两条都不在 §2.2,`#1336` 没自作主张,交 `#1073` 裁。
//     owner 2026-09-10 裁决(`#1073` 评论「注册表初值的三条边界」):前者**加**(真实开发流量:装工具 / 下二进制
//     都走它,不加则封路之后这类下载被拒 = 误伤,`#1337` 出货复跑再次实拍到它被 403 ×2);后者**不加**
//     (它只是探针靶子,不是开发流量;为了让测试过而放宽策略是把闸门做假 —— AC3 语料改用注册表里已有的目的地)。
//
// ── 刻意不在表里的 ──────────────────────────────────────────────────────────────────
//   · BYOK provider 的 baseURL、用户配置的远程 MCP URL:§2.2 列为「动态」类别,没有静态值可登记。
//     `#1336`/`#1337` 当时只做静态半场,于是它们经代理一律 403 —— `#1379` 实测这不是「可观察的空缺」,
//     而是**自带 Key 直连整类不可用**(0.1.13 起九天,日志见 network-egress-derived.ts 抬头)。
//     BYOK 的公网 baseURL 自 `#1379` 起由**动态半场**放行(network-egress-derived.ts,从有效配置派生,
//     每代整份替换),**仍然不进本表**:本表只装常量。用户配置的远程 MCP URL 尚未覆盖(另票)。
//   · ssh(`*:22`):§2.2 写「用户仓可能」,`*` 与按 host 授权互斥;老勘破 §6 已列为「不覆盖(响亮失败)」。
//
// ── 匹配语义(fail-closed)────────────────────────────────────────────────────────────
// 精确匹配 `lowercase(host) + ":" + port`。不做后缀/通配、不做 IP ↔ 名字的等价(fake-IP 拓扑下按 IP 授权
// 结构性无意义,§2.1)、尾点形 `github.com.` 不归一(不在表里就是不在)。端口是键的一部分:
// `github.com:443` 在表里不代表 `github.com:22` 在。

import staticAsset from "../shared/data/egress-static.v1.json"

export type EgressDestination = {
  /** 小写 DNS 名或 IP 字面量;不带 scheme / path / 通配。 */
  host: string
  port: number
  /** 勘破 §2.2 的类别列。 */
  category: string
  /** 出处坐标(代码 file:line 或勘破章节)。评审据此判「这一行凭什么在」。 */
  source: string
}

const HOST_SHAPE = /^(?:[a-z0-9](?:[a-z0-9-]*[a-z0-9])?)(?:\.[a-z0-9](?:[a-z0-9-]*[a-z0-9])?)*$|^(?:\d{1,3}\.){3}\d{1,3}$/

/**
 * 「这个字符串长得像一个可登记的 host 吗」—— 小写 DNS 名或 IPv4 字面量,无 scheme / path / 通配 / 尾点。
 * 导出是为了让**动态半场**(network-egress-derived.ts)过同一个判据,而不是抄一份正则:
 * 两个半场的 host 形状必须逐字同源,否则「派生出来的东西静态表登记不下」这种分叉没有任何闸会红。
 */
export const isEgressHostShape = (host: string): boolean => HOST_SHAPE.test(host)

/** 本机目的地的名字形(owner 2026-09-10 / 2026-09-21 裁决:绝不进任何放行集合)。 */
const LOOPBACK_NAMES = new Set(["localhost", "0.0.0.0", "::1", "[::1]", "::", "[::]"])
const LOOPBACK_V4 = /^127\.\d{1,3}\.\d{1,3}\.\d{1,3}$/

/**
 * 「这个 host 指向本机吗」—— 与 `isEgressHostShape` 同理住在本文件:**动态半场**
 * (network-egress-derived.ts)与**用户批准半场**(network-egress-grants.ts)都要问它,
 * 而本文件是它们共同的叶子模块(反过来 import 会成环)。抄第二份正则 = 两个半场对
 * 「什么算本机」各自漂移,而没有任何东西会红。
 */
export function isLoopbackHost(host: string): boolean {
  const h = host.toLowerCase()
  return LOOPBACK_NAMES.has(h) || h === "localhost." || h.endsWith(".localhost") || LOOPBACK_V4.test(h)
}

export function loadEgressStatic(value: unknown): readonly EgressDestination[] {
  const doc = value as { schema_version?: unknown; destinations?: unknown } | null
  if (!doc || typeof doc !== "object" || Array.isArray(doc) || doc.schema_version !== 1 || Object.keys(doc).some((key) => !["schema_version", "destinations"].includes(key)) || !Array.isArray(doc.destinations)) throw new Error("[egress-static] invalid document")
  const keys = new Set<string>()
  const rows = doc.destinations.map((value: unknown) => {
    if (!value || typeof value !== "object" || Array.isArray(value)) throw new Error("[egress-static] invalid destination")
    const row = value as EgressDestination
    if (Object.keys(row).some((key) => !["host", "port", "category", "source"].includes(key)) || typeof row.host !== "string" || !isEgressHostShape(row.host) || isLoopbackHost(row.host) || !Number.isInteger(row.port) || row.port < 1 || row.port > 65535 || typeof row.category !== "string" || !row.category.trim() || typeof row.source !== "string" || !row.source.trim()) throw new Error("[egress-static] invalid host, port or provenance")
    const key = egressKey(row.host, row.port)
    if (keys.has(key)) throw new Error("[egress-static] duplicate destination")
    keys.add(key)
    return Object.freeze({ ...row })
  })
  return Object.freeze(rows)
}

export const EGRESS_REGISTRY = loadEgressStatic(staticAsset)

export function egressKey(host: string, port: number): string { return `${host.toLowerCase()}:${port}` }

const KEYS = new Set(EGRESS_REGISTRY.map((row) => egressKey(row.host, row.port)))

/**
 * 静态半场的裁决:`host:port` 是否在本表里。**不含**动态半场 —— 代理用的是
 * `isEgressAuthorizedForSidecar`(network-egress-derived.ts)那个并集。
 * 除这两处之外,任何别的地方不得再回答「这个目的地授权了吗」。
 */
export function isEgressAuthorized(host: string, port: number): boolean {
  if (typeof host !== "string" || host.length === 0) return false
  if (!Number.isInteger(port) || port < 1 || port > 65535) return false
  return KEYS.has(egressKey(host, port))
}
