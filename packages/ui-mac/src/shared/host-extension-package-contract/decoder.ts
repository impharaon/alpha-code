import { validPluginPackage, type PluginPackagePayloadV1 } from "./plugin-package"
import envelopeSchemaJson from "./codepuppy-package-envelope-v1.schema.json"
import {
  HOST_EXTENSION_PACKAGE_LIMITS_V1,
  findPackageProfileV1,
  isPackageCapabilityV1,
  type PackageCapabilityV1,
  type PackageProfileIdV1,
  type PackageProfileRegistrationV1,
} from "./registry"

export const HOST_EXTENSION_PACKAGE_SCHEMA_V1 = "codepuppy.host-extension-package.v1"

export type PackagePayloadRefV1 = {
  sha256: string
  bytes: number
  mediaType: string
  url: string
}

/**
 * A component exactly as the producer signed it. `profileId`, `profileVersion`, and `capabilities`
 * are deliberately *not* narrowed to the host registry: a skipped leaf is part of the signed
 * envelope precisely because this host does not recognise its profile or capability, and typing it
 * as recognised would be a lie that survives into every consumer. Only
 * `PackageSupportedComponentV1` — produced solely by the support gate — carries the narrow types.
 */
export type PackageComponentV1 = {
  id: string
  required: boolean
  dependencies: string[]
  profileId: string
  profileVersion: number
  capabilities: string[]
  payloadRef: PackagePayloadRefV1
}

export type PackageSupportedComponentV1 = PackageComponentV1 & {
  profileId: PackageProfileIdV1
  profileVersion: 1
  capabilities: PackageCapabilityV1[]
}

/**
 * `#1287`:上架呈现段。**字段集不在这里,也不在任何散文里** —— 唯一权威是
 * `codepuppy-package-envelope-v1.schema.json` 的 `$defs.listing.properties`,本文件在装载期把它读成
 * 下面的规则表。加一个展示字段 = 改那一个 JSON,decoder 不需要动;而这条约束不是靠人记得,是靠
 * `buildPackageListingRulesV1` 对**不认识的 schema 关键字直接抛**(见该函数)。
 *
 * 为什么不是往 `presentation` 里加可选键:`presentation` 是宿主渲染**任何**卡片都必须有的最小必填
 * 身份(`blockedView` 在拿不到它时还要回落到 packageId),而这一段整段可缺 —— 已发布的信封一个
 * `listing` 都没有,它们必须继续解码、继续可装(AC2)。两件事的必填性不同,就不该住在同一个对象里。
 */
export type PackageListingFieldV1 = keyof typeof envelopeSchemaJson.$defs.listing.properties & string

/**
 * 值类型是 `string | readonly string[]` 的并,而不是逐字段窄化 —— 因为**键集是从 schema 派生的**,
 * TS 拿不到每个 `$ref` 的字面量。消费方不要自己 `as`:用 `packageListingTextV1` /
 * `packageListingListV1` 两个取值器,它们把并集在一个地方收敛掉。
 */
export type PackageListingV1 = {
  readonly [K in PackageListingFieldV1]?: string | readonly string[]
}

type ListingStringRuleV1 = {
  kind: "string"
  minLength: number
  maxLength: number
  pattern?: RegExp
  canonicalHttpsUrl: boolean
}

type ListingRuleV1 = ListingStringRuleV1 | { kind: "array"; maxItems: number; item: ListingStringRuleV1 }

/** 本 decoder 认识的全部 schema 关键字。schema 里出现别的 ⇒ 抛,不是忽略。 */
const LISTING_SCHEMA_KEYWORDS = new Set([
  "$ref",
  "format",
  "items",
  "maxItems",
  "maxLength",
  "minLength",
  "pattern",
  "type",
])
/** 本 decoder 实现了的全部 `format` 值。schema 里出现别的 ⇒ 抛。 */
const LISTING_CANONICAL_HTTPS_URL_FORMAT = "codepuppy-canonical-https-url"

/**
 * 把 schema 的 `$defs.listing` 读成规则表。
 *
 * **对不认识的东西一律抛**,而不是忽略:忽略一个没实现的关键字 = 发布端 schema 说「这个值受限」
 * 而宿主根本不查 —— 那正是本仓反复付过学费的「手写一个别人文法的替身」,只不过退化方向是放行。
 * 抛的方向是 fail-closed,且因为 schema 是本目录里被 artifact manifest 逐字节钉住的静态文件,
 * 它抛不出「拒载真实配置」那种事故:要让它抛,得先有人改这个 JSON,而那一刻测试就红了。
 *
 * 参数化(而不是直接读模块级常量)是为了让判据能喂一份**故意坏掉的** `$defs` 进来,证明它真的抛 ——
 * 「先证明这个手段能测出已知的坏,再用它判未知的好」。
 */
export function buildPackageListingRulesV1(
  defs: Record<string, unknown>,
): ReadonlyMap<string, ListingRuleV1> {
  const listing = defs.listing
  if (!isObject(listing) || !isObject(listing.properties))
    throw new Error("envelope schema: $defs.listing must declare an object with properties")
  const resolve = (node: unknown, at: string): Record<string, unknown> => {
    if (!isObject(node)) throw new Error(`envelope schema: ${at} must be an object`)
    for (const key of Object.keys(node))
      if (!LISTING_SCHEMA_KEYWORDS.has(key))
        throw new Error(`envelope schema: ${at} declares unsupported keyword "${key}"`)
    if (typeof node.$ref !== "string") return node
    if (Object.keys(node).length !== 1)
      throw new Error(`envelope schema: ${at} must be a bare $ref`)
    const name = node.$ref.startsWith("#/$defs/") ? node.$ref.slice("#/$defs/".length) : ""
    const target = name ? defs[name] : undefined
    if (!isObject(target)) throw new Error(`envelope schema: ${at} points at unknown ${node.$ref}`)
    return resolve(target, `${at} -> ${node.$ref}`)
  }
  const stringRule = (node: Record<string, unknown>, at: string): ListingStringRuleV1 => {
    if (node.type !== "string") throw new Error(`envelope schema: ${at} must declare type "string"`)
    if (typeof node.minLength !== "number" || typeof node.maxLength !== "number")
      throw new Error(`envelope schema: ${at} must declare minLength and maxLength`)
    if (node.maxLength * 3 > HOST_EXTENSION_PACKAGE_LIMITS_V1.maxStringBytes)
      throw new Error(
        `envelope schema: ${at} maxLength ${node.maxLength} can exceed maxStringBytes ${HOST_EXTENSION_PACKAGE_LIMITS_V1.maxStringBytes}`,
      )
    if (node.pattern !== undefined && typeof node.pattern !== "string")
      throw new Error(`envelope schema: ${at} pattern must be a string`)
    if (node.format !== undefined && node.format !== LISTING_CANONICAL_HTTPS_URL_FORMAT)
      throw new Error(`envelope schema: ${at} declares unsupported format ${JSON.stringify(node.format)}`)
    return {
      kind: "string",
      minLength: node.minLength,
      maxLength: node.maxLength,
      ...(typeof node.pattern === "string" ? { pattern: new RegExp(node.pattern) } : {}),
      canonicalHttpsUrl: node.format === LISTING_CANONICAL_HTTPS_URL_FORMAT,
    }
  }
  return new Map(
    Object.entries(listing.properties).map(([field, declared]): [string, ListingRuleV1] => {
      const at = `$defs.listing.properties.${field}`
      const node = resolve(declared, at)
      if (node.type !== "array") return [field, stringRule(node, at)]
      if (typeof node.maxItems !== "number")
        throw new Error(`envelope schema: ${at} must declare maxItems`)
      return [
        field,
        {
          kind: "array",
          maxItems: node.maxItems,
          item: stringRule(resolve(node.items, `${at}.items`), `${at}.items`),
        },
      ]
    }),
  )
}

/** 装载期从**发布出去的那份 schema** 派生的规则表。它就是本 decoder 的字段集。 */
export const PACKAGE_LISTING_RULES_V1 = buildPackageListingRulesV1(
  envelopeSchemaJson.$defs as unknown as Record<string, unknown>,
)

/** 字段集(排序按 schema 里的声明序)。消费端与判据都读这一个,不各自抄一份。 */
export const PACKAGE_LISTING_FIELDS_V1: readonly PackageListingFieldV1[] = [
  ...PACKAGE_LISTING_RULES_V1.keys(),
] as PackageListingFieldV1[]

/** 单值字段的取值器。schema 声明为数组的字段在这里返回 `undefined`,不返回 `"a,b"` 一类的拼接。 */
export function packageListingTextV1(
  listing: PackageListingV1 | undefined,
  field: PackageListingFieldV1,
): string | undefined {
  const value = listing?.[field]
  return typeof value === "string" ? value : undefined
}

/** 列表字段的取值器。缺席、或 schema 声明为单值的字段,一律返回空数组(渲染层无需再判空)。 */
export function packageListingListV1(
  listing: PackageListingV1 | undefined,
  field: PackageListingFieldV1,
): readonly string[] {
  const value = listing?.[field]
  return Array.isArray(value) ? value : []
}

export type CodePuppyPackageEnvelopeV1 = {
  schema: typeof HOST_EXTENSION_PACKAGE_SCHEMA_V1
  prelude: { packageId: string; version: string }
  presentation: { displayName: string; description: string }
  /** `#1287`:整段可缺。已发布的信封一个都没有 —— 缺席**不是**错误,而是它们的常态。 */
  listing?: PackageListingV1
  root: string
  components: PackageComponentV1[]
  /**
   * The producer's signed union over **every** component, skipped ones included. It can therefore
   * legitimately contain a token this host does not know, so it is not narrowed.
   */
  capabilities: string[]
}

export type MarkdownAssetRefV1 = {
  sha256: string
  bytes: number
  mediaType: "text/markdown"
  url: string
}

