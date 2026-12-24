// model-default-core — REQ-069:默认模型解析链的纯核(可单测,无 signal/IPC)。
//
// 用户报障(2026-07-08):未登录冷启动默认命中 member-only 代理模型 → 发第一条消息就被网关
// 「预授权拒绝: member-only model 需 active 会员」原文糊脸。两条旁路绕过了 REQ-056 的默认门:
//   ① 旧 localStorage 选择曾在冷启动直接生效,不做当前可用性校验(登录期选过代理模型 → 登出残留);
//   ② 自动默认只看 logged-in,不看账户 entitlement(登录但无会员/零余额同样默认到锁定模型)。
//
// 解析链(REQ-069 需求档,每级不满足才降级):
//   1. 当前 session 选择 —— 先过 checkSelectedModel;不可用 → 挂起并如实说明。
//   2. 已登录 + 账户可用 + 代理已注册 → 目录**显式声明**的那个平台模型(catalog.defaultPlatformModel)。
//      REQ-127 #679:这一级此前按本地档位挑「非旗舰的第一个」,而本地档位已被删除 —— 解析链不再
//      看得见任何价格,也不许再看见。声明缺席、或声明的 id 不在生效目录中 ⇒ **不默认平台模型**,
//      直接降级。绝不「挑一个便宜的」或「挑第一个」:客户端没有价格权威,任何挑选都是在重新发明它。
//   3. 已配 KEY 的 BYOK provider → 其引擎注册的第一个模型(「上次使用」排序由第 1 级承担,MVP 不重复)。
//   4. 全无 → none:composer 保持引导占位,picker 内登录/配 KEY 双出口,发送前 preflight 拦截。
//
// #2000(样张 #settings-models-byok「新对话默认模型」):用户设了就排在自动默认的最前面 —— 那个模型此刻真能用
// (平台模型:登录 + 账户可用 + 代理已注册 + 在目录里;其它:引擎已注册这个模型)就用它;用不了照上面的链降级。
// 没设 = 上面的链原样。平台模型的账户现值还没回来时先等,不抢先落到自带密钥的默认上。

import type { ModelSelection as ModelRef } from "../../shared/engine-types"
import type { ByokProvider } from "../../../../ext/host/shared/codepuppy-model-types"
import { byokModelMeta, isByokEngineId } from "../../../../ext/host/shared/codepuppy-model-types"

export type EngineModelRef = Pick<ModelRef, "providerID" | "id">

export type ResolvedModel = ModelRef & { name: string; variants: string[] }

export type ModelResolveCtx = {
  loggedIn: boolean
  /** 账户可用于代理计费:会员 active 或钱包余额 > 0。summary 未验证或恢复中时只能传 false；
   *  该状态只门控平台代理,不能阻止已验证的本地/BYOK 目录进入解析链。 */
  accountUsable: boolean
  platformProviderId: string | null
  /** 引擎实际注册的模型;空数组 = 引擎/sdk 未就绪(冷启动常态),解析返回 wait。 */
  engineModels: EngineModelRef[]
  /** BYOK KEY 已配置(keyStatus.configured)**且**已在引擎注册的 provider id;未配 KEY 的 builtin
   *  注入行不算。只服务第 ③ 级自动默认(默认必须真能跑)。 */
  configuredProviders: string[]
  /** REQ-109 #595:本地目录 BYOK ∩ 本地 KEY 已配置的**引擎侧** provider id(`<id>-byok`)。
   *  判据只由本地目录 + 本地钥匙串决定,**不经引擎清单过滤** —— 它是「BYOK 本地可选择」谓词的载体,
   *  用于禁止引擎清单反向撤销一个本地事实支撑的选择。契约:docs/contracts/byok-availability.md。 */
  localKeyedByokProviders: string[]
  /** #2000:用户设的新对话默认模型(设置 `models.newChat`);缺席 = 没设。 */
  preferred?: EngineModelRef | null
  /** 账户现值是否已取到(`accountUsable` 是确定的事实,不是「还不知道」);缺席按已取到算。 */
  accountVerified?: boolean
  catalog: {
    defaultModel: string | null
    /** #679:平台代理自动默认的**唯一**依据,裸 model id。null / 不在 platformModels 中 ⇒ 不默认。 */
    defaultPlatformModel: string | null
    /** 刻意**不含** pricing:解析链根本不该看见价格 —— 看得见就迟早会拿它排序。 */
    platformModels: Array<{ id: string; name: string; reasoning?: boolean; variants?: Record<string, Record<string, unknown>> }>
    /** BYOK 目录的逐模型元数据(`modelMeta`),第③级自动默认在这里派生档位;与 picker 行 / 注入同一函数。
     *  必填 —— 漏传它,glm-4.5-air 自动默认时会静默回到零档。 */
    byokProviders: Array<Pick<ByokProvider, "id" | "modelMeta">>
  } | null
}

