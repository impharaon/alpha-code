import { createSignal, onCleanup, onMount, type Accessor } from "solid-js"
import type { McpViewState } from "../../../shared/mcp-app"

/** The open MCP App view owned by `sessionID`, if any. The view itself is main-owned; this only follows its state. */
export function createMcpAppView(sessionID: Accessor<string | undefined>): Accessor<McpViewState | undefined> {
  const [view, setView] = createSignal<McpViewState>()
  onMount(() => {
    // The bridge is absent in harness mounts that never open a view.
    const unsubscribe = window.api?.mcpView?.subscribe((next) => {
      if (next.status === "open") setView(next)
      else if (view()?.viewId === next.viewId) setView(undefined)
    })
    if (unsubscribe) onCleanup(unsubscribe)
  })
  return () => {
    const current = view()
    return current && current.owner.sessionID === sessionID() ? current : undefined
  }
}