/**
 * `#828`:一个技能载荷里的**一个文件**。
 *
 * 形状不是新发明的:它逐字等于本仓既有的多文件内容寻址清单
 * (`src/renderer/extensions/catalog-types.ts` 的 `remoteAsset.files[]`,由
 * `remote-catalog.ts` 的 `downloadRemoteAsset` 取用)。签名 package 这条路此前只能表达
 * **一个** markdown 资产,而真实语料里 40/162 的技能是多文件目录(实测上界 18 个文件、
 * 总 230,243 字节、单文件 64,768 字节、相对路径深度 2)—— 照旧形状装,这 40 个装完是残件:
 * 安装成功、账本干净、技能能启用,而它引用的脚本与参考资料一个都不在,且**没有任何东西会红**。
 *
 * **没有 `mediaType`**,这是**刻意**的,并且是一次如实登记的取舍:
 *   · 多文件技能里合法地含 `.py` / `.sh` / `.json`,要保留 `mediaType` 就得让发布端按扩展名
 *     派生一张类型表 —— 那正是「替第三方写文法」,本仓最贵的返工形态;
 *   · 旧的 `mediaType: const "text/markdown"` 只是一次**声明值相等比较**,不看任何字节
 *     (生产者声明 `text/markdown` 就能塞二进制)⇒ 它的真实强度是零;
 *   · 顶上来的两条判据都**看字节**:下面 `SKILL_MD_PATH` 锚点(恰好一条),以及
 *     `ext-skill-generations.ts` 的 `skillGenerationProbe` 解析 `SKILL.md` 的 frontmatter。
 *
 * **路径安全不在本层判**(如实登记的降级):`path` 的遍历/可移植性/大小写折叠碰撞由
 * `ext-install-planner.ts` 的 `promotePayloadToCas` 唯一拥有 —— 它是本仓这套文法的单一所有者,
 * 且第一遍纯校验零写入。在这里再抄一份就是第二个真源。非法路径因此在**任何写盘之前**被拒,
 * 只是拒绝点在解码之后。
 */
export type SkillAssetFileV1 = {
  /** 相对技能根的 POSIX 路径。文法归 `promotePayloadToCas`,本层只管存在/唯一/锚点。 */
  path: string
  sha256: string
  bytes: number
  url: string
}

/** 技能的入口文件。它的位置是合同项而不是巧合:`skillGenerationProbe` 读的就是这一条。 */
export const SKILL_MD_PATH = "SKILL.md"

export type SkillPayloadV1 = {
  schema: "codepuppy.host-extension-package.payload.skill.v1"
  behavior: { targetDir: "codepuppy-skills" | "global"; files: SkillAssetFileV1[] }
}

export type AgentPayloadV1 = {
  schema: "codepuppy.host-extension-package.payload.agent.v1"
  behavior: { targetDir: "codepuppy-agents" | "global"; asset: MarkdownAssetRefV1 }
}

/**
 * `#840`:command 的载荷。`template` 是**内容寻址 markdown asset**,不是 inline 字符串 ——
 * 这不是偏好而是被真实语料与既有界共同强迫的:payload 里每个 string 受
 * `maxStringBytes`(4096 UTF-8 字节,`inspectValue`)硬界,而 62 插件语料的 100 条真实
 * command 文件里 **27 条超过 4096 字节**(max 24,386;尺寸逐字节真,见
 * `docs/architecture/claude-plugin-corpus-component-scale.md` §9)。inline 形状会把这 27 条
 * 拒载 —— 正是 `#828` 0 字节教训里「拒载真实配置」的形态。asset 形状与 agent 同构,
 * 复用同一套 fetchVerified/双查机械。
 *
 * 字段集 = 引擎 v1 `ConfigCommandV1.Info` 的 provider-neutral 子集
 * `{template, description?, agent?, model?, subtask?}`。**刻意不收 `variant?`**
 * (owner 2026-08-05 批 R3-1:枚举面之外,加法回补留待将来独立修订)。
 */
export type CommandPayloadV1 = {
  schema: "codepuppy.host-extension-package.payload.command.v1"
  behavior: {
    template: MarkdownAssetRefV1
    description?: string
    agent?: string
    model?: string
    subtask?: boolean
  }
}

export type McpLocalPayloadV1 = {
  schema: "codepuppy.host-extension-package.payload.mcp-local.v1"
  behavior: { command: string[]; environment: Record<string, string>; requiredSecrets: string[]; officialRecipe?: "dbhub-readonly-v1" }
}

/**
 * The remote-MCP authorization shape is frozen here, not merely tokenised. A capability token by
 * itself only says that some authorization exists; it does not say which bytes a producer may ship,
 * so a later ticket could invent its own field names and this decoder would wave them through.
 *
 * `auth` is therefore a discriminated union rather than a bare enum: each arm names its own
 * required fields and refuses unknown ones, so there is exactly one legal spelling per kind.
 *
 * `connectionHandlerId`'s **grammar** lives here and nowhere else. Main is only ever allowed to
 * look the finished id up in a static allowlist — never to re-derive meaning from its prefix,
 * segments, or namespace. That is the `#737` discipline: one place decides what a token may look
 * like, and everyone downstream consumes that decision instead of re-implementing it.
 */
export type McpRemoteAuthV1 =
  | "none"
  | { kind: "mcp-oauth"; prerequisiteId: string; required: boolean; label?: string }
  | {
      kind: "codepuppy-connection"
      prerequisiteId: string
      required: boolean
      connectionHandlerId: string
      label?: string
    }

export type McpRemoteBehaviorV1 = {
  officialRecipe?: "github-remote-v1"
  url: string
  headersTemplate: Record<string, string>
  requiredSecrets: string[]
  auth: McpRemoteAuthV1
}

export type McpRemotePayloadV1 = {
  schema: "codepuppy.host-extension-package.payload.mcp-remote.v1"
  behavior: McpRemoteBehaviorV1
}

/**
 * REQ-235 `cloud@1`(冻结面 F3):一项云能力的表单描述。客户端按 `fields` 顺序画表单、把 `fixed`
 * 从签名载荷并进 `input`、经既有 `cloud-dispatch` IPC 派发 `pipelineKind`;字段合同的唯一权威是
 * alpha-platform 的 pipeline 注册表,发布端编译期把约束抄进这里,宿主不依赖平台契约。
 *
 * 类型集**封闭**:三种 control,别无其它 —— 文件上传是宿主原生的主进程同意流程,不在合同里,
 * 需要它的能力仍然随客户端发布。`label` / `help` / `upstreamData` / `holdUsd` 只用于呈现,结构上
 * 不进派发信封;`holdUsd` 只是显示,钱的权威在服务端。没有 `budget`:信封里可选、服务端缺省并 clamp。
 */
export type CloudTextFieldV1 = {
  name: string
  control: "text" | "textarea"
  required: boolean
  minChars?: number
  maxChars: number
  label: string
  help?: string
}

export type CloudSelectFieldV1 = {
  name: string
  control: "select"
  required: boolean
  options: Array<{ value: string; label: string }>
  /** 只是客户端 select 的预选项;服务端不代入缺省值。 */
  default?: string
  label: string
  help?: string
}

export type CloudFieldV1 = CloudTextFieldV1 | CloudSelectFieldV1

export type CloudBehaviorV1 = {
  pipelineKind: string
  fields: CloudFieldV1[]
  /** 用户看不见也改不了;服务端把它当普通 input 校验,不存在「这是固定值」的旁路。 */
  fixed: Array<{ name: string; value: string }>
  holdUsd: number
  upstreamData: string[]
}

export type CloudPayloadV1 = {
  schema: "codepuppy.host-extension-package.payload.cloud.v1"
  behavior: CloudBehaviorV1
}

export type PackageProfilePayloadV1 =
  | PluginPackagePayloadV1
  | SkillPayloadV1
  | AgentPayloadV1
  | CloudPayloadV1
  | CommandPayloadV1
  | McpLocalPayloadV1
  | McpRemotePayloadV1

/**
 * A curated component this host cannot serve is skipped, never silently dropped. The reason token
 * is produced here once and consumed verbatim by every downstream surface (the safe view today;
 * plan preview and receipt when they land), so the user is told the same thing at every step.
 */
export const PACKAGE_COMPONENT_SKIP_REASONS_V1 = [
  "component-capability-unsupported",
  "component-media-type-mismatch",
  "component-profile-unsupported",
] as const

export type PackageComponentSkipReasonV1 = (typeof PACKAGE_COMPONENT_SKIP_REASONS_V1)[number]

export type PackageComponentDecodeV1 =
  | {
      component: PackageSupportedComponentV1
      role: "root" | "leaf"
      status: "supported"
      profile: PackageProfileRegistrationV1
    }
  | {
      component: PackageComponentV1
      role: "leaf"
      status: "skipped"
      reasonCode: PackageComponentSkipReasonV1
    }

export type PackageEnvelopeHeaderDecodeV1 =
  | {
      ok: true
      status: "accepted"
      envelope: CodePuppyPackageEnvelopeV1
      /** The root component's profile. Every leaf carries its own inside `components`. */
      profile: PackageProfileRegistrationV1
      components: PackageComponentDecodeV1[]
    }
  | {
      ok: false
      status: "blocked"
      stage: "header" | "support"
      errors: string[]
      presentation?: CodePuppyPackageEnvelopeV1["presentation"]
      listing?: CodePuppyPackageEnvelopeV1["listing"]
    }

export type PackageProfilePayloadDecodeV1 =
  | { ok: true; payload: PackageProfilePayloadV1 }
  | { ok: false; errors: string[] }

