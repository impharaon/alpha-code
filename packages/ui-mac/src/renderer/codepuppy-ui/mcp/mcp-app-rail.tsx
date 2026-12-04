import { createSignal, onCleanup, onMount, Show } from "solid-js"
import type { McpViewState } from "../../../shared/mcp-app"
import { mcpAppRailView } from "../../../shared/mcp-extension-views"
import { t } from "../../i18n"
import { claimNativeView } from "../../stores/native-view"
import "./mcp-extensions.css"

/**
 * `#mcp-app-rail` / `#mcp-app-rail-notice`: the right-rail frame for an isolated view. The view itself is a
 * main-owned native view placed over `.a-mcp-rail__host`; this component only claims the window's native view
 * slot with that rectangle. Showing, hiding and zoom scaling are decided by main's coordinator (design §4.3).
 */
export function McpAppRail(props: { view: McpViewState; onClosed?: () => void }) {
  const [view, setView] = createSignal(props.view)
  let host: HTMLDivElement | undefined
  const act = window.api.mcpView.act
  onMount(() => {
    const unsubscribe = window.api.mcpView.subscribe((next) => { if (next.viewId === props.view.viewId) { setView(next); if (next.status === "closed") props.onClosed?.() } })
    const rectOf = () => {
      const rect = host!.getBoundingClientRect()
      return { x: rect.x, y: rect.y, width: rect.width, height: rect.height }
    }
    const slot = host ? claimNativeView("mcpView", props.view.viewId, rectOf()) : undefined
    const report = () => {
      if (host) slot?.update(rectOf())
    }
    const observer = new ResizeObserver(report)
    if (host) observer.observe(host)
    onCleanup(() => {
      observer.disconnect()
      slot?.release()
      unsubscribe()
      // §5.3: an unmounted rail never leaves its native view behind (a closed view answers view-closed, harmlessly).
      void act({ action: "close", viewId: props.view.viewId })
    })
  })
  const rail = () => mcpAppRailView(view(), t)
  return (
    <section class="a-mcp-rail" data-component="mcp-app-rail">
      <header class="a-mcp-rail__top">
        <span class="a-mcp-rail__title">{rail().title}</span>
        <span>{rail().serverName}</span>
        <button type="button" class="a-swk-btn" onClick={() => void act({ action: "close", viewId: props.view.viewId })}>{t("codepuppy.mcp.rail.close")}</button>
      </header>
      <Show when={rail().notice}>
        {(notice) => (
          <div class="a-mcp-rail__notice" role="status" data-component="mcp-app-rail-notice">
            <span>{notice().text}</span>
            {notice().actions.map((item) => <button type="button" class="a-swk-btn" onClick={() => void act({ action: item.action, viewId: props.view.viewId })}>{item.label}</button>)}
          </div>
        )}
      </Show>
      <div class="a-mcp-rail__host" ref={host} />
    </section>
  )
}
