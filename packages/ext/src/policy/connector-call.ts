// What a connector does beside a call — the view it has for the result, the task it goes on with — is told by that very
// call. `state.metadata.codepuppyCall` names it on the step, and on each row of a script's step, whose rows have no id of
// their own. With a view it also keeps what the view is given: the view opens from this again when the chat is old.
// Written before the result is masked, so what it keeps is masked like the result.
import type { McpLocationRuntime } from "../../../util/src/codepuppy-mcp-runtime"
import type { ToolFacts } from "./identity"

export const CONNECTOR_CALL_KEY = "codepuppyCall"

export type ConnectorCall = {
  /** What the call is called by whoever asks about it: the owner of its task, the row of a script. */
  id: string
  /** The connector and its tool. The row of a script names them only as the script wrote them. */
  connector: string
  tool: string
  view?: { serverKey: string; resourceUri: string }
  /** The part of a `CallToolResult` the view gets. */
  result?: { content: { type: "text"; text: string }[]; structuredContent?: Record<string, unknown> }
}

type Result = { output?: unknown; content?: unknown; metadata?: Record<string, unknown> } & Record<string, unknown>

const texts = (content: unknown) =>
  typeof content === "string"
    ? [{ type: "text" as const, text: content }]
    : (Array.isArray(content) ? content : []).flatMap((part) => (part?.type === "text" && typeof part.text === "string" ? [{ type: "text" as const, text: part.text }] : []))

/** `execute.after` body. Only a connector's call has it, whatever a tool says of itself. */
export async function attachConnectorCall(
  event: { id: string } & ({ status: "completed"; result: Result } | { status: "error" }),
  facts: Pick<ToolFacts, "identity"> | undefined,
  runtime: { apps: Pick<McpLocationRuntime["apps"], "toolView"> } | undefined,
) {
  if (event.status !== "completed") return
  const { [CONNECTOR_CALL_KEY]: claimed, ...metadata } = event.result.metadata ?? {}
  if (facts?.identity.source !== "mcp") {
    if (claimed !== undefined) event.result = { ...event.result, metadata }
    return
  }
  // A view nobody can name now is none: the result is the user's either way.
  const { origin: connector, name: tool } = facts.identity
  const view = await runtime?.apps.toolView(connector, tool).catch(() => undefined)
  const output = event.result.output
  const structured = typeof output === "object" && output !== null && !Array.isArray(output) ? { structuredContent: output as Record<string, unknown> } : {}
  const call: ConnectorCall = { id: event.id, connector, tool, ...(view ? { view, result: { content: texts(event.result.content), ...structured } } : {}) }
  event.result = { ...event.result, metadata: { ...metadata, [CONNECTOR_CALL_KEY]: call } }
}