const ENVELOPE_KEYS = new Set([
  "schema",
  "prelude",
  "presentation",
  "listing",
  "root",
  "components",
  "capabilities",
])
const PRELUDE_KEYS = new Set(["packageId", "version"])
const PRESENTATION_KEYS = new Set(["displayName", "description"])
/** `#1287`:**派生自 schema**,不是第二份枚举。见 `PACKAGE_LISTING_RULES_V1`。 */
const LISTING_KEYS = new Set<string>(PACKAGE_LISTING_FIELDS_V1)
const COMPONENT_KEYS = new Set([
  "id",
  "required",
  "dependencies",
  "profileId",
  "profileVersion",
  "capabilities",
  "payloadRef",
])
const PAYLOAD_REF_KEYS = new Set(["sha256", "bytes", "mediaType", "url"])
const PAYLOAD_KEYS = new Set(["schema", "behavior"])
/** agent 的 behavior —— `#828` **刻意没动**:Claude 的 agent 就是单个 `.md`。 */
const MARKDOWN_BEHAVIOR_KEYS = new Set(["targetDir", "asset"])
/** `#840`:command 的 behavior。恰五键(R3-1:无 `variant`)。 */
const COMMAND_BEHAVIOR_KEYS = new Set(["template", "description", "agent", "model", "subtask"])
/** `#828`:skill 的 behavior 与 agent 分家(载荷是一份**有界文件清单**)。 */
const SKILL_BEHAVIOR_KEYS = new Set(["targetDir", "files"])
const SKILL_ASSET_FILE_KEYS = new Set(["path", "sha256", "bytes", "url"])
const MCP_LOCAL_BEHAVIOR_KEYS = new Set(["command", "environment", "requiredSecrets", "officialRecipe"])
/** REQ-235 `cloud@1`:各层恰是 `profiles/cloud.v1.schema.json` 的 properties,一个不多。 */
const CLOUD_BEHAVIOR_KEYS = new Set(["pipelineKind", "fields", "fixed", "holdUsd", "upstreamData"])
const CLOUD_TEXT_FIELD_KEYS = new Set(["name", "control", "required", "minChars", "maxChars", "label", "help"])
const CLOUD_SELECT_FIELD_KEYS = new Set(["name", "control", "required", "options", "default", "label", "help"])
const CLOUD_OPTION_KEYS = new Set(["value", "label"])
const CLOUD_FIXED_KEYS = new Set(["name", "value"])
const MCP_REMOTE_BEHAVIOR_KEYS = new Set(["url", "headersTemplate", "requiredSecrets", "auth", "officialRecipe"])
const MCP_REMOTE_AUTH_KINDS = ["codepuppy-connection", "mcp-oauth"] as const
const MCP_OAUTH_AUTH_KEYS = new Set(["kind", "prerequisiteId", "required", "label"])
const CODEPUPPY_CONNECTION_AUTH_KEYS = new Set([
  "kind",
  "prerequisiteId",
  "required",
  "connectionHandlerId",
  "label",
])

const PACKAGE_ID_RE = /^[a-z][a-z0-9-]{0,31}:[a-z0-9][a-z0-9._-]{0,127}$/
const VERSION_RE = /^[0-9A-Za-z][0-9A-Za-z._-]{0,63}$/
const PROFILE_ID_RE = /^[a-z][a-z0-9-]{0,31}$/
/**
 * The capability token grammar. It is a grammar/DoS bound and never the admission gate: whether a
 * token is *honoured* is decided solely by `isPackageCapabilityV1` registry membership. What this
 * regex does decide is which **unknown** tokens are well-formed enough to ride along on a
 * component, so widening it is not free — a malformed token on an *optional* leaf is skipped by the
 * membership gate while the package as a whole is still accepted, and the malformed value then
 * surfaces nowhere (`#807` R1/F1; the graph case in `package-envelope-v1.test.ts` pins that the
 * whole package is refused instead).
 *
 * ADR-040 (`#830`) took `engine:config` / `engine:plugin` back out of the registry, so the
 * alternation that admitted those two colon-bearing literals is gone with them and no registered
 * token contains a colon.
 *
 * It is exported because it must stay **byte-identical** to `$defs/capabilities.items.pattern` in
 * `codepuppy-package-envelope-v1.schema.json`: a producer that passes the published schema and then
 * fails this decoder is a contract that lies. `host-extension-package-artifact.test.ts` asserts
 * that equality on `.source`, and cross-checks both against the same probe strings — hand-comparing
 * the two spellings is what let the divergence exist in the first place.
 */
export const PACKAGE_CAPABILITY_GRAMMAR_V1 = /^[a-z][a-z0-9.-]{0,95}$/
const CAPABILITY_RE = PACKAGE_CAPABILITY_GRAMMAR_V1
const HEX64_RE = /^[0-9a-f]{64}$/
const ENV_NAME_RE = /^[A-Z_][A-Z0-9_]{0,127}$/
const HEADER_NAME_RE = /^[A-Za-z0-9-]{1,128}$/
const PREREQUISITE_ID_RE = /^[a-z][a-z0-9-]{0,63}$/
const CONNECTION_HANDLER_RE = /^[a-z][a-z0-9-]{0,63}$/
/** 平台注册表键,原样进信封 `kind`。 */
const CLOUD_PIPELINE_KIND_RE = /^[a-z][a-z0-9-]{0,63}$/
/** 平台注册表字段名,原样作 `input` 的键。 */
const CLOUD_INPUT_NAME_RE = /^[a-z][a-z0-9_]{0,63}$/
// eslint-disable-next-line no-control-regex
const CONTROL_RE = /[\x00-\x1f\x7f]/
const DANGEROUS_KEYS = new Set(["__proto__", "prototype", "constructor"])
const TEXT_ENCODER = new TextEncoder()

export function canonicalPackagePreludeBytesV1(prelude: { packageId: string; version: string }): Uint8Array {
  return TEXT_ENCODER.encode(
    `${JSON.stringify({ packageId: prelude.packageId, version: prelude.version })}\n`,
  )
}

export function decodePackageEnvelopeHeaderV1(bytes: Uint8Array): PackageEnvelopeHeaderDecodeV1 {
  if (bytes.byteLength > HOST_EXTENSION_PACKAGE_LIMITS_V1.maxEnvelopeBytes)
    return {
      ok: false,
      status: "blocked",
      stage: "header",
      errors: [
        `envelope: ${bytes.byteLength} bytes exceeds ${HOST_EXTENSION_PACKAGE_LIMITS_V1.maxEnvelopeBytes}`,
      ],
    }
  const parsed = parseJsonBytes(bytes, "envelope")
  if (!parsed.ok) return { ok: false, status: "blocked", stage: "header", errors: parsed.errors }
  const limitErrors = inspectStructure(
    parsed.value,
    "envelope",
    HOST_EXTENSION_PACKAGE_LIMITS_V1.maxHeaderDepth,
    HOST_EXTENSION_PACKAGE_LIMITS_V1.maxHeaderNodes,
  )
  if (limitErrors.length)
    return { ok: false, status: "blocked", stage: "header", errors: limitErrors }
  return decodeEnvelopeObject(parsed.value)
}

export function decodePackageProfilePayloadV1(
  profileId: PackageProfileIdV1,
  bytes: Uint8Array,
  capabilities: PackageCapabilityV1[],
): PackageProfilePayloadDecodeV1 {
  if (profileId !== "plugin-package" && bytes.byteLength > HOST_EXTENSION_PACKAGE_LIMITS_V1.maxPayloadBytes)
    return {
      ok: false,
      errors: [
        `payload: ${bytes.byteLength} bytes exceeds ${HOST_EXTENSION_PACKAGE_LIMITS_V1.maxPayloadBytes}`,
      ],
    }
  const parsed = parseJsonBytes(bytes, "payload")
  if (!parsed.ok) return parsed
  if (profileId === "plugin-package") {
    const decoded = decodePluginPackagePayload(parsed.value)
    if (!decoded.ok) return decoded
    return derivePayloadCapabilitiesV1(decoded.payload).join("\n") === capabilities.join("\n") ? decoded : { ok: false, errors: ["payload.capabilities: plugin package capabilities differ"] }
  }
  const limitErrors = inspectStructure(
    parsed.value,
    "payload",
    HOST_EXTENSION_PACKAGE_LIMITS_V1.maxPayloadDepth,
    HOST_EXTENSION_PACKAGE_LIMITS_V1.maxPayloadNodes,
  )
  if (limitErrors.length) return { ok: false, errors: limitErrors }
  const decoded =
    profileId === "skill"
      ? decodeSkillPayload(parsed.value)
      : profileId === "agent"
        ? decodeAgentPayload(parsed.value)
        : profileId === "cloud"
          ? decodeCloudPayload(parsed.value)
          : profileId === "command"
          ? decodeCommandPayload(parsed.value)
          : profileId === "mcp-local"
            ? decodeMcpLocalPayload(parsed.value)
            : decodeMcpRemotePayload(parsed.value)
  if (!decoded.ok) return decoded
  const expected = derivePayloadCapabilitiesV1(decoded.payload)
  if (expected.join("\n") !== capabilities.join("\n"))
    return {
      ok: false,
      errors: [
        `payload.capabilities: compiler-derived capabilities must be [${expected.join(", ")}], got [${capabilities.join(", ")}]`,
      ],
    }
  return decoded
}

export function derivePayloadCapabilitiesV1(payload: PackageProfilePayloadV1): PackageCapabilityV1[] {
  const capabilities: PackageCapabilityV1[] = []
  if (payload.schema === "codepuppy.host-extension-package.payload.plugin-package.v1") {
    if (payload.description.secrets.length) capabilities.push("codepuppy.secret-prerequisite.v1")
    if (payload.description.entries.some(entry => entry.kind === "mcp" && entry.transport !== "stdio" && entry.oauth && entry.oauth.required)) capabilities.push("codepuppy.mcp-oauth.v1")
    return capabilities.sort()
  }
  if ("officialRecipe" in payload.behavior && payload.behavior.officialRecipe)
    capabilities.push("codepuppy.official-connectors.v1")
  if (
    (payload.schema === "codepuppy.host-extension-package.payload.mcp-local.v1" ||
      payload.schema === "codepuppy.host-extension-package.payload.mcp-remote.v1") &&
    payload.behavior.requiredSecrets.length
  )
    capabilities.push("codepuppy.secret-prerequisite.v1")
  if (
    payload.schema === "codepuppy.host-extension-package.payload.mcp-remote.v1" &&
    payload.behavior.auth !== "none"
  ) {
    if (payload.behavior.auth.kind === "mcp-oauth") capabilities.push("codepuppy.mcp-oauth.v1")
    if (payload.behavior.auth.kind === "codepuppy-connection") capabilities.push("codepuppy.connection.v1")
  }
  return [...new Set(capabilities)].sort()
}

