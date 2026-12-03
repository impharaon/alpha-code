// #1895:MainCloudHttpClient 的生产装配。与工厂(main-cloud-http-client.ts)分开放,是因为这里要接
// codepuppy-auth / 日志 / 契约健康面(它们引入 electron),工厂本身必须能在 bun test 里直接加载。
//
// 认证模块用命名空间引入并在调用时取值:测试里 mock 掉的 codepuppy-auth 往往只给出部分导出,
// 具名引入会在链接期失败;缺席的续期函数在这里等同于「续期失败」—— 原样交回 401。
import { isContractIncompatibleError } from "@codepuppy/contracts-consumer"
import * as auth from "./codepuppy-auth"
import { reportContractFailure } from "./codepuppy-contract-health"
import { getLogger } from "./logging"
import { createMainCloudHttpClient, type MainCloudHttpClient } from "./main-cloud-http-client"

let client: MainCloudHttpClient | undefined

export function mainCloudHttp(): MainCloudHttpClient {
  client ??= createMainCloudHttpClient({
    // 调用时才取全局 fetch:测试替换 globalThis.fetch 后仍走它。
    fetch: ((input: string | URL | Request, init?: RequestInit) => fetch(input, init)) as typeof fetch,
    accessToken: (purpose) => auth.getAccessToken(purpose),
    archiveToken: () => auth.getArchiveAccessToken?.(),
    refreshTokens: () => auth.refreshTokens(),
    authIdentityEpoch: () => auth.getAuthIdentityEpoch?.() ?? 0,
    isContractIncompatibleError,
    reportContractFailure,
    warn: (message) => getLogger().warn(message),
  })
  return client
}

/** 敏感词表发往 web 的请求:带当前 `archive_access` 令牌、经同一个客户端。只给 web 目的地用 —— 本机引擎的
 *  Basic 认证调用不经这里(chat-archive-uploader 的 `fetch` 仍是裸 fetch)。 */
export const archiveFetch = ((input: string | URL | Request, init?: RequestInit) =>
  mainCloudHttp().send({ tokenDomain: "archive_access" }, input, { ...init, signal: init?.signal ?? undefined })) as typeof fetch

/** 对话存档的那一个 POST:令牌与身份代都钉在上传器取令牌的那一刻(R1 审计 Major 1)。身份已变 ⇒ 不发;
 *  401 ⇒ 不续期、不换成当前账号的令牌,原样交回(上传器让游标不动,等下一次 idle)。 */
export const archiveSend = (url: string, init: RequestInit, pin: { token: string; epoch: number }): Promise<Response> =>
  mainCloudHttp().send({ tokenDomain: "archive_access", token: pin.token, expectedEpoch: pin.epoch }, url, {
    ...init,
    signal: init.signal ?? undefined,
  })

/** 插件目录(catalog-channels)的生产传输:`none` 域 —— 带 `x-request-id`、结构上不带 authorization(#1895 R1)。
 *  index.ts 的合成根经 setCatalogChannelDefaultFetch 装上;catalog-channels 自己不引入本模块。 */
export const catalogChannelFetch = ((input: string | URL | Request, init?: RequestInit) =>
  mainCloudHttp().send({ tokenDomain: "none" }, input, { ...init, signal: init?.signal ?? undefined })) as typeof fetch
