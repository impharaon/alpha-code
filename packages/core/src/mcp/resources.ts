// north-star:codepuppy-owned
export * as McpResources from "./resources.js"

import type { McpSubscription } from "@modelcontextprotocol/client"
import type { Mcp } from "@opencode/schema/mcp"

export interface ResourceSubscriptionHandle {
  readonly uri: string
  readonly active: () => boolean
  readonly close: () => Promise<void>
}

export interface ResourceWatchSnapshot {
  readonly uri: string
  readonly active: boolean
  readonly revision: number
  readonly content?: Mcp.ResourceContent
  readonly error?: string
}

export interface ResourceWatchHandle {
  readonly server: string
  readonly uri: string
  readonly active: () => boolean
  readonly snapshot: () => ResourceWatchSnapshot
  readonly close: () => Promise<void>
}

export interface ResourceSubscriptionBatch {
  readonly handles: ReadonlyArray<ResourceSubscriptionHandle>
  readonly unhonored: ReadonlyArray<string>
}

export interface SubscriptionChannelInput {
  readonly modern: boolean
  readonly supported: boolean
  readonly timeoutMs: number
  readonly listen: (
    uris: ReadonlyArray<string>,
    options: { readonly signal?: AbortSignal; readonly timeout: number },
  ) => Promise<McpSubscription>
  readonly subscribeLegacy: (
    uri: string,
    options: { readonly signal?: AbortSignal; readonly timeout: number },
  ) => Promise<void>
  readonly unsubscribeLegacy: (uri: string, options: { readonly timeout: number }) => Promise<void>
  readonly onReopenRefresh: (uris: ReadonlyArray<string>) => void
  readonly onError?: (error: unknown) => void
  /** First delay before opening a listen stream again after it ended on its own; doubles up to 30 s. */
  readonly relistenBaseMs?: number
}

export interface SubscriptionChannel {
  readonly subscribe: (uri: string, signal?: AbortSignal) => Promise<ResourceSubscriptionHandle>
  readonly subscribeMany: (uris: ReadonlyArray<string>, signal?: AbortSignal) => Promise<ResourceSubscriptionBatch>
  readonly closeAll: () => Promise<void>
}

function sortedUris(counts: ReadonlyMap<string, number>): string[] {
  return Array.from(counts.keys()).toSorted()
}

function sameList(a: ReadonlyArray<string>, b: ReadonlyArray<string>): boolean {
  return a.length === b.length && a.every((value, index) => value === b[index])
}

function abortError(signal: AbortSignal): Error {
  const reason = signal.reason
  if (reason instanceof Error) return reason
  return new Error(typeof reason === "string" && reason.length > 0 ? reason : "Aborted")
}

/**
 * Manages single-resource subscriptions on one live MCP connection.
 *
 * Modern (2026-07-28+) connections maintain one dedicated `subscriptions/listen`
 * stream over the union of watched URIs (never touching the SDK's auto-opened
 * list-changed stream and never calling legacy `resources/subscribe`). Reopening
 * `Client.listen` on a union change triggers one immediate content refresh for
 * still-referenced honored URIs after the new acknowledgment arrives (R1 Optional 2).
 *
 * Legacy connections ref-count `resources/subscribe` / `resources/unsubscribe`
 * per URI and never call `subscriptions/listen`.
 */