function decodeEnvelopeObject(value: unknown): PackageEnvelopeHeaderDecodeV1 {
  if (!isObject(value))
    return {
      ok: false,
      status: "blocked",
      stage: "header",
      errors: ["envelope: must be an object"],
    }
  if (value.schema !== HOST_EXTENSION_PACKAGE_SCHEMA_V1)
    return {
      ok: false,
      status: "blocked",
      stage: "header",
      errors: [
        `envelope.schema: unsupported version ${JSON.stringify(value.schema)}; expected ${HOST_EXTENSION_PACKAGE_SCHEMA_V1}`,
      ],
    }

  const errors: string[] = []
  rejectUnknownKeys(value, ENVELOPE_KEYS, "envelope", errors)
  const prelude = decodePrelude(value.prelude, errors)
  const presentation = decodePresentation(value.presentation, errors)
  const listing = decodeListing(value.listing, errors)
  const root = decodeString(value.root, "envelope.root", errors, {
    max: 160,
    pattern: PACKAGE_ID_RE,
  })
  const components = decodeComponentGraph(value.components, root, errors)
  const capabilities = decodeCapabilities(value.capabilities, "envelope.capabilities", errors)
  if (components && capabilities.join("\n") !== unionCapabilities(components).join("\n"))
    errors.push(
      "envelope.capabilities: must equal the sorted union of every component's capabilities",
    )
  if (errors.length || !prelude || !presentation || !root || !components)
    return { ok: false, status: "blocked", stage: "header", errors }

  const supportErrors: string[] = []
  const decoded: PackageComponentDecodeV1[] = []
  for (const [index, component] of components.entries()) {
    const support = supportComponent(component, index)
    if (support.ok) {
      decoded.push({
        component: narrowComponent(component),
        role: component.id === root ? "root" : "leaf",
        status: "supported",
        profile: support.profile,
      })
      continue
    }
    // §4.1 条件 1 保证 root 一定是 required,所以 root 的支持失败必然落进这一支,
    // 也就是说「root 不受支持」永远是整包 blocked,不会退化成一个被跳过的叶子。
    if (component.required) {
      supportErrors.push(...support.errors)
      continue
    }
    decoded.push({
      component,
      role: "leaf",
      status: "skipped",
      reasonCode: support.reasonCode,
    })
  }
  if (supportErrors.length)
    return {
      ok: false,
      status: "blocked",
      stage: "support",
      errors: supportErrors,
      presentation,
      ...(listing ? { listing } : {}),
    }

  const rootDecoded = decoded.find((entry) => entry.role === "root")
  if (!rootDecoded || rootDecoded.status !== "supported")
    return {
      ok: false,
      status: "blocked",
      stage: "support",
      errors: [`envelope.root: the root component "${root}" must be supported`],
      presentation,
      ...(listing ? { listing } : {}),
    }

  return {
    ok: true,
    status: "accepted",
    profile: rootDecoded.profile,
    components: decoded,
    envelope: {
      schema: HOST_EXTENSION_PACKAGE_SCHEMA_V1,
      prelude,
      presentation,
      ...(listing ? { listing } : {}),
      root,
      components: decoded.map((entry) => entry.component),
      capabilities,
    },
  }
}

function supportComponent(
  component: DecodedComponent,
  index: number,
):
  | { ok: true; profile: PackageProfileRegistrationV1 }
  | { ok: false; reasonCode: PackageComponentSkipReasonV1; errors: string[] } {
  const at = `envelope.components[${index}]`
  const profile = findPackageProfileV1(component.profileId, component.profileVersion)
  if (!profile)
    return {
      ok: false,
      reasonCode: "component-profile-unsupported",
      errors: [`${at}: unsupported profile ${component.profileId}@${component.profileVersion}`],
    }
  const unsupported = component.capabilities.filter(
    (capability) => !isPackageCapabilityV1(capability),
  )
  if (unsupported.length)
    return {
      ok: false,
      reasonCode: "component-capability-unsupported",
      errors: unsupported.map(
        (capability) => `${at}.capabilities: unsupported capability "${capability}"`,
      ),
    }
  if (profile.mediaType !== component.payloadRef.mediaType)
    return {
      ok: false,
      reasonCode: "component-media-type-mismatch",
      errors: [
        `${at}.payloadRef.mediaType: expected "${profile.mediaType}" for ${profile.profileId}@${profile.profileVersion}`,
      ],
    }
  return { ok: true, profile }
}

function narrowComponent(component: DecodedComponent): PackageSupportedComponentV1 {
  return {
    ...component,
    profileId: component.profileId as PackageProfileIdV1,
    profileVersion: 1,
    capabilities: component.capabilities as PackageCapabilityV1[],
  }
}

function unionCapabilities(components: DecodedComponent[]): string[] {
  return [...new Set(components.flatMap((component) => component.capabilities))].sort()
}

function decodePrelude(
  value: unknown,
  errors: string[],
): CodePuppyPackageEnvelopeV1["prelude"] | undefined {
  if (!isObject(value)) {
    errors.push("envelope.prelude: required object")
    return
  }
  rejectUnknownKeys(value, PRELUDE_KEYS, "envelope.prelude", errors)
  const packageId = decodeString(value.packageId, "envelope.prelude.packageId", errors, {
    max: 160,
    pattern: PACKAGE_ID_RE,
  })
  const version = decodeString(value.version, "envelope.prelude.version", errors, {
    max: 64,
    pattern: VERSION_RE,
  })
  if (packageId && version) return { packageId, version }
}

function decodePresentation(
  value: unknown,
  errors: string[],
): CodePuppyPackageEnvelopeV1["presentation"] | undefined {
  if (!isObject(value)) {
    errors.push("envelope.presentation: required object")
    return
  }
  rejectUnknownKeys(value, PRESENTATION_KEYS, "envelope.presentation", errors)
  const displayName = decodeString(value.displayName, "envelope.presentation.displayName", errors, {
    max: 120,
  })
  const description = decodeString(value.description, "envelope.presentation.description", errors, {
    max: 500,
  })
  if (displayName && description) return { displayName, description }
}

/**
 * `#1287`:上架呈现段。**缺席不是错误** —— 每一个已发布的信封都没有这一段,拒掉它们就是本票
 * AC2 明确禁止的回归。存在时逐字段按 `PACKAGE_LISTING_RULES_V1`(= 发布出去的那份 schema)判。
 *
 * URL 字段走 `decodeHttpsUrl` 而不是只判 schema 的 `^https://` 前缀:这些值会变成渲染层的
 * `<img src>` 与 `<a href>`,而前缀谓词放得进 `https://user:pw@host` 这类带凭据的写法。
 * schema 的 pattern 在此是**下界**(与 `payloadRef.url` 同一惯例,CONTRACT.md 已登记),
 * 宿主更严。
 */
function decodeListing(value: unknown, errors: string[]): PackageListingV1 | undefined {
  if (value === undefined) return
  if (!isObject(value)) {
    errors.push("envelope.listing: optional object")
    return
  }
  rejectUnknownKeys(value, LISTING_KEYS, "envelope.listing", errors)
  const decoded: Record<string, string | string[]> = {}
  for (const [field, rule] of PACKAGE_LISTING_RULES_V1) {
    if (!Object.hasOwn(value, field)) continue
    const at = `envelope.listing.${field}`
    if (rule.kind === "string") {
      const item = decodeListingString(value[field], at, rule, errors)
      if (item !== undefined) decoded[field] = item
      continue
    }
    const raw = value[field]
    if (!Array.isArray(raw)) {
      errors.push(`${at}: required array`)
      continue
    }
    if (raw.length < 1 || raw.length > rule.maxItems) {
      errors.push(`${at}: requires 1..${rule.maxItems} items`)
      continue
    }
    const items = raw.map((item, index) =>
      decodeListingString(item, `${at}[${index}]`, rule.item, errors),
    )
    if (items.every((item): item is string => item !== undefined)) decoded[field] = items
  }
  return decoded as PackageListingV1
}

function decodeListingString(
  value: unknown,
  at: string,
  rule: { minLength: number; maxLength: number; pattern?: RegExp; canonicalHttpsUrl: boolean },
  errors: string[],
): string | undefined {
  const decoded = rule.canonicalHttpsUrl
    ? decodeHttpsUrl(value, at, errors, rule.maxLength)
    : decodeString(value, at, errors, { max: rule.maxLength, pattern: rule.pattern })
  if (decoded === undefined) return
  if (decoded.length < rule.minLength) {
    errors.push(`${at}: requires at least ${rule.minLength} characters`)
    return
  }
  // canonical-URL 字段的 pattern 在 decodeHttpsUrl 里没被用过,这里补判 —— 否则 schema 声明的
  // 前缀约束在宿主侧**完全没人查**,而那正是「发布端 schema 说的话宿主不认」的合同说谎形态。
  if (rule.pattern && !rule.pattern.test(decoded)) {
    errors.push(`${at}: invalid format`)
    return
  }
  return decoded
}

type DecodedComponent = PackageComponentV1

/**
 * The only definition of a legal component graph. It is stated as an equality rather than as a
 * traversal, because a traversal invites "one more rule" patches: R1 found a graph that satisfied
 * unique-id + closure + acyclic + depth-1 and still contained a second, orphaned root.
 *
 *   1. `root` names a component of this envelope, and that component is `required`;
 *   2. the root's `dependencies` are exactly the set of every non-root id — no duplicate, no
 *      omission (an omitted id is an orphan), no id from outside the envelope, no self-reference;
 *   3. every non-root component declares an empty `dependencies` array;
 *   4. component ids are globally unique.
 *
 * Together these already imply acyclic, depth 1, no orphan, and exactly one root, so none of those
 * is checked separately.
 */