export type SelectedVerdict = { ok: true } | { ok: false; reason: "needs-login" | "needs-credit" | "provider-gone" }

/** 第 1 级:session 当前选择的可用性。判定只依据**确定的负面事实**——代理模型看登录/entitlement
 *  (auth 侧,冷启动即刻可得);BYOK 只有在引擎表已加载且查无此 provider 才判失效(空表 = 未就绪,
 *  不误杀)。代理模型不因「引擎尚未注册代理 provider」挂起 —— 那是 fork 时序,登录态下必然到来。
 *
 *  REQ-109 #595:本地目录 BYOK(本地 KEY 已配置)**豁免** provider-membership 撤销。引擎清单缺该
 *  节点是**执行面**事实 —— 由发送门(canSend)与会话切换门(switchModel)承担,**不得**反向撤销
 *  选择,否则 `model.list` 又成了「BYOK 本地可选择」的最终裁判。 */
export function checkSelectedModel(m: { providerID: string }, ctx: ModelResolveCtx): SelectedVerdict {
  if (ctx.platformProviderId && m.providerID === ctx.platformProviderId) {
    if (!ctx.loggedIn) return { ok: false, reason: "needs-login" }
    if (!ctx.accountUsable) return { ok: false, reason: "needs-credit" }
    return { ok: true }
  }
  if (ctx.localKeyedByokProviders.includes(m.providerID)) return { ok: true }
  if (ctx.engineModels.length && !ctx.engineModels.some((e) => e.providerID === m.providerID))
    return { ok: false, reason: "provider-gone" }
  return { ok: true }
}

export type DefaultResolution = { kind: "model"; model: ResolvedModel } | { kind: "wait" } | { kind: "none" }

/** 第 2/3 级:自动默认(非持久)。wait = 引擎未就绪,调用方有界重试;none = 无可默认,
 *  composer 保持占位(第 4 级空态)。 */
export function resolveDefaultModel(ctx: ModelResolveCtx): DefaultResolution {
  if (!ctx.engineModels.length) return { kind: "wait" }

  // 自动默认之前:用户设的新对话默认模型(#2000)
  const preferred = ctx.preferred ? preferredModel(ctx.preferred, ctx) : undefined
  if (preferred) return preferred

  // ② 代理默认:登录 + 账户可用 + 代理 provider 已在引擎注册
  const cat = ctx.catalog
  if (cat && ctx.platformProviderId && ctx.loggedIn && ctx.accountUsable) {
    const pid = ctx.platformProviderId
    if (ctx.engineModels.some((e) => e.providerID === pid)) {
      // 偏好显式钉死,且**只有**这一条路径:生效 catalog 的模型顺序随网关 live 清单漂移,
      // 拿「第一个」当默认是拿顺序冒充偏好;拿价格挑更糟 —— 那需要一个客户端不再拥有的权威。
      // 声明的 id 被 edition 白名单筛掉时同样落空,于是老实降级(第 ③/④ 级),不替平台做主。
      const declared = cat.defaultPlatformModel
      const pick = declared ? cat.platformModels.find((m) => m.id === declared) : undefined
      if (pick)
        return {
          kind: "model",
          model: {
            providerID: pid,
            id: pick.id,
            name: pick.name,
            variants: pick.variants ? Object.keys(pick.variants) : [],
          },
        }
    }
    // 登录且可用但代理未注册:provider 与引擎模型表同来自一次 fork 的 config —— 表非空而代理缺席
    // 即本次会话确实没有代理(如 BYOK 模式),正常降级第 ③ 级,不空等。
  }

  // ③ BYOK:KEY 已配置 ∩ 引擎已注册 → 该 provider 第一个模型
  for (const pid of ctx.configuredProviders) {
    if (pid === ctx.platformProviderId) continue
    const m = ctx.engineModels.find((e) => e.providerID === pid)
    if (!m) continue
    // REQ-153 #1266:目录 BYOK 节点的档位与 picker 行同一份派生(BYOK 目录自己的元数据,`#1556`);用户自定义节点仍无档
    // (它们的档位表只在引擎清单里,本解析链看不见)。
    const variants =
      isByokEngineId(m.providerID) && cat ? Object.keys(byokModelMeta(cat, m.providerID, m.id).variants ?? {}) : []
    return { kind: "model", model: { providerID: m.providerID, id: m.id, name: m.id, variants } }
  }

  return { kind: "none" }
}

