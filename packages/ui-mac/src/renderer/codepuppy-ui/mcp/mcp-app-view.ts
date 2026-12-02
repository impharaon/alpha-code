import { createEffect, createSignal, on, onCleanup, onMount, type Accessor } from "solid-js"
import type { McpViewState } from "../../../shared/mcp-app"

/** The open MCP App view owned by `sessionID`, if any. The view itself is main-owned; this only follows its state. */
const shown = new Set<(view: McpViewState) => void>()
/** An `open` reply's view: mounted straight from the reply, whatever the order of the change event (§4.5). */
export function showMcpView(view: McpViewState) {
  for (const listener of shown) listener(view)
}

export function createMcpAppView(sessionID: Accessor<string | undefined>): Accessor<McpViewState | undefined> {
  const [view, setView] = createSignal<McpViewState>()
  const follow = (next: McpViewState) => {
    if (next.status === "open") setView(next)
    else if (view()?.viewId === next.viewId) setView(undefined)
  }
  onMount(() => {
    shown.add(follow)
    onCleanup(() => shown.delete(follow))
    // The bridge is absent in harness mounts that never open a view.
    const unsubscribe = window.api?.mcpView?.subscribe(follow)
    if (unsubscribe) onCleanup(unsubscribe)
  })
  // §5.3: leaving the session closes its view; the native view, port, resource map and egress lease go with it.
  createEffect(
    on(sessionID, (id) => {
      const current = view()
      if (current && current.owner.sessionID !== id) {
        setView(undefined)
        void window.api?.mcpView?.act({ action: "close", viewId: current.viewId })
      }
    }),
  )
  return () => {
    const current = view()
    return current && current.owner.sessionID === sessionID() ? current : undefined
  }
}