function decodeComponentGraph(
  value: unknown,
  root: string | undefined,
  errors: string[],
): DecodedComponent[] | undefined {
  if (!Array.isArray(value)) {
    errors.push("envelope.components: required array")
    return
  }
  if (value.length < 1 || value.length > HOST_EXTENSION_PACKAGE_LIMITS_V1.maxComponents) {
    errors.push(
      `envelope.components: requires 1..${HOST_EXTENSION_PACKAGE_LIMITS_V1.maxComponents} components`,
    )
    return
  }
  const before = errors.length
  const components = value.map((component, index) => decodeComponent(component, index, errors))
  if (errors.length !== before || components.some((component) => !component)) return
  const decoded = components as DecodedComponent[]

  const ids = decoded.map((component) => component.id)
  const duplicates = [...new Set(ids.filter((id, index) => ids.indexOf(id) !== index))]
  duplicates.forEach((id) => errors.push(`envelope.components: duplicate component id "${id}"`))
  if (duplicates.length) return

  if (!root) return
  const rootIndex = ids.indexOf(root)
  if (rootIndex === -1) {
    errors.push(`envelope.root: "${root}" is not one of envelope.components[].id`)
    return
  }
  const rootComponent = decoded[rootIndex]!
  if (!rootComponent.required)
    errors.push(`envelope.root: the root component "${root}" must be required`)

  const rootAt = `envelope.components[${rootIndex}].dependencies`
  const declared = new Set<string>()
  rootComponent.dependencies.forEach((dependency, index) => {
    if (declared.has(dependency)) {
      errors.push(`${rootAt}[${index}]: duplicate id "${dependency}"`)
      return
    }
    declared.add(dependency)
    if (dependency === root) {
      errors.push(`${rootAt}[${index}]: the root component must not depend on itself`)
      return
    }
    if (!ids.includes(dependency))
      errors.push(`${rootAt}[${index}]: "${dependency}" is not a component of this package`)
  })
  ids
    .filter((id) => id !== root && !declared.has(id))
    .forEach((id) =>
      errors.push(`${rootAt}: component "${id}" is not depended on by the root (orphan)`),
    )

  decoded.forEach((component, index) => {
    if (component.id === root || component.dependencies.length === 0) return
    errors.push(
      `envelope.components[${index}].dependencies: only the root component may declare dependencies`,
    )
  })

  if (errors.length !== before) return
  return decoded
}

function decodeComponent(
  value: unknown,
  index: number,
  errors: string[],
): DecodedComponent | undefined {
  const at = `envelope.components[${index}]`
  if (!isObject(value)) {
    errors.push(`${at}: must be an object`)
    return
  }
  rejectUnknownKeys(value, COMPONENT_KEYS, at, errors)
  const id = decodeString(value.id, `${at}.id`, errors, {
    max: 160,
    pattern: PACKAGE_ID_RE,
  })
  if (typeof value.required !== "boolean") errors.push(`${at}.required: required boolean`)
  const dependencies = decodeDependencies(value.dependencies, `${at}.dependencies`, errors)
  const profileId = decodeString(value.profileId, `${at}.profileId`, errors, {
    max: 32,
    pattern: PROFILE_ID_RE,
  })
  if (
    typeof value.profileVersion !== "number" ||
    !Number.isInteger(value.profileVersion) ||
    value.profileVersion < 1 ||
    value.profileVersion > 2147483647
  )
    errors.push(`${at}.profileVersion: required positive 32-bit integer`)
  const capabilities = decodeCapabilities(value.capabilities, `${at}.capabilities`, errors)
  const payloadRef = decodePayloadRef(value.payloadRef, `${at}.payloadRef`, errors, profileId === "plugin-package" ? { maxBytes: Number.MAX_SAFE_INTEGER } : {})
  if (
    id &&
    typeof value.required === "boolean" &&
    dependencies &&
    profileId &&
    typeof value.profileVersion === "number" &&
    Number.isInteger(value.profileVersion) &&
    value.profileVersion >= 1 &&
    value.profileVersion <= 2147483647 &&
    payloadRef
  )
    return {
      id,
      required: value.required,
      dependencies,
      profileId,
      profileVersion: value.profileVersion,
      capabilities,
      payloadRef,
    }
}

function decodeDependencies(value: unknown, at: string, errors: string[]): string[] | undefined {
  if (!Array.isArray(value)) {
    errors.push(`${at}: required array`)
    return
  }
  const max = HOST_EXTENSION_PACKAGE_LIMITS_V1.maxComponents - 1
  if (value.length > max) {
    errors.push(`${at}: exceeds ${max} items`)
    return
  }
  const decoded = value.map((item, index) =>
    decodeString(item, `${at}[${index}]`, errors, { max: 160, pattern: PACKAGE_ID_RE }),
  )
  if (decoded.some((item) => item === undefined)) return
  return decoded as string[]
}

function decodeCapabilities(value: unknown, at: string, errors: string[]): string[] {
  if (!Array.isArray(value)) {
    errors.push(`${at}: required array`)
    return []
  }
  if (value.length > HOST_EXTENSION_PACKAGE_LIMITS_V1.maxCapabilities)
    errors.push(`${at}: exceeds ${HOST_EXTENSION_PACKAGE_LIMITS_V1.maxCapabilities} items`)
  const decoded = value.flatMap((token, index) => {
    const value = decodeString(token, `${at}[${index}]`, errors, {
      max: 96,
      pattern: CAPABILITY_RE,
    })
    return value ? [value] : []
  })
  if (decoded.some((token, index) => index > 0 && token <= decoded[index - 1]!))
    errors.push(`${at}: must be unique and byte-order sorted`)
  return decoded
}

function decodePayloadRef(
  value: unknown,
  at: string,
  errors: string[],
  options: { maxBytes?: number; mediaType?: string } = {},
): PackagePayloadRefV1 | undefined {
  if (!isObject(value)) {
    errors.push(`${at}: required object`)
    return
  }
  rejectUnknownKeys(value, PAYLOAD_REF_KEYS, at, errors)
  const sha256 = decodeString(value.sha256, `${at}.sha256`, errors, {
    pattern: HEX64_RE,
  })
  const maxBytes = options.maxBytes ?? HOST_EXTENSION_PACKAGE_LIMITS_V1.maxPayloadBytes
  if (
    typeof value.bytes !== "number" ||
    !Number.isInteger(value.bytes) ||
    value.bytes < 1 ||
    value.bytes > maxBytes
  )
    errors.push(`${at}.bytes: required integer in 1..${maxBytes}`)
  const mediaType = decodeString(value.mediaType, `${at}.mediaType`, errors, { max: 128 })
  if (mediaType && options.mediaType && mediaType !== options.mediaType)
    errors.push(`${at}.mediaType: expected "${options.mediaType}"`)
  const url = decodeHttpsUrl(value.url, `${at}.url`, errors)
  if (
    sha256 &&
    typeof value.bytes === "number" &&
    Number.isInteger(value.bytes) &&
    value.bytes >= 1 &&
    value.bytes <= maxBytes &&
    mediaType &&
    (!options.mediaType || mediaType === options.mediaType) &&
    url
  )
    return { sha256, bytes: value.bytes, mediaType, url }
}

/**
 * `#828`:skill 的载荷是一份**有界文件清单**,不再是一个 markdown 资产。
 *
 * 本层负责、且只负责下面四件**结构**事实(路径文法归 `promotePayloadToCas`,见
 * `SkillAssetFileV1` 的注释):
 *   ① 条数 1..`maxComponentAssetFiles`;
 *   ② `path` 两两不同 —— 重复路径会让「装完盘上是哪份字节」取决于写入顺序;
 *   ③ **恰好一条** `path === "SKILL.md"` —— 这条此前是 `buildSkillTxItems` 里那个硬编码
 *      **偶然**保证的;把它写成合同项,于是缺它时在**取任何字节之前**就被拒,而不是
 *      下载完、提升完 CAS、materialize 完之后才被 pre-switch probe 判不健康;
 *   ④ `sum(bytes) ≤ maxMarkdownAssetBytes` —— 该键自 `#828` 起是**组件资产总预算**
 *      (见 `registry.ts` 的字段注释)。只有一条文件时它与旧的单文件上限恒等 ⇒ 单文件语义未变。
 */
function decodeSkillPayload(value: unknown): PackageProfilePayloadDecodeV1 {
  const errors: string[] = []
  const behavior = decodePayloadRoot(
    value,
    "codepuppy.host-extension-package.payload.skill.v1",
    SKILL_BEHAVIOR_KEYS,
    errors,
  )
  if (!behavior) return { ok: false, errors }
  const targetDir = decodeString(behavior.targetDir, "payload.behavior.targetDir", errors, { max: 32 })
  if (targetDir && !["codepuppy-skills", "global"].includes(targetDir))
    errors.push("payload.behavior.targetDir: expected one of [codepuppy-skills, global]")
  const files = decodeSkillAssetFiles(behavior.files, "payload.behavior.files", errors)
  if (errors.length || !targetDir || !files) return { ok: false, errors }
  return {
    ok: true,
    payload: {
      schema: "codepuppy.host-extension-package.payload.skill.v1",
      behavior: { targetDir: targetDir as "codepuppy-skills" | "global", files },
    },
  }
}

