import { createSignal, For, Show } from "solid-js"
import { skillConsentBarView, type SkillChange, type SkillConsentItem } from "../../../shared/mcp-extension-views"
import { t } from "../../i18n"
import "./mcp-extensions.css"

/** `#mcp-skill-consent` / `#mcp-skill-consent-updated`: one inline bar, no modal and no second confirmation. */
export function McpSkillConsentBar(props: {
  serverName: string
  skills: SkillConsentItem[]
  update?: { changes: SkillChange[]; rootText?: { current: string; previous?: string } }
  pending?: boolean
  onDecide: (decision: "allow" | "not-now") => void
}) {
  const [expanded, setExpanded] = createSignal(false)
  const view = () => props.update
    ? skillConsentBarView({ kind: "updated", serverName: props.serverName, skill: props.skills[0] ?? { name: props.serverName }, changes: props.update.changes, rootText: props.update.rootText, expanded: expanded() }, t)
    : skillConsentBarView({ kind: "first", serverName: props.serverName, skills: props.skills }, t)
  return (
    <section class="a-mcp-bar" data-component="mcp-skill-consent" aria-live="polite">
      <strong>{view().title}</strong>
      <Show when={!props.update}>
        <ul class="a-mcp-bar__items">
          <For each={view().items}>{(skill) => <li>{skill.name}<Show when={skill.description}>{(text) => <span> — {text()}</span>}</Show></li>}</For>
        </ul>
      </Show>
      <Show when={view().changes}>
        {(changes) => <ul class="a-mcp-bar__items"><For each={changes()}>{(change) => <li>{change.label}:{change.text}</li>}</For></ul>}
      </Show>
      {/* Remote text is rendered as text, never as HTML. */}
      <Show when={view().rootText}>{(text) => <pre class="a-mcp-bar__root">{text()}</pre>}</Show>
      <div class="a-mcp-bar__actions">
        <Show when={view().toggle}>{(toggle) => <button type="button" class="a-swk-btn" aria-expanded={toggle().expanded} onClick={() => setExpanded(!expanded())}>{toggle().label}</button>}</Show>
        <button type="button" class="a-swk-btn" disabled={props.pending} onClick={() => props.onDecide("not-now")}>{view().secondary.label}</button>
        <button type="button" class="a-swk-btn" data-variant="primary" disabled={props.pending} onClick={() => props.onDecide("allow")}>{view().primary.label}</button>
      </div>
    </section>
  )
}
