// `#1667`(#1662 L5,接口文档 I4 / 裁决书 R22):@codepuppy/ext 在初始目录上没装上,sidecar 就不报 ready。
//
// 为什么:2.x 下 Code Puppy 的执行闸、目录闸都挂在 ext 里(L4 的 `registerPolicy`)。v1 的闸在引擎核心,ext 装不上也还在;
// 2.x 里 ext 装不上 = 这个目录没有执行闸。所以判定与围栏装不上走同一条 fail-closed 路:sidecar 发 error IPC 并退出。
//
// 判据只读引擎自己的插件状态(`GET /api/plugin`,`packages/protocol/src/groups/plugin.ts`),按**目录**认 ext
// (编排器 2026-11-09 改形:2.x 只装目录形式的本地插件,`packages/core/src/config/plugin/source.ts` 遇文件路径直接丢弃):
// `source.type === "local" && source.path === extPluginDir && state.status === "active"`。不按 id 认,L3 的插件 id 不冻结;
// 同 id 的另一个插件抢先、ext 被当重复项丢掉,也表现为「找不到这一项」。
//
// 时机(实测,不是推断):Location 第一次被请求时才开始装插件,装完之前 `/api/plugin` 回空数组;装完那一刻整份清单(内置插件
// 九十多个 + 本地插件)一次性出现。所以这里轮询到清单非空再判;到点还是空的同样拒绝 —— 「没证明装上」就是没装上。
// 期限远小于 main 等 ready 的 60 s(server.ts 的 SIDECAR_START_STALL_TIMEOUT)。
import type { EngineFetch } from "./in-process-engine"

type PluginInfo = { source?: { type?: unknown; path?: unknown }; state?: { status?: unknown; error?: unknown } }

export const EXT_READY_DEADLINE_MS = 15_000
const POLL_MS = 50

/**
 * 目录的插件清单:激活完成那一刻整份出现(见上面「时机」),之前是空数组。轮询到出现为止;`deadline` 到了(或 `signal`
 * 已掐断)仍是空的就交回空清单 —— 截止之后不再发请求,等待只等剩下的时间;引擎答非 2xx ⇒ 交回那个状态码,但请求是被
 * 我们自己的 `signal` 掐断的(引擎的 HTTP 处理器对已中止的请求答 499 而不是抛错)⇒ 算到期,不算引擎的状态。
 * `signal` 随请求下去(初始预热用它掐自己的预算,#2000 item 21)。I4 判定与初始预热读的是这同一个「激活完成」信号。
 */
export async function awaitPluginInventory(
  fetch: EngineFetch,
  directory: string,
  until: { deadline: number; signal?: AbortSignal },
): Promise<{ ok: true; plugins: PluginInfo[] } | { ok: false; status: number }> {
  const spent = () => until.signal?.aborted === true || Date.now() >= until.deadline
  for (;;) {
    if (spent()) return { ok: true, plugins: [] }
    const response = await fetch(
      new Request("http://codepuppy-sidecar.invalid/api/plugin", {
        headers: { "x-opencode-directory": encodeURIComponent(directory) },
        signal: until.signal,
      }),
    )
    if (!response.ok || until.signal?.aborted) {
      await response.arrayBuffer().catch(() => undefined)
      return until.signal?.aborted ? { ok: true, plugins: [] } : { ok: false, status: response.status }
    }
    const body = (await response.json()) as { data?: unknown }
    const plugins = Array.isArray(body.data) ? (body.data as PluginInfo[]) : []
    if (plugins.length > 0) return { ok: true, plugins }
    const remaining = until.deadline - Date.now()
    if (remaining <= 0) return { ok: true, plugins: [] }
    await new Promise((resolve) => setTimeout(resolve, Math.min(POLL_MS, remaining)))
  }
}

export async function assertExtPluginActive(
  fetch: EngineFetch,
  directory: string,
  extPluginDir: string | undefined,
): Promise<void> {
  if (!extPluginDir)
    throw new Error("@codepuppy/ext was not resolved for this start — refusing ready: without ext the engine has no Code Puppy execution gate")
  const inventory = await awaitPluginInventory(fetch, directory, { deadline: Date.now() + EXT_READY_DEADLINE_MS })
  if (!inventory.ok) throw new Error(`plugin status unavailable (${inventory.status}) — refusing ready without proof that @codepuppy/ext is active`)
  const plugins = inventory.plugins
  if (plugins.length === 0)
    throw new Error(`plugin inventory for ${directory} was never published — refusing ready without proof that @codepuppy/ext is active`)
  const ext = plugins.find((plugin) => plugin.source?.type === "local" && plugin.source.path === extPluginDir)
  if (!ext) throw new Error(`@codepuppy/ext (${extPluginDir}) is not loaded in ${directory} — refusing ready: no Code Puppy execution gate`)
  if (ext.state?.status !== "active")
    throw new Error(
      `@codepuppy/ext (${extPluginDir}) failed to activate in ${directory}: ${JSON.stringify(ext.state?.error ?? ext.state)} — refusing ready: no Code Puppy execution gate`,
    )
}