/** 用户设的新对话默认模型此刻能不能用。能用 → model;平台模型等账户现值 → wait;用不了 → undefined(照链降级)。 */
function preferredModel(ref: EngineModelRef, ctx: ModelResolveCtx): DefaultResolution | undefined {
  const cat = ctx.catalog
  if (ctx.platformProviderId && ref.providerID === ctx.platformProviderId) {
    const pick = cat?.platformModels.find((m) => m.id === ref.id)
    if (!pick || !ctx.loggedIn || !ctx.engineModels.some((e) => e.providerID === ref.providerID)) return undefined
    if (!ctx.accountUsable) return ctx.accountVerified === false ? { kind: "wait" } : undefined
    return {
      kind: "model",
      model: { providerID: ref.providerID, id: pick.id, name: pick.name, variants: pick.variants ? Object.keys(pick.variants) : [] },
    }
  }
  if (!ctx.engineModels.some((e) => e.providerID === ref.providerID && e.id === ref.id)) return undefined
  const variants = isByokEngineId(ref.providerID) && cat ? Object.keys(byokModelMeta(cat, ref.providerID, ref.id).variants ?? {}) : []
  return { kind: "model", model: { providerID: ref.providerID, id: ref.id, name: ref.id, variants } }
}

/** 设置里的 `服务商 id/模型 id` → 模型引用;空串或写法不对 = 没设。 */
export function preferredModelRef(value: string | undefined): EngineModelRef | null {
  const slash = value?.indexOf("/") ?? -1
  if (!value || slash <= 0 || slash === value.length - 1) return null
  return { providerID: value.slice(0, slash), id: value.slice(slash + 1) }
}

/** preflight(发送前最后一道)的结论。`not-ready` 是**「还不知道」**,不是一条拒绝理由 ——
 *  它与其余三条的区别是:其余三条断言了一个事实(没登录 / 没有可用模型 / 引擎没注册这个节点),
 *  而它只说本次结算所依赖的引擎事实尚未收敛,呈现面必须如实说「正在读取」而不是替引擎下结论。 */
export type PreflightBlockReason = "not-ready" | "platform-needs-login" | "nothing-usable" | "byok-not-registered"

/** preflight(发送前最后一道):平台代理模型在未登录态绝不出手 —— 用引导替代网关拒绝原文
 *  (网关校验保留为兜底防线,但正常流不该触达)。返回 null = 放行。
 *
 *  REQ-109 #595 谓词 2:`checkSelectedModel` 不再用引擎清单撤销本地 BYOK 选择(谓词 1 不可被引擎
 *  否决),**执行面就必须在这里真的挡住** —— 否则选择保住了却把一个引擎里不存在的 Model Ref 提交
 *  上去。两个谓词各自执行:可选择性归本地事实,可执行性归引擎清单。
 *
 *  **空清单同样算不满足成员关系。** 本判据刻意**不**依赖「空清单 ⇒ 引擎未就绪」—— 那是一个状态机
 *  从未承诺的不变量:`model.list` 可以成功返回 `[]`,链照样进 `ready`。
 *
 *  #686:「未就绪」因此必须由调用方**显式喂进来**(`engineFactsReady`),而不是靠一句注释请求调用方
 *  自己先把门 —— 那种形态下每新增一个消费点就多一次漏掉的机会,而注释拦不住任何人。字段是**必填**的:
 *  漏掉它是一个 typecheck 错误,不是一条运行时的假结论。未就绪时本判据一律返回 `not-ready`,
 *  **一条事实性拒绝都不产出** —— 此刻 `loggedIn` / `hasConfiguredByok` / `engineModels` 三者同样处在
 *  被链清空的中途(见 `runModelChain` 起手的复位),拿它们中的任何一个下结论都是在猜。 */
export function preflightBlockReason(
  model: { providerID: string; id: string } | null,
  ctx: {
    /** 本次引擎事实(下面三个字段)是否已收敛 —— 即 `modelChainState() === "ready"`。
     *  false ⇒ 本判据只回 `not-ready`,不看下面任何一个字段。 */
    engineFactsReady: boolean
    loggedIn: boolean
    platformProviderId: string | null
    hasConfiguredByok: boolean
    /** 引擎**本次实际注册**的模型。空数组不是「未知」而是「什么都没注册」——
     *  「未知」由 `engineFactsReady: false` 表达,两者不可混用。 */
    engineModels: EngineModelRef[]
  },
): PreflightBlockReason | null {
  if (!ctx.engineFactsReady) return "not-ready"
  if (model && ctx.platformProviderId && model.providerID === ctx.platformProviderId && !ctx.loggedIn)
    return "platform-needs-login"
  if (
    model &&
    isByokEngineId(model.providerID) &&
    !ctx.engineModels.some((e) => e.providerID === model.providerID && e.id === model.id)
  )
    return "byok-not-registered"
  // 无选择时引擎会用自己的默认 —— 未登录且一个 KEY 都没配,那个默认不可能可用,拦下给引导。
  if (!model && !ctx.loggedIn && !ctx.hasConfiguredByok) return "nothing-usable"
  return null
}