function decodeSkillAssetFiles(
  value: unknown,
  at: string,
  errors: string[],
): SkillAssetFileV1[] | undefined {
  const max = HOST_EXTENSION_PACKAGE_LIMITS_V1.maxComponentAssetFiles
  if (!Array.isArray(value)) {
    errors.push(`${at}: required array`)
    return
  }
  if (value.length < 1) {
    errors.push(`${at}: required at least 1 file`)
    return
  }
  if (value.length > max) {
    errors.push(`${at}: ${value.length} files exceeds the host limit of ${max}`)
    return
  }
  const files: SkillAssetFileV1[] = []
  const seen = new Set<string>()
  let total = 0
  value.forEach((entry, index) => {
    const where = `${at}[${index}]`
    if (!isObject(entry)) {
      errors.push(`${where}: required object`)
      return
    }
    rejectUnknownKeys(entry, SKILL_ASSET_FILE_KEYS, where, errors)
    const path = decodeString(entry.path, `${where}.path`, errors, { max: 1024 })
    const sha256 = decodeString(entry.sha256, `${where}.sha256`, errors, { pattern: HEX64_RE })
    const perFileMax = HOST_EXTENSION_PACKAGE_LIMITS_V1.maxMarkdownAssetBytes
    // 下界是 **0**,这是一条决定,不是从单资产那边抄漏的:真实语料里
    // `claude-plugins-official/.../skills/skill-creator` 带一个 **0 字节的
    // `scripts/__init__.py`**(Python 包必需的空文件)。写 `>= 1` 会让这个真实技能的整个
    // payload 解不出来 ⇒ 整包 blocked —— 那不是"少拦一个坏输入",是**拒载真实配置**,
    // 也正是这张票要杀的"装完是残件"从另一扇门回来(发布端为了过闸只能把空文件丢掉)。
    // 同一个技能走本地导入那条路也装得上(当时的 Phase 3 本地导入只求和、无 per-file 下界;
    // 那份死代码已于 2026-11-30 删除),两条路对同一份输入必须给同一个答案。
    // DoS 由**条数界**封住(空条目吃的是条数不是字节),不需要再拿下界当补偿。
    // 单资产的 `decodePayloadRef` 保持 `>= 1`:那里一份 SKILL.md 恒非空,合理。
    const bytesOk =
      typeof entry.bytes === "number" &&
      Number.isInteger(entry.bytes) &&
      entry.bytes >= 0 &&
      entry.bytes <= perFileMax
    if (!bytesOk) errors.push(`${where}.bytes: required integer in 0..${perFileMax}`)
    const url = decodeHttpsUrl(entry.url, `${where}.url`, errors)
    if (path !== undefined) {
      if (seen.has(path)) errors.push(`${where}.path: duplicate path "${path}" — refused`)
      seen.add(path)
    }
    if (bytesOk) total += entry.bytes as number
    if (path !== undefined && sha256 && bytesOk && url)
      files.push({ path, sha256, bytes: entry.bytes as number, url })
  })
  const budget = HOST_EXTENSION_PACKAGE_LIMITS_V1.maxMarkdownAssetBytes
  if (total > budget) errors.push(`${at}: declared bytes ${total} exceed the component budget ${budget}`)
  const entries = files.filter((file) => file.path === SKILL_MD_PATH).length
  if (entries !== 1) errors.push(`${at}: exactly one file must be "${SKILL_MD_PATH}" (found ${entries})`)
  if (errors.length) return
  return files
}

function decodeAgentPayload(value: unknown): PackageProfilePayloadDecodeV1 {
  const errors: string[] = []
  const behavior = decodePayloadRoot(
    value,
    "codepuppy.host-extension-package.payload.agent.v1",
    MARKDOWN_BEHAVIOR_KEYS,
    errors,
  )
  if (!behavior) return { ok: false, errors }
  const targetDir = decodeString(behavior.targetDir, "payload.behavior.targetDir", errors, { max: 32 })
  if (targetDir && !["codepuppy-agents", "global"].includes(targetDir))
    errors.push("payload.behavior.targetDir: expected one of [codepuppy-agents, global]")
  const asset = decodePayloadRef(behavior.asset, "payload.behavior.asset", errors, {
    maxBytes: HOST_EXTENSION_PACKAGE_LIMITS_V1.maxMarkdownAssetBytes,
    mediaType: "text/markdown",
  })
  if (errors.length || !targetDir || !asset) return { ok: false, errors }
  return {
    ok: true,
    payload: {
      schema: "codepuppy.host-extension-package.payload.agent.v1",
      behavior: { targetDir: targetDir as "codepuppy-agents" | "global", asset: asset as MarkdownAssetRefV1 },
    },
  }
}

/**
 * `#840`:command 载荷解码。结构与 `decodeAgentPayload` 同构(单 markdown asset ref),
 * 差异只有两处:①无 `targetDir`(command 无盘上实物,生效面 = `alpha.jsonc` 的
 * `command.<name>` 叶);②四个可选 inline 字段(有界字符串 + boolean),它们与 asset 字节
 * 在事务构造期合成引擎叶 `{template, description?, agent?, model?, subtask?}`。
 */
function decodeCommandPayload(value: unknown): PackageProfilePayloadDecodeV1 {
  const errors: string[] = []
  const behavior = decodePayloadRoot(
    value,
    "codepuppy.host-extension-package.payload.command.v1",
    COMMAND_BEHAVIOR_KEYS,
    errors,
  )
  if (!behavior) return { ok: false, errors }
  const template = decodePayloadRef(behavior.template, "payload.behavior.template", errors, {
    maxBytes: HOST_EXTENSION_PACKAGE_LIMITS_V1.maxMarkdownAssetBytes,
    mediaType: "text/markdown",
  })
  const hasDescription = Object.hasOwn(behavior, "description")
  const description = hasDescription
    ? decodeString(behavior.description, "payload.behavior.description", errors, { max: 500 })
    : undefined
  const hasAgent = Object.hasOwn(behavior, "agent")
  const agent = hasAgent
    ? decodeString(behavior.agent, "payload.behavior.agent", errors, { max: 120 })
    : undefined
  const hasModel = Object.hasOwn(behavior, "model")
  const model = hasModel
    ? decodeString(behavior.model, "payload.behavior.model", errors, { max: 120 })
    : undefined
  if (Object.hasOwn(behavior, "subtask") && typeof behavior.subtask !== "boolean")
    errors.push("payload.behavior.subtask: required boolean")
  if (
    errors.length ||
    !template ||
    (hasDescription && !description) ||
    (hasAgent && !agent) ||
    (hasModel && !model)
  )
    return { ok: false, errors }
  return {
    ok: true,
    payload: {
      schema: "codepuppy.host-extension-package.payload.command.v1",
      behavior: {
        template: template as MarkdownAssetRefV1,
        ...(description ? { description } : {}),
        ...(agent ? { agent } : {}),
        ...(model ? { model } : {}),
        ...(Object.hasOwn(behavior, "subtask") ? { subtask: behavior.subtask as boolean } : {}),
      },
    },
  }
}

/**
 * REQ-235 `cloud@1` 载荷解码。schema 能表达的界逐条在这里;另外三条 schema 表达不了、只由宿主判的:
 * `fields ∪ fixed` 的 name 两两不重(否则谁覆盖谁取决于并入顺序)、select 的 option value 不重且
 * `default` 必须是其中之一、`minChars ≤ maxChars`(否则表单永远无法提交)。任何一条不满足 ⇒
 * 整个载荷拒(`package-payload-invalid`),绝不渲染半张表单。
 */
function decodeCloudPayload(value: unknown): PackageProfilePayloadDecodeV1 {
  const errors: string[] = []
  const behavior = decodePayloadRoot(
    value,
    "codepuppy.host-extension-package.payload.cloud.v1",
    CLOUD_BEHAVIOR_KEYS,
    errors,
  )
  if (!behavior) return { ok: false, errors }
  const pipelineKind = decodeString(behavior.pipelineKind, "payload.behavior.pipelineKind", errors, {
    pattern: CLOUD_PIPELINE_KIND_RE,
  })
  const fields = decodeBoundedArray(behavior.fields, "payload.behavior.fields", errors, 0, 16, decodeCloudField)
  const fixed = decodeBoundedArray(behavior.fixed, "payload.behavior.fixed", errors, 0, 16, decodeCloudFixedInput)
  const holdUsd =
    typeof behavior.holdUsd === "number" && Number.isFinite(behavior.holdUsd) && behavior.holdUsd >= 0
      ? behavior.holdUsd
      : undefined
  if (holdUsd === undefined) errors.push("payload.behavior.holdUsd: required finite number >= 0")
  const upstreamData = decodeStringArray(behavior.upstreamData, "payload.behavior.upstreamData", errors, {
    min: 1,
    max: 16,
    itemMax: 500,
  })
  const names = [...(fields ?? []), ...(fixed ?? [])].map((entry) => entry.name)
  names
    .filter((name, index) => names.indexOf(name) !== index)
    .forEach((name) => errors.push(`payload.behavior: input name "${name}" appears more than once across fields and fixed`))
  if (errors.length || !pipelineKind || !fields || !fixed || holdUsd === undefined) return { ok: false, errors }
  return {
    ok: true,
    payload: {
      schema: "codepuppy.host-extension-package.payload.cloud.v1",
      behavior: { pipelineKind, fields, fixed, holdUsd, upstreamData },
    },
  }
}

function decodeCloudField(value: unknown, at: string, errors: string[]): CloudFieldV1 | undefined {
  if (!isObject(value)) {
    errors.push(`${at}: required object`)
    return
  }
  const control = value.control
  if (control !== "text" && control !== "textarea" && control !== "select") {
    errors.push(`${at}.control: expected one of [text, textarea, select]`)
    return
  }
  const before = errors.length
  rejectUnknownKeys(value, control === "select" ? CLOUD_SELECT_FIELD_KEYS : CLOUD_TEXT_FIELD_KEYS, at, errors)
  const name = decodeString(value.name, `${at}.name`, errors, { pattern: CLOUD_INPUT_NAME_RE })
  if (typeof value.required !== "boolean") errors.push(`${at}.required: required boolean`)
  const label = decodeString(value.label, `${at}.label`, errors, { max: 80 })
  const help = Object.hasOwn(value, "help") ? decodeString(value.help, `${at}.help`, errors, { max: 500 }) : undefined
  const common = { name: name!, required: value.required === true, label: label!, ...(help ? { help } : {}) }
  if (control === "select") {
    const options = decodeBoundedArray(value.options, `${at}.options`, errors, 1, 32, decodeCloudOption)
    const values = (options ?? []).map((option) => option.value)
    if (new Set(values).size !== values.length) errors.push(`${at}.options: option values must be unique`)
    const fallback = Object.hasOwn(value, "default")
      ? decodeString(value.default, `${at}.default`, errors, { max: 256 })
      : undefined
    if (fallback !== undefined && !values.includes(fallback))
      errors.push(`${at}.default: must be one of the option values`)
    if (errors.length > before || !options) return
    return { ...common, control, options, ...(fallback !== undefined ? { default: fallback } : {}) }
  }
  const maxChars = decodeInteger(value.maxChars, `${at}.maxChars`, errors, 1, 65536)
  const minChars = Object.hasOwn(value, "minChars")
    ? decodeInteger(value.minChars, `${at}.minChars`, errors, 0, 65536)
    : undefined
  if (minChars !== undefined && maxChars !== undefined && minChars > maxChars)
    errors.push(`${at}.minChars: must not exceed maxChars`)
  if (errors.length > before || maxChars === undefined) return
  return { ...common, control, ...(minChars !== undefined ? { minChars } : {}), maxChars }
}

