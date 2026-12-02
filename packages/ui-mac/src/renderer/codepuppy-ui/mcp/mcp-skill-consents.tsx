import { createResource, createSignal, For, onCleanup, Show } from "solid-js"
import type { McpSkillConsentItem } from "../../../shared/mcp-extension-views"
import { McpSkillConsentBar } from "./mcp-skill-consent-bar"

type Bridge = NonNullable<Window["api"]["mcp"]>

/** The digest and revision a decision is bound to; a dynamic skill has its root read first (design §4.3). */
async function prepared(bridge: Bridge, item: McpSkillConsentItem) {
  if (item.contentSha256) return { expectedSha256: item.contentSha256, expectedRevision: item.revision }
  const reply = await bridge.consentAct({ action: "preview", ref: item.ref })
  return reply.ok && reply.action === "preview" ? { expectedSha256: reply.preview.contentSha256, expectedRevision: reply.preview.revision } : undefined
}

function UpdatedSkill(props: { bridge: Bridge; item: McpSkillConsentItem; pending: boolean; onDecide: (decision: "allow" | "not-now") => void }) {
  // The preview only reads; it never grants, activates or injects anything.
  const [preview] = createResource(
    () => props.item.revision,
    () => props.bridge.consentAct({ action: "preview", ref: props.item.ref }).then((reply) => (reply.ok && reply.action === "preview" ? reply.preview : undefined)),
  )
  return (
    <McpSkillConsentBar
      serverName={props.item.serverName}
      skills={[{ name: props.item.name, description: props.item.description }]}
      update={{ changes: preview()?.changes ?? [], rootText: preview()?.rootText }}
      pending={props.pending}
      onDecide={props.onDecide}
    />
  )
}

/**
 * `#mcp-skill-consent` / `#mcp-skill-consent-updated` on a connector row: skills listed by this server that wait for the
 * user's decision. One click decides; a stale click comes back as content-changed and the row refreshes with the new
 * content. Absent bridge (harness mounts) renders nothing.
 */
export function McpSkillConsents(props: { serverName: string }) {
  const bridge = window.api?.mcp
  if (!bridge) return null
  const [items, { refetch }] = createResource(() => bridge.consents())
  onCleanup(bridge.onConsentsChanged(() => void refetch()))
  const [pending, setPending] = createSignal(false)
  const mine = () => (items() ?? []).filter((item) => item.serverName === props.serverName)
  const first = () => mine().filter((item) => item.state === "unapproved")
  const updated = () => mine().filter((item) => item.state === "changed")
  const decide = async (targets: McpSkillConsentItem[], decision: "allow" | "not-now") => {
    if (pending()) return
    setPending(true)
    try {
      // Each skill is decided against its own digest; one stale item never approves the others' new content.
      for (const item of targets) {
        const expected = await prepared(bridge, item)
        if (expected) await bridge.consentAct({ action: "decide", ref: item.ref, decision, ...expected })
      }
    } finally {
      setPending(false)
      void refetch()
    }
  }
  return (
    <>
      <Show when={first().length > 0}>
        <McpSkillConsentBar
          serverName={props.serverName}
          skills={first().map((item) => ({ name: item.name, description: item.description }))}
          pending={pending()}
          onDecide={(decision) => void decide(first(), decision)}
        />
      </Show>
      <For each={updated()}>
        {(item) => <UpdatedSkill bridge={bridge} item={item} pending={pending()} onDecide={(decision) => void decide([item], decision)} />}
      </For>
    </>
  )
}