export function makeSubscriptionChannel(input: SubscriptionChannelInput): SubscriptionChannel {
  const counts = new Map<string, number>()
  let activeUris = new Set<string>()
  let currentSub: McpSubscription | undefined
  let currentFilter: ReadonlyArray<string> = []
  let closed = false
  let queue: Promise<void> = Promise.resolve()

  const enqueue = <A>(task: () => Promise<A>): Promise<A> => {
    const next = queue.then(task, task)
    queue = next.then(
      () => undefined,
      () => undefined,
    )
    return next
  }

  const closeCurrentStream = async () => {
    const sub = currentSub
    currentSub = undefined
    currentFilter = []
    activeUris = new Set()
    if (!sub) return
    await sub.close().catch(() => undefined)
  }

  // codepuppy(#1885, §4.6): a listen stream that ends on its own while resources are still watched is opened again
  // with bounded backoff, and the watched resources are re-read once it is acknowledged (updates may have been missed).
  let relistenTimer: ReturnType<typeof setTimeout> | undefined
  let relistenAttempt = 0
  const relistenBase = input.relistenBaseMs ?? 1_000
  const scheduleRelisten = () => {
    if (closed || relistenTimer !== undefined) return
    const delay = Math.min(relistenBase * 2 ** relistenAttempt, 30_000)
    relistenAttempt += 1
    relistenTimer = setTimeout(() => {
      relistenTimer = undefined
      void enqueue(async () => {
        const target = sortedUris(counts)
        if (closed || currentSub !== undefined || target.length === 0) return
        try {
          const sub = await input.listen(target, { timeout: input.timeoutMs })
          const honored = new Set(sub.honoredFilter.resourceSubscriptions ?? [])
          if (honored.size === 0) {
            await sub.close().catch(() => undefined)
            return
          }
          attachModernStream(sub, target, honored)
          const toRefresh = target.filter((uri) => honored.has(uri))
          if (toRefresh.length > 0) input.onReopenRefresh(toRefresh)
        } catch (error) {
          input.onError?.(error)
          scheduleRelisten()
        }
      })
    }, delay)
  }

  const attachModernStream = (sub: McpSubscription, filter: ReadonlyArray<string>, honored: Set<string>) => {
    currentSub = sub
    currentFilter = filter
    activeUris = honored
    relistenAttempt = 0
    void sub.closed.then(() => {
      // closeCurrentStream detaches first, so only a stream that ended on its own gets here.
      if (currentSub !== sub) return
      currentSub = undefined
      currentFilter = []
      activeUris = new Set()
      if (counts.size > 0) scheduleRelisten()
    })
  }

  const decrementCount = (uri: string) => {
    const current = counts.get(uri) ?? 0
    if (current <= 1) {
      counts.delete(uri)
      return
    }
    counts.set(uri, current - 1)
  }

  const makeHandle = (uri: string): ResourceSubscriptionHandle => {
    let released = false
    return {
      uri,
      active: () => !released && !closed && activeUris.has(uri),
      close: async () => {
        if (released) return
        released = true
        await releaseUri(uri)
      },
    }
  }

  const releaseUri = (uri: string) =>
    enqueue(async () => {
      const prev = counts.get(uri) ?? 0
      if (prev <= 0) return
      if (prev > 1) {
        counts.set(uri, prev - 1)
        return
      }
      counts.delete(uri)
      if (!input.modern) {
        activeUris.delete(uri)
        if (!closed) await input.unsubscribeLegacy(uri, { timeout: input.timeoutMs }).catch(() => undefined)
        return
      }
      const hadStream = currentSub !== undefined
      const previouslyActive = new Set(activeUris)
      const target = sortedUris(counts)
      await closeCurrentStream()
      if (closed || target.length === 0) return
      try {
        const sub = await input.listen(target, { timeout: input.timeoutMs })
        const honored = new Set(sub.honoredFilter.resourceSubscriptions ?? [])
        if (honored.size === 0) {
          await sub.close().catch(() => undefined)
          return
        }
        attachModernStream(sub, target, honored)
        if (hadStream) {
          const toRefresh = Array.from(previouslyActive).filter((item) => honored.has(item) && counts.has(item))
          if (toRefresh.length > 0) input.onReopenRefresh(toRefresh)
        }
      } catch (error) {
        input.onError?.(error)
      }
    })

  const subscribeMany = (
    uris: ReadonlyArray<string>,
    signal?: AbortSignal,
  ): Promise<ResourceSubscriptionBatch> => {
    const unique = Array.from(new Set(uris))
    if (unique.length === 0) return Promise.resolve({ handles: [], unhonored: [] })
    if (!input.supported)
      return Promise.reject(new Error("MCP server does not support resource subscriptions"))
    if (closed) return Promise.reject(new Error("MCP connection is closed"))
    if (signal?.aborted) return Promise.reject(abortError(signal))

    return enqueue(async () => {
      if (closed) throw new Error("MCP connection is closed")
      if (signal?.aborted) throw abortError(signal)

      if (!input.modern) {
        const handles: ResourceSubscriptionHandle[] = []
        const unhonored: string[] = []
        for (const uri of unique) {
          if (signal?.aborted) throw abortError(signal)
          const prev = counts.get(uri) ?? 0
          if (prev > 0 && activeUris.has(uri)) {
            counts.set(uri, prev + 1)
            handles.push(makeHandle(uri))
            continue
          }
          try {
            await input.subscribeLegacy(uri, { signal, timeout: input.timeoutMs })
            counts.set(uri, prev + 1)
            activeUris.add(uri)
            handles.push(makeHandle(uri))
          } catch (error) {
            if (unique.length === 1) throw error
            unhonored.push(uri)
          }
        }
        return { handles, unhonored }
      }

      const hadStream = currentSub !== undefined
      const previouslyActive = new Set(activeUris)
      for (const uri of unique) counts.set(uri, (counts.get(uri) ?? 0) + 1)
      const target = sortedUris(counts)

      if (hadStream && sameList(target, currentFilter) && unique.every((uri) => activeUris.has(uri))) {
        return { handles: unique.map(makeHandle), unhonored: [] }
      }

      await closeCurrentStream()
      let sub: McpSubscription
      try {
        sub = await input.listen(target, { signal, timeout: input.timeoutMs })
      } catch (error) {
        for (const uri of unique) decrementCount(uri)
        // Best-effort restore for previously active URIs if this addition failed.
        const remaining = sortedUris(counts)
        if (hadStream && !closed && remaining.length > 0) {
          try {
            const restored = await input.listen(remaining, { timeout: input.timeoutMs })
            const restoredHonored = new Set(restored.honoredFilter.resourceSubscriptions ?? [])
            if (restoredHonored.size > 0) {
              attachModernStream(restored, remaining, restoredHonored)
              const toRefresh = Array.from(previouslyActive).filter(
                (item) => restoredHonored.has(item) && counts.has(item),
              )
              if (toRefresh.length > 0) input.onReopenRefresh(toRefresh)
            } else {
              await restored.close().catch(() => undefined)
            }
          } catch (restoreError) {
            input.onError?.(restoreError)
          }
        }
        throw error
      }

      const honored = new Set(sub.honoredFilter.resourceSubscriptions ?? [])
      const accepted: string[] = []
      const unhonored: string[] = []
      for (const uri of unique) {
        if (honored.has(uri)) {
          accepted.push(uri)
          continue
        }
        decrementCount(uri)
        unhonored.push(uri)
      }

      const liveFilter = sortedUris(counts)
      if (honored.size === 0 || liveFilter.length === 0) {
        await sub.close().catch(() => undefined)
      } else {
        attachModernStream(sub, liveFilter, honored)
        if (hadStream) {
          const toRefresh = Array.from(previouslyActive).filter((item) => honored.has(item) && counts.has(item))
          if (toRefresh.length > 0) input.onReopenRefresh(toRefresh)
        }
      }

      return {
        handles: accepted.map(makeHandle),
        unhonored,
      }
    })
  }

  return {
    subscribe: async (uri, signal) => {
      const batch = await subscribeMany([uri], signal)
      const handle = batch.handles[0]
      if (!handle) throw new Error(`MCP server did not acknowledge resource subscription: ${uri}`)
      return handle
    },
    subscribeMany,
    closeAll: () =>
      enqueue(async () => {
        closed = true
        counts.clear()
        if (relistenTimer !== undefined) clearTimeout(relistenTimer)
        relistenTimer = undefined
        await closeCurrentStream()
      }),
  }
}

