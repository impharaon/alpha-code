import { For, Show } from "solid-js"
import { mcpTaskCardView, type McpTaskCardInput } from "../../../shared/mcp-extension-views"
import { t } from "../../i18n"
import "./mcp-extensions.css"

/** `#mcp-task-card`: background task progress inside the original tool card; the composer stays usable. */
export function McpTaskStatus(props: { task: McpTaskCardInput; onCancel: () => void; onOpenArtifact?: (uri: string) => void }) {
  const view = () => mcpTaskCardView(props.task, t)
  return (
    <div class="a-mcp-task" data-component="mcp-task-card" aria-live="polite">
      <div>{view().label}<Show when={view().detail}>{(detail) => <span> · {detail()}</span>}</Show></div>
      <Show when={view().busy}>
        <div class="a-mcp-task__bar" role="progressbar" aria-valuemin={0} aria-valuemax={100} aria-valuenow={view().percent}>
          <div class="a-mcp-task__fill" data-indeterminate={view().percent === undefined ? "" : undefined} style={view().percent === undefined ? undefined : { width: `${view().percent}%` }} />
        </div>
      </Show>
      <Show when={view().cancel}>{(cancel) => <button type="button" class="a-swk-btn" disabled={cancel().disabled} onClick={() => props.onCancel()}>{cancel().label}</button>}</Show>
      <Show when={view().resultSummary}>{(summary) => <p>{summary()}</p>}</Show>
      <Show when={view().artifacts?.length}>
        <ul class="a-mcp-bar__items"><For each={view().artifacts}>{(artifact) => <li><button type="button" class="a-swk-btn" onClick={() => props.onOpenArtifact?.(artifact.uri)}>{artifact.name}</button></li>}</For></ul>
      </Show>
    </div>
  )
}
