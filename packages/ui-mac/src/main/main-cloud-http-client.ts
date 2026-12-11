// #1895 (AC-02 底座,设计 §5.4):main 进程发往云端各域的唯一发送咽喉。
//
// 两层:
//   · send(auth, url, init) → Response —— 只管凭据、401 续期、有界重试与 `x-request-id`;不读正文。
//   · request(auth, url, init, decode) → 结果 | { error } —— 在 send 之上做错误码、契约失败上报与日志。
//
// 凭据只有三种来源(`tokenDomain`):平台访问令牌按 purpose 取;对话存档令牌;`none` 结构上不带任何
// authorization(BYOK 目录 I4)。调用方自己写的 authorization 一律被这里覆盖或删掉 —— bearer 只从这里出。
//
// 401:同一个 (tokenDomain, purpose) 单飞续期一次、每个请求至多重发一次。重发前比对身份代(登入/登出才推进):
// 代变了就不重发,请求以 not-authenticated 结束 —— 旧账号的请求绝不以新身份重放(承接 #601)。续期后仍 401、
// 或续期「成功但结果不可用」,该 key 在本身份代内锁住,不再驱动续期;身份代变化或该端点再次成功才解锁。
//
// 有界重试只对调用方声明幂等(或带幂等键)的请求:502/503/504 与连接失败,恰好至多 3 次尝试。每次重试前
// 同样比对身份代:退避期间换了账号,就以 not-authenticated 结束,不拿旧账号的令牌继续发(R1 审计 Major 1)。
//
// 钉住的令牌(`token` 给定):用它、不续期、不换成当前账号的令牌。认证请求另可钉身份代(`expectedEpoch`):
// 调用方在取令牌那一刻记下身份代,发送时身份已变就一个字节都不发 —— A 账号排队的一轮绝不以 B 的 bearer 出门。
// 日志只记网络层与错误码,不记 token、URL 查询与响应正文。
import type { RoutePurpose } from "@codepuppy/contracts-consumer"
import { classifyNetFailure, type NetFailureLayer } from "@opencode/schema/codepuppy-net-failure"
import { randomUUID } from "node:crypto"
import { errorCauseCode } from "./codepuppy-artifact-download"
import type { RenewalResult } from "./codepuppy-auth"
import { httpErrorCode } from "./platform-error-code"

export type CloudAuth =
  /** `token` 给定时用它、不续期(上传同意绑定在那张令牌上);`optional` 时缺令牌照发、不带凭据。 */
  | { tokenDomain: "platform_access"; purpose: RoutePurpose; token?: string; optional?: boolean; expectedEpoch?: number }
  | { tokenDomain: "archive_access"; token?: string; expectedEpoch?: number }
  | { tokenDomain: "none" }

export type CloudSendInit = Omit<RequestInit, "signal"> & {
  /** 每次尝试各自的超时。 */
  timeoutMs?: number
  /** 幂等或带幂等键:允许对 502/503/504 与连接失败做有界重试。 */
  idempotent?: boolean
  signal?: AbortSignal
}

/** 目的地。函数形式在每次尝试前重新取值:中继失败信号之后的重试改走直连(codepuppy-endpoints)。 */
export type CloudTarget = string | URL | Request | (() => string)

export type CloudFailure = { error: string; status?: number; netLayer?: NetFailureLayer } & ApiErrorDetail

/**
 * #1897(§5 第 11 项):拒绝正文里 `ApiErrorV1` 的其余字段原样带出,给原生云工具的 `CloudToolFailureV1`。
 * 错误码仍只经 `httpErrorCode` 一处判定;这里读不出(非 JSON / 形状不对)就什么都不带,不猜。
 */
export type ApiErrorDetail = { message?: string; retryable?: boolean; requestId?: string; allowance?: Record<string, unknown> }
async function apiErrorDetail(res: Response): Promise<ApiErrorDetail> {
  try {
    const error = (JSON.parse(await res.text()) as { error?: unknown } | null)?.error
    if (!error || typeof error !== "object" || Array.isArray(error)) return {}
    const slot = error as { message?: unknown; retryable?: unknown; request_id?: unknown; allowance?: unknown }
    return {
      ...(typeof slot.message === "string" ? { message: slot.message.slice(0, 2000) } : {}),
      ...(typeof slot.retryable === "boolean" ? { retryable: slot.retryable } : {}),
      ...(typeof slot.request_id === "string" && slot.request_id.length <= 256 ? { requestId: slot.request_id } : {}),
      ...(slot.allowance && typeof slot.allowance === "object" && !Array.isArray(slot.allowance)
        ? { allowance: slot.allowance as Record<string, unknown> }
        : {}),
    }
  } catch {
    return {}
  }
}
export type CloudRequestResult<T> = T | CloudFailure

