// OpenCode 2.6.7's server no longer waits for a folder's plugins: right after the engine starts, or after a folder's runtime is
// rebuilt, its lists answer empty and a plugin's RPC answers `rpc.unavailable`. Upstream leaves the wait to the caller (root
// AGENTS.md, "Plugin Loading"; its own copy is packages/cli/src/services/plugin-startup.ts). A view that refreshes on `*.updated`
// needs nothing. A caller that reads or acts once asks here first.

/** What the 2.2.5 server allowed before it answered 503. */
const WAIT_MS = 5_000

type PluginList = () => Promise<{ readonly data: readonly unknown[] }>

/** Resolves once the folder lists its plugins, which it does in one step when the first activation ends. An unreadable list or a
 *  used-up wait also resolves: the caller's own request then reports what is wrong. */
export async function pluginsLoaded(list: PluginList, signal?: AbortSignal | null, waitMs = WAIT_MS): Promise<void> {
  for (const end = Date.now() + waitMs; Date.now() < end && !signal?.aborted; await new Promise((resolve) => setTimeout(resolve, 25))) {
    const listed = await list().catch(() => undefined)
    if (!Array.isArray(listed?.data) || listed.data.length > 0) return
  }
}

/** Sends one plugin RPC over HTTP. An `rpc.unavailable` is asked once more when the folder's plugins are there; the second answer
 *  stands. A call refused that way never reached a handler, so nothing runs twice. */
export async function fetchPluginRpc(doFetch: typeof fetch, url: URL, init: RequestInit): Promise<Response> {
  const response = await doFetch(url, init)
  if (response.status !== 400) return response
  const refused: unknown = await response.clone().json().catch(() => undefined)
  if ((refused as { type?: unknown } | undefined)?.type !== "rpc.unavailable") return response
  await pluginsLoaded(async () => {
    const listed = await doFetch(new URL("/api/plugin", url), { headers: init.headers, signal: init.signal })
    if (!listed.ok) throw new Error(`plugin list answered HTTP ${listed.status}`)
    return (await listed.json()) as { data: readonly unknown[] }
  }, init.signal)
  return doFetch(url, init)
}