export interface WatchHubClient {
  readonly supportsResourceSubscriptions: boolean
  readonly subscribeResource: (uri: string, signal?: AbortSignal) => Promise<ResourceSubscriptionHandle>
  readonly subscribeResources: (uris: ReadonlyArray<string>, signal?: AbortSignal) => Promise<ResourceSubscriptionBatch>
  readonly onResourceUpdated: (callback: (uri: string) => void) => () => void
  readonly onResourceSubscriptionReopened: (callback: (uris: ReadonlyArray<string>) => void) => () => void
}

export interface WatchHubInput {
  readonly server: string
  readonly readResource: (uri: string) => Promise<Mcp.ResourceContent | undefined>
  readonly onChanged: (event: {
    readonly uri: string
    readonly revision: number
    readonly content: Mcp.ResourceContent
  }) => void
  readonly onRefreshError?: (event: { readonly uri: string; readonly error: string }) => void
}

interface WatchedEntry {
  readonly uri: string
  refs: number
  readonly handles: Set<ResourceSubscriptionHandle>
  revision: number
  content?: Mcp.ResourceContent
  error?: string
  refreshing: boolean
  dirty: boolean
  generation: number
}

export interface ResourceWatchHub {
  readonly attach: (client: WatchHubClient) => Promise<void>
  readonly detach: () => void
  readonly watch: (uri: string, signal?: AbortSignal) => Promise<ResourceWatchHandle>
  readonly dispose: () => Promise<void>
}