function decodeCloudOption(value: unknown, at: string, errors: string[]): { value: string; label: string } | undefined {
  if (!isObject(value)) {
    errors.push(`${at}: required object`)
    return
  }
  rejectUnknownKeys(value, CLOUD_OPTION_KEYS, at, errors)
  const optionValue = decodeString(value.value, `${at}.value`, errors, { max: 256 })
  const label = decodeString(value.label, `${at}.label`, errors, { max: 80 })
  if (optionValue === undefined || label === undefined) return
  return { value: optionValue, label }
}

function decodeCloudFixedInput(value: unknown, at: string, errors: string[]): { name: string; value: string } | undefined {
  if (!isObject(value)) {
    errors.push(`${at}: required object`)
    return
  }
  rejectUnknownKeys(value, CLOUD_FIXED_KEYS, at, errors)
  const name = decodeString(value.name, `${at}.name`, errors, { pattern: CLOUD_INPUT_NAME_RE })
  const fixedValue = decodeString(value.value, `${at}.value`, errors, { max: 4096 })
  if (name === undefined || fixedValue === undefined) return
  return { name, value: fixedValue }
}

function decodeMcpLocalPayload(value: unknown): PackageProfilePayloadDecodeV1 {
  const errors: string[] = []
  const behavior = decodePayloadRoot(
    value,
    "codepuppy.host-extension-package.payload.mcp-local.v1",
    MCP_LOCAL_BEHAVIOR_KEYS,
    errors,
  )
  if (!behavior) return { ok: false, errors }
  const command = decodeStringArray(behavior.command, "payload.behavior.command", errors, {
    min: 1,
    max: 16,
    itemMax: 512,
  })
  const environment = decodeStringRecord(
    behavior.environment,
    "payload.behavior.environment",
    ENV_NAME_RE,
    errors,
  )
  const requiredSecrets = decodeSortedStringArray(
    behavior.requiredSecrets,
    "payload.behavior.requiredSecrets",
    ENV_NAME_RE,
    errors,
  )
  if (behavior.officialRecipe !== undefined && (
    behavior.officialRecipe !== "dbhub-readonly-v1" ||
    JSON.stringify(command) !== JSON.stringify(["npx", "-y", "@bytebase/dbhub@1.5.0", "--transport", "stdio"]) ||
    Object.keys(environment ?? {}).length !== 0 || requiredSecrets.join() !== "DSN"
  )) errors.push("payload.behavior.officialRecipe: invalid DBHub readonly recipe")
  if (errors.length || !environment) return { ok: false, errors }
  return {
    ok: true,
    payload: {
      schema: "codepuppy.host-extension-package.payload.mcp-local.v1",
      behavior: { command, environment, requiredSecrets, ...(behavior.officialRecipe === "dbhub-readonly-v1" ? { officialRecipe: behavior.officialRecipe } : {}) },
    },
  }
}

function decodeMcpRemotePayload(value: unknown): PackageProfilePayloadDecodeV1 {
  const errors: string[] = []
  const behavior = decodePayloadRoot(
    value,
    "codepuppy.host-extension-package.payload.mcp-remote.v1",
    MCP_REMOTE_BEHAVIOR_KEYS,
    errors,
  )
  if (!behavior) return { ok: false, errors }
  const url = decodeHttpsUrl(behavior.url, "payload.behavior.url", errors)
  const headersTemplate = decodeStringRecord(
    behavior.headersTemplate,
    "payload.behavior.headersTemplate",
    HEADER_NAME_RE,
    errors,
  )
  const requiredSecrets = decodeSortedStringArray(
    behavior.requiredSecrets,
    "payload.behavior.requiredSecrets",
    ENV_NAME_RE,
    errors,
  )
  const auth = decodeMcpRemoteAuth(behavior.auth, errors)
  if (headersTemplate) checkMcpRemotePlaceholdersV1(headersTemplate, requiredSecrets, errors)
  if (auth && auth !== "none" && headersTemplate)
    checkMcpRemoteAuthInvariantsV1(auth, headersTemplate, requiredSecrets, errors)
  if (behavior.officialRecipe !== undefined && (
    behavior.officialRecipe !== "github-remote-v1" || url !== "https://api.githubcopilot.com/mcp/" || auth !== "none" ||
    requiredSecrets.join() !== "GITHUB_PERSONAL_ACCESS_TOKEN" || Object.keys(headersTemplate ?? {}).length !== 3 ||
    headersTemplate?.Authorization !== "Bearer {GITHUB_PERSONAL_ACCESS_TOKEN}" ||
    headersTemplate?.["X-MCP-Toolsets"] !== "repos" || headersTemplate?.["X-MCP-Readonly"] !== "true"
  )) errors.push("payload.behavior.officialRecipe: invalid GitHub readonly recipe")
  if (errors.length || !url || !headersTemplate || !auth) return { ok: false, errors }
  return {
    ok: true,
    payload: {
      schema: "codepuppy.host-extension-package.payload.mcp-remote.v1",
      behavior: { url, headersTemplate, requiredSecrets, auth, ...(behavior.officialRecipe === "github-remote-v1" ? { officialRecipe: behavior.officialRecipe } : {}) },
    },
  }
}

function decodeMcpRemoteAuth(value: unknown, errors: string[]): McpRemoteAuthV1 | undefined {
  if (value === "none") return "none"
  if (!isObject(value)) {
    errors.push('payload.behavior.auth: required "none" or an authorization object')
    return
  }
  const kind = decodeString(value.kind, "payload.behavior.auth.kind", errors, { max: 32 })
  if (!kind) return
  if (kind !== "mcp-oauth" && kind !== "codepuppy-connection") {
    errors.push(`payload.behavior.auth.kind: expected one of [${MCP_REMOTE_AUTH_KINDS.join(", ")}]`)
    return
  }
  rejectUnknownKeys(
    value,
    kind === "mcp-oauth" ? MCP_OAUTH_AUTH_KEYS : CODEPUPPY_CONNECTION_AUTH_KEYS,
    "payload.behavior.auth",
    errors,
  )
  const prerequisiteId = decodeString(
    value.prerequisiteId,
    "payload.behavior.auth.prerequisiteId",
    errors,
    { max: 64, pattern: PREREQUISITE_ID_RE },
  )
  if (typeof value.required !== "boolean")
    errors.push("payload.behavior.auth.required: required boolean")
  const hasLabel = Object.hasOwn(value, "label")
  const label = hasLabel
    ? decodeString(value.label, "payload.behavior.auth.label", errors, { max: 120 })
    : undefined
  if (!prerequisiteId || typeof value.required !== "boolean" || (hasLabel && !label)) return
  if (kind === "mcp-oauth")
    return { kind, prerequisiteId, required: value.required, ...(label ? { label } : {}) }
  const connectionHandlerId = decodeString(
    value.connectionHandlerId,
    "payload.behavior.auth.connectionHandlerId",
    errors,
    { max: 64, pattern: CONNECTION_HANDLER_RE },
  )
  if (!connectionHandlerId) return
  return {
    kind,
    prerequisiteId,
    required: value.required,
    connectionHandlerId,
    ...(label ? { label } : {}),
  }
}

/**
 * Invariant 4: every `{VAR}` placeholder in `headersTemplate` must be declared in
 * `requiredSecrets`, **for all three auth kinds alike** — an undeclared placeholder is a header the
 * host would ship with a literal `{VAR}` in it, and nobody would ever be asked for the value.
 *
 * This lives here and only here. Main used to restate it while projecting the secret prerequisite
 * profile, which is the `#737` class exactly: the host deciding what the contract's grammar means.
 * Declaring the rule here also subsumes the malformed-name case for free — `requiredSecrets` entries
 * are already `ENV_NAME_RE`, so `{lowercase}` cannot be declared and is therefore refused.
 */
function checkMcpRemotePlaceholdersV1(
  headersTemplate: Record<string, string>,
  requiredSecrets: string[],
  errors: string[],
): void {
  const declared = new Set(requiredSecrets)
  for (const [header, template] of Object.entries(headersTemplate))
    for (const match of template.matchAll(/\{([^{}]+)\}/g))
      if (!declared.has(match[1]!))
        errors.push(
          `payload.behavior.headersTemplate: "${header}" references undeclared secret placeholder "${match[1]!}"`,
        )
}

/**
 * Cross-field invariants the payload decoder owns outright. Main must not restate them: a rule
 * enforced in two places is a rule that drifts, and the second copy is always the one that forgets
 * a case.
 *
 * 1. `mcp-oauth` forbids an `Authorization` header template, case-insensitively. Token injection
 *    belongs to the engine's token store; a publisher shipping its own `Authorization` template is
 *    routing around it. HTTP header names are case-insensitive, so `authorization` is the same
 *    bypass spelled differently and must fail the same way.
 * 2. A component's prerequisites must stay distinguishable to the person approving them. The
 *    authorization prerequisite is compared against the secret prerequisites after folding case
 *    and `_`/`-`, because `A_KEY` and `a-key` render as the same row in the approval list even
 *    though they are different byte strings.
 *
 * Note what is deliberately *not* here: `auth !== "none"` does not exempt `requiredSecrets`. OAuth
 * plus an extra API key is a legitimate shape, and both prerequisites must be collected.
 */