/** 发送前就知道发不了:没有凭据,或续期期间身份变了。 */
export class CloudAuthError extends Error {
  constructor(readonly code: "not-authenticated") {
    super(code)
    this.name = "CloudAuthError"
  }
}

export type MainCloudHttpDeps = {
  fetch: typeof fetch
  accessToken: (purpose: RoutePurpose) => string | undefined
  archiveToken: () => string | undefined
  refreshTokens: () => Promise<RenewalResult>
  /** 登入/登出才推进的身份代(codepuppy-auth.getAuthIdentityEpoch)。 */
  authIdentityEpoch: () => number
  isContractIncompatibleError: (error: unknown) => boolean
  reportContractFailure: (error: unknown) => void
  warn: (message: string) => void
  requestId?: () => string
  sleep?: (ms: number) => Promise<void>
}

/** 有界重试的硬上限(含首发)。 */
export const CLOUD_MAX_ATTEMPTS = 3
const RETRYABLE_HTTP = new Set([502, 503, 504])
const RETRY_BASE_DELAY_MS = 250

export type MainCloudHttpClient = ReturnType<typeof createMainCloudHttpClient>

export function createMainCloudHttpClient(deps: MainCloudHttpDeps) {
  const sleep = deps.sleep ?? ((ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms)))
  const nextRequestId = deps.requestId ?? randomUUID
  /** 续期后仍 401 的 key → 锁住时的身份代。 */
  const lockedAt = new Map<string, number>()
  const refreshing = new Map<string, Promise<RenewalResult | undefined>>()

  const keyOf = (auth: CloudAuth) => (auth.tokenDomain === "platform_access" ? `platform_access:${auth.purpose}` : auth.tokenDomain)

  const currentToken = (auth: CloudAuth): string | undefined => {
    if (auth.tokenDomain === "none") return undefined
    if (auth.tokenDomain === "archive_access") return auth.token ?? deps.archiveToken()
    return auth.token ?? deps.accessToken(auth.purpose)
  }

  const refreshOnce = (key: string): Promise<RenewalResult | undefined> => {
    const inFlight = refreshing.get(key)
    if (inFlight) return inFlight
    const flight = (async () => {
      try {
        return await deps.refreshTokens()
      } catch {
        return undefined // 续期本身失败 = 不重发,原样交回 401
      }
    })().finally(() => refreshing.delete(key))
    refreshing.set(key, flight)
    return flight
  }

  const urlOf = (target: CloudTarget) =>
    typeof target === "function" ? target() : target instanceof Request ? target.url : String(target)

  const attempt = async (
    target: CloudTarget,
    init: CloudSendInit,
    token: string | undefined,
    requestId: string,
    epoch: number,
  ) => {
    const { timeoutMs, idempotent, signal, headers: given, ...rest } = init
    const merged = new Headers(given)
    merged.set("x-request-id", requestId)
    if (token) merged.set("authorization", `Bearer ${token}`)
    else merged.delete("authorization")
    // 交给 fetch 的是普通对象(名字已小写):真实 fetch 两种都收,测试桩按记录读请求头也读得到。
    const headers = Object.fromEntries(merged.entries())
    const maxAttempts = idempotent ? CLOUD_MAX_ATTEMPTS : 1
    let lastError: unknown
    for (let n = 1; n <= maxAttempts; n++) {
      if (n > 1) {
        await sleep(RETRY_BASE_DELAY_MS * (n - 1))
        // 退避期间身份变了:带着凭据的请求不再重发(无凭据的请求与身份无关,照常重试)。
        if (token && deps.authIdentityEpoch() !== epoch) throw new CloudAuthError("not-authenticated")
      }
      try {
        const res = await deps.fetch(urlOf(target), {
          ...rest,
          headers,
          signal: signal ?? (timeoutMs === undefined ? undefined : AbortSignal.timeout(timeoutMs)),
        })
        if (RETRYABLE_HTTP.has(res.status) && n < maxAttempts) {
          await res.body?.cancel().catch(() => {})
          continue
        }
        return res
      } catch (error) {
        lastError = error
        if (n < maxAttempts) continue
        throw error
      }
    }
    throw lastError ?? new Error("unreachable: bounded retry exhausted without a result")
  }

  const exchange = async (auth: CloudAuth, target: CloudTarget, init: CloudSendInit, unlockOnOk: boolean) => {
    const key = keyOf(auth)
    const epoch = deps.authIdentityEpoch()
    const requestId = nextRequestId()
    const token = currentToken(auth)
    const optional = auth.tokenDomain === "platform_access" && auth.optional === true
    if (auth.tokenDomain !== "none" && !token && !optional) throw new CloudAuthError("not-authenticated")
    // 调用方钉住的身份代已经过去了:它取到的令牌属于上一个账号,一次都不发。
    if (auth.tokenDomain !== "none" && auth.expectedEpoch !== undefined && auth.expectedEpoch !== epoch) {
      throw new CloudAuthError("not-authenticated")
    }
    const first = await attempt(target, init, token, requestId, epoch)
    const pinned = auth.tokenDomain !== "none" && auth.token !== undefined
    if (first.status !== 401 || !token || pinned || lockedAt.get(key) === epoch) {
      if (unlockOnOk && first.ok) lockedAt.delete(key)
      return first
    }
    // 401 落地时身份已经换了:不替旧身份驱动续期,也不重发。
    if (deps.authIdentityEpoch() !== epoch) throw new CloudAuthError("not-authenticated")
    // 别的请求已经把令牌换掉了:直接用新令牌重发,不再续期一次。
    let next = currentToken(auth)
    if (next === token) {
      const renewal = await refreshOnce(key)
      if (deps.authIdentityEpoch() !== epoch) throw new CloudAuthError("not-authenticated")
      // 续期「成功但结果不可用」:再驱动只会重复白烧(#602),与续期后仍 401 同等锁住。
      if (renewal?.outcome === "unusable-response") lockedAt.set(key, epoch)
      if (renewal?.outcome !== "refreshed") return first
      next = currentToken(auth)
    }
    if (deps.authIdentityEpoch() !== epoch || !next) throw new CloudAuthError("not-authenticated")
    await first.body?.cancel().catch(() => {})
    const second = await attempt(target, init, next, requestId, epoch)
    if (second.status === 401) lockedAt.set(key, epoch)
    else if (unlockOnOk && second.ok) lockedAt.delete(key)
    return second
  }

  const send = (auth: CloudAuth, target: CloudTarget, init: CloudSendInit = {}): Promise<Response> =>
    exchange(auth, target, init, true)

  /**
   * 发送、读正文、解码。拒绝的错误码经唯一咽喉 `httpErrorCode`(ApiErrorV1 `error.code` 优先,无合法码保持
   * `http-<status>`);401 = `unauthorized`(不带 status,它的语义是「去重新登录」);解码出的契约失败上报健康面。
   * 「非 401 成功」以解码成功为准:畸形 200 不解锁续期锁(#601 R1 Major2)。
   */
  const request = async <T>(
    auth: CloudAuth,
    target: CloudTarget,
    init: CloudSendInit & { label?: string; apiErrorDetail?: boolean },
    decode: (text: string) => T,
  ): Promise<CloudRequestResult<T>> => {
    const { label, apiErrorDetail: withDetail, ...sendInit } = init
    try {
      const res = await exchange(auth, target, sendInit, false)
      if (res.status === 401) return { error: "unauthorized" }
      if (!res.ok) {
        const detail = withDetail ? await apiErrorDetail(res.clone()) : {}
        return { error: await httpErrorCode(res), status: res.status, ...detail }
      }
      const value = decode(await res.text())
      lockedAt.delete(keyOf(auth))
      return value
    } catch (error) {
      if (error instanceof CloudAuthError) return { error: error.code }
      if (deps.isContractIncompatibleError(error)) {
        deps.reportContractFailure(error)
        return { error: "contract-incompatible" }
      }
      const net = classifyNetFailure(error, { via: "other" })
      // 只有层名与错误码(#1551 / #1572):不写 URL(查询串)、不写 token、不写响应正文。
      deps.warn(
        `${label ?? "main-cloud-http"}: fetch failed layer=${net?.layer ?? "-"} code=${net?.code ?? "-"} cause=${errorCauseCode(error) ?? "-"}`,
      )
      return { error: "network", ...(net ? { netLayer: net.layer } : {}) }
    }
  }

  return { send, request }
}