/**
 * Coordinates ref-counted single-resource watchers for one configured MCP server
 * across reconnects, dirty-coalesced refreshes, and last-known-good error preservation.
 */
export function makeWatchHub(input: WatchHubInput): ResourceWatchHub {
  const entries = new Map<string, WatchedEntry>()
  let liveClient: WatchHubClient | undefined
  let detachListeners: (() => void) | undefined
  let disposed = false

  const isEntryActive = (entry: WatchedEntry) => {
    for (const handle of entry.handles) {
      if (handle.active()) return true
    }
    return false
  }

  const snapshotOf = (entry: WatchedEntry): ResourceWatchSnapshot => ({
    uri: entry.uri,
    active: !disposed && isEntryActive(entry),
    revision: entry.revision,
    content: entry.content,
    error: entry.error,
  })

  const triggerRefresh = (entry: WatchedEntry) => {
    if (disposed || entry.refs <= 0) return
    entry.dirty = true
    if (entry.refreshing) return
    entry.refreshing = true
    void (async () => {
      try {
        while (!disposed && entry.dirty && entry.refs > 0) {
          entry.dirty = false
          const generation = entry.generation
          try {
            const content = await input.readResource(entry.uri)
            if (disposed || entry.refs <= 0 || entry.generation !== generation) return
            if (content === undefined) continue
            entry.content = content
            entry.error = undefined
            entry.revision += 1
            input.onChanged({ uri: entry.uri, revision: entry.revision, content })
          } catch (error) {
            if (disposed || entry.refs <= 0 || entry.generation !== generation) return
            // §5.3: preserve previous content and surface error state; never fabricate updated content.
            const message = error instanceof Error ? error.message : String(error)
            entry.error = message
            input.onRefreshError?.({ uri: entry.uri, error: message })
          }
        }
      } finally {
        entry.refreshing = false
        if (!disposed && entry.dirty && entry.refs > 0) triggerRefresh(entry)
      }
    })()
  }

  const detach = () => {
    detachListeners?.()
    detachListeners = undefined
    liveClient = undefined
    for (const entry of entries.values()) entry.handles.clear()
  }

  const attach = async (client: WatchHubClient) => {
    detach()
    if (disposed) return
    liveClient = client
    const offUpdated = client.onResourceUpdated((uri) => {
      const entry = entries.get(uri)
      if (!entry || entry.refs <= 0) return
      triggerRefresh(entry)
    })
    const offReopened = client.onResourceSubscriptionReopened((uris) => {
      for (const uri of uris) {
        const entry = entries.get(uri)
        if (!entry || entry.refs <= 0) continue
        triggerRefresh(entry)
      }
    })
    detachListeners = () => {
      offUpdated()
      offReopened()
    }

    const uris = Array.from(entries.values())
      .filter((entry) => entry.refs > 0)
      .map((entry) => entry.uri)
    if (uris.length === 0) return

    if (!client.supportsResourceSubscriptions) {
      for (const uri of uris) {
        const entry = entries.get(uri)
        if (!entry) continue
        entry.error = "MCP server does not support resource subscriptions"
      }
      return
    }

    try {
      const batch = await client.subscribeResources(uris)
      if (liveClient !== client || disposed) {
        await Promise.all(batch.handles.map((handle) => handle.close().catch(() => undefined)))
        return
      }
      for (const handle of batch.handles) {
        const entry = entries.get(handle.uri)
        if (!entry || entry.refs <= 0) {
          await handle.close().catch(() => undefined)
          continue
        }
        entry.handles.add(handle)
        entry.error = undefined
        // §4.6: reconnect re-subscribes and performs one immediate content refresh.
        triggerRefresh(entry)
      }
      for (const uri of batch.unhonored) {
        const entry = entries.get(uri)
        if (!entry) continue
        entry.error = `MCP server did not acknowledge resource subscription: ${uri}`
      }
    } catch (error) {
      const message = error instanceof Error ? error.message : String(error)
      for (const uri of uris) {
        const entry = entries.get(uri)
        if (!entry) continue
        entry.error = message
      }
    }
  }

  const watch = async (uri: string, signal?: AbortSignal): Promise<ResourceWatchHandle> => {
    if (disposed) throw new Error(`MCP server "${input.server}" was disposed`)
    const client = liveClient
    if (!client) throw new Error(`MCP server "${input.server}" is not connected`)
    if (signal?.aborted) throw abortError(signal)

    const existing = entries.get(uri)
    const entry: WatchedEntry = existing ?? {
      uri,
      refs: 0,
      handles: new Set(),
      revision: 0,
      refreshing: false,
      dirty: false,
      generation: 0,
    }
    entry.refs += 1
    if (!existing) entries.set(uri, entry)

    let wireHandle: ResourceSubscriptionHandle
    try {
      wireHandle = await client.subscribeResource(uri, signal)
    } catch (error) {
      entry.refs = Math.max(0, entry.refs - 1)
      if (entry.refs === 0) {
        entry.generation += 1
        entries.delete(uri)
      }
      throw error
    }

    if (disposed || signal?.aborted || liveClient !== client) {
      entry.refs = Math.max(0, entry.refs - 1)
      if (entry.refs === 0) {
        entry.generation += 1
        entries.delete(uri)
      }
      await wireHandle.close().catch(() => undefined)
      if (signal?.aborted) throw abortError(signal)
      throw new Error(
        disposed
          ? `MCP server "${input.server}" was disposed`
          : `MCP server "${input.server}" connection changed while subscribing to ${uri}`,
      )
    }

    entry.handles.add(wireHandle)
    entry.error = undefined

    let closed = false
    const onAbort = () => {
      void close()
    }
    signal?.addEventListener("abort", onAbort, { once: true })

    const close = async () => {
      if (closed) return
      closed = true
      signal?.removeEventListener("abort", onAbort)
      entry.refs = Math.max(0, entry.refs - 1)
      entry.handles.delete(wireHandle)
      await wireHandle.close().catch(() => undefined)
      if (entry.refs === 0) {
        entry.generation += 1
        const remaining = Array.from(entry.handles)
        entry.handles.clear()
        entries.delete(uri)
        await Promise.all(remaining.map((handle) => handle.close().catch(() => undefined)))
      }
    }

    return {
      server: input.server,
      uri,
      active: () => !closed && !disposed && isEntryActive(entry),
      snapshot: () =>
        closed
          ? { ...snapshotOf(entry), active: false }
          : snapshotOf(entry),
      close,
    }
  }

  const dispose = async () => {
    disposed = true
    detachListeners?.()
    detachListeners = undefined
    liveClient = undefined
    const pending: Promise<void>[] = []
    for (const entry of entries.values()) {
      entry.refs = 0
      entry.generation += 1
      for (const handle of entry.handles) pending.push(handle.close().catch(() => undefined))
      entry.handles.clear()
    }
    entries.clear()
    await Promise.all(pending)
  }

  return { attach, detach, watch, dispose }
}