function checkMcpRemoteAuthInvariantsV1(
  auth: Exclude<McpRemoteAuthV1, "none">,
  headersTemplate: Record<string, string>,
  requiredSecrets: string[],
  errors: string[],
): void {
  if (auth.kind === "mcp-oauth")
    Object.keys(headersTemplate)
      .filter((header) => header.toLowerCase() === "authorization")
      .forEach((header) =>
        errors.push(
          `payload.behavior.headersTemplate: "${header}" is refused when auth.kind is "mcp-oauth" — the engine owns token injection`,
        ),
      )
  const folded = foldPrerequisiteTokenV1(auth.prerequisiteId)
  requiredSecrets
    .filter((variable) => foldPrerequisiteTokenV1(variable) === folded)
    .forEach((variable) =>
      errors.push(
        `payload.behavior.auth.prerequisiteId: "${auth.prerequisiteId}" collides with requiredSecrets entry "${variable}" after case/separator folding`,
      ),
    )
}

function foldPrerequisiteTokenV1(token: string): string {
  return token.toLowerCase().replaceAll("_", "-")
}

function decodePayloadRoot(
  value: unknown,
  schema: string,
  behaviorKeys: Set<string>,
  errors: string[],
): Record<string, unknown> | undefined {
  if (!isObject(value)) {
    errors.push("payload: must be an object")
    return
  }
  rejectUnknownKeys(value, PAYLOAD_KEYS, "payload", errors)
  if (value.schema !== schema) errors.push(`payload.schema: expected "${schema}"`)
  if (!isObject(value.behavior)) {
    errors.push("payload.behavior: required object")
    return
  }
  rejectUnknownKeys(value.behavior, behaviorKeys, "payload.behavior", errors)
  return value.behavior
}

function decodeStringArray(
  value: unknown,
  at: string,
  errors: string[],
  options: { min: number; max: number; itemMax: number },
): string[] {
  if (!Array.isArray(value)) {
    errors.push(`${at}: required array`)
    return []
  }
  if (value.length < options.min || value.length > options.max)
    errors.push(`${at}: requires ${options.min}..${options.max} items`)
  return value.flatMap((item, index) => {
    const decoded = decodeString(item, `${at}[${index}]`, errors, { max: options.itemMax })
    return decoded ? [decoded] : []
  })
}

/** 有界数组 + 逐项解码。任一项失败 ⇒ 整个数组 undefined(错误已记),绝不交出半个列表。 */
function decodeBoundedArray<T>(
  value: unknown,
  at: string,
  errors: string[],
  min: number,
  max: number,
  item: (entry: unknown, at: string, errors: string[]) => T | undefined,
): T[] | undefined {
  if (!Array.isArray(value)) {
    errors.push(`${at}: required array`)
    return
  }
  if (value.length < min || value.length > max) {
    errors.push(`${at}: requires ${min}..${max} items`)
    return
  }
  const decoded = value.map((entry, index) => item(entry, `${at}[${index}]`, errors))
  if (decoded.some((entry) => entry === undefined)) return
  return decoded as T[]
}

function decodeInteger(value: unknown, at: string, errors: string[], min: number, max: number): number | undefined {
  if (typeof value === "number" && Number.isInteger(value) && value >= min && value <= max) return value
  errors.push(`${at}: required integer in ${min}..${max}`)
  return
}

function decodeSortedStringArray(
  value: unknown,
  at: string,
  pattern: RegExp,
  errors: string[],
): string[] {
  const decoded = decodeStringArray(value, at, errors, {
    min: 0,
    max: 16,
    itemMax: 128,
  })
  decoded.forEach((item, index) => {
    if (!pattern.test(item)) errors.push(`${at}[${index}]: invalid name`)
  })
  if (decoded.some((item, index) => index > 0 && item <= decoded[index - 1]!))
    errors.push(`${at}: must be unique and byte-order sorted`)
  return decoded
}

function decodeStringRecord(
  value: unknown,
  at: string,
  keyPattern: RegExp,
  errors: string[],
): Record<string, string> | undefined {
  if (!isObject(value)) {
    errors.push(`${at}: required object`)
    return
  }
  const keys = Object.keys(value)
  if (keys.length > 32) errors.push(`${at}: exceeds 32 properties`)
  const decoded = Object.fromEntries(
    keys.flatMap((key) => {
      if (!keyPattern.test(key)) {
        errors.push(`${at}: invalid key "${key}"`)
        return []
      }
      const item = decodeString(value[key], `${at}.${key}`, errors, { max: 2048, allowEmpty: true })
      return item === undefined ? [] : [[key, item]]
    }),
  )
  return decoded
}

function decodeString(
  value: unknown,
  at: string,
  errors: string[],
  options: { max?: number; pattern?: RegExp; allowEmpty?: boolean } = {},
): string | undefined {
  if (typeof value !== "string" || (!options.allowEmpty && value.length === 0)) {
    errors.push(`${at}: required ${options.allowEmpty ? "" : "non-empty "}string`)
    return
  }
  if (options.max && value.length > options.max) {
    errors.push(`${at}: exceeds ${options.max} characters`)
    return
  }
  if (options.pattern && !options.pattern.test(value)) {
    errors.push(`${at}: invalid format`)
    return
  }
  return value
}

function decodeHttpsUrl(value: unknown, at: string, errors: string[], max = 2048): string | undefined {
  const decoded = decodeString(value, at, errors, { max })
  if (!decoded) return
  try {
    const url = new URL(decoded)
    if (
      url.protocol !== "https:" ||
      !url.hostname ||
      url.username ||
      url.password ||
      url.href !== decoded
    ) {
      errors.push(`${at}: required canonical HTTPS URL without credentials`)
      return
    }
  } catch {
    errors.push(`${at}: required canonical HTTPS URL without credentials`)
    return
  }
  return decoded
}

function parseJsonBytes(
  bytes: Uint8Array,
  at: string,
): { ok: true; value: unknown } | { ok: false; errors: string[] } {
  let text: string
  try {
    text = new TextDecoder("utf-8", { fatal: true }).decode(bytes)
  } catch {
    return { ok: false, errors: [`${at}: not valid UTF-8`] }
  }
  try {
    return { ok: true, value: JSON.parse(text) }
  } catch {
    return { ok: false, errors: [`${at}: not valid JSON`] }
  }
}

function inspectStructure(
  value: unknown,
  at: string,
  maxDepth: number,
  maxNodes: number,
): string[] {
  const errors: string[] = []
  const state = { nodes: 0 }
  inspectValue(value, at, 1, maxDepth, maxNodes, state, errors)
  return errors
}

function inspectValue(
  value: unknown,
  at: string,
  depth: number,
  maxDepth: number,
  maxNodes: number,
  state: { nodes: number },
  errors: string[],
): void {
  state.nodes++
  if (state.nodes > maxNodes) {
    if (!errors.some((error) => error.includes("node limit")))
      errors.push(`${at}: node limit ${maxNodes} exceeded`)
    return
  }
  if (depth > maxDepth) {
    errors.push(`${at}: depth ${depth} exceeds ${maxDepth}`)
    return
  }
  if (typeof value === "string") {
    if (CONTROL_RE.test(value)) errors.push(`${at}: control characters not allowed`)
    if (TEXT_ENCODER.encode(value).byteLength > HOST_EXTENSION_PACKAGE_LIMITS_V1.maxStringBytes)
      errors.push(
        `${at}: string exceeds ${HOST_EXTENSION_PACKAGE_LIMITS_V1.maxStringBytes} UTF-8 bytes`,
      )
    return
  }
  if (Array.isArray(value)) {
    value.forEach((item, index) =>
      inspectValue(item, `${at}[${index}]`, depth + 1, maxDepth, maxNodes, state, errors),
    )
    return
  }
  if (!isObject(value)) return
  Object.keys(value).forEach((key) => {
    if (DANGEROUS_KEYS.has(key)) errors.push(`${at}: prototype-pollution key "${key}" refused`)
    if (CONTROL_RE.test(key)) errors.push(`${at}: control characters in property names not allowed`)
    if (TEXT_ENCODER.encode(key).byteLength > HOST_EXTENSION_PACKAGE_LIMITS_V1.maxStringBytes)
      errors.push(`${at}: property name exceeds ${HOST_EXTENSION_PACKAGE_LIMITS_V1.maxStringBytes} UTF-8 bytes`)
    inspectValue(value[key], `${at}.${key}`, depth + 1, maxDepth, maxNodes, state, errors)
  })
}

function rejectUnknownKeys(
  value: Record<string, unknown>,
  allowed: Set<string>,
  at: string,
  errors: string[],
): void {
  Object.keys(value).forEach((key) => {
    if (!allowed.has(key))
      errors.push(`${at}: unknown key "${key}" — refused (additionalProperties: false)`)
  })
}

function isObject(value: unknown): value is Record<string, unknown> {
  return !!value && typeof value === "object" && !Array.isArray(value)
}

function decodePluginPackagePayload(value: unknown): PackageProfilePayloadDecodeV1 {
  const errors: string[] = []
  if (!isObject(value) || value.schema !== "codepuppy.host-extension-package.payload.plugin-package.v1" || Object.keys(value).some(key => !["schema", "description", "blobs"].includes(key)) || !validPluginPackage(value.description) || value.description.materialization !== "copy" || !Array.isArray(value.blobs)) return { ok: false, errors: ["payload: invalid plugin package description or tree digest"] }
  const blobs = value.blobs.flatMap((blob, index) => {
    const ref = decodePayloadRef(blob, `payload.blobs[${index}]`, errors, { maxBytes: Number.MAX_SAFE_INTEGER })
    return ref ? [ref] : []
  })
  const expected = new Map(value.description.tree.flatMap(node => node.kind === "file" && node.bytes > 0 ? [[node.digest.slice(7), node.bytes] as const] : []))
  if (blobs.length !== expected.size || new Set(blobs.map(blob => blob.sha256)).size !== blobs.length || blobs.some(blob => expected.get(blob.sha256) !== blob.bytes)) errors.push("payload.blobs: must match every nonempty file digest and byte count exactly")
  if (errors.length) return { ok: false, errors }
  return { ok: true, payload: { schema: "codepuppy.host-extension-package.payload.plugin-package.v1", description: value.description, blobs } }
}
