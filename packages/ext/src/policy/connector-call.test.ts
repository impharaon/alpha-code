import { expect, test } from "bun:test"
import { attachConnectorCall } from "./connector-call"
import type { ToolFacts } from "./identity"

const VIEW = { serverKey: "sha256:key", resourceUri: "ui://stand-in/chart" as const }
const facts = (source: "mcp" | "plugin") => ({ identity: { source, origin: source === "mcp" ? "standin" : "", name: "chart" } }) as Pick<ToolFacts, "identity">
/** The connections of a folder, one tool of which has a view. */
const runtime = { apps: { toolView: async (server: string, tool: string) => (server === "standin" && tool === "chart" ? VIEW : undefined) } }
const done = (result: Record<string, unknown>) => ({ id: "call_1", status: "completed" as const, result })

test("a connector's call is named on its step, with what its view is given", async () => {
  const event = done({
    output: { points: [1, 2] },
    content: [{ type: "text", text: "two points" }, { type: "file", uri: "data:image/png;base64,AA==", mime: "image/png" }],
    metadata: { other: true },
  })
  await attachConnectorCall(event, facts("mcp"), runtime)
  expect(event.result.metadata).toEqual({
    other: true,
    codepuppyCall: { id: "call_1", connector: "standin", tool: "chart", view: VIEW, result: { content: [{ type: "text", text: "two points" }], structuredContent: { points: [1, 2] } } },
  })
})

test("without a view only the call is named, and a connection that is gone names none", async () => {
  const other = done({ output: "text", content: "text" })
  await attachConnectorCall(other, { identity: { ...facts("mcp").identity, name: "note" } } as never, runtime)
  expect(other.result.metadata).toEqual({ codepuppyCall: { id: "call_1", connector: "standin", tool: "note" } })
  for (const gone of [undefined, { apps: { toolView: () => Promise.reject(new Error("closed")) } }]) {
    const event = done({ output: "text" })
    await attachConnectorCall(event, facts("mcp"), gone)
    expect(event.result.metadata).toEqual({ codepuppyCall: { id: "call_1", connector: "standin", tool: "chart" } })
  }
})

test("text the connector answers is no structured result", async () => {
  for (const output of ["text", null, ["a"], 3]) {
    const event = done({ output, content: "text" })
    await attachConnectorCall(event, facts("mcp"), runtime)
    expect((event.result.metadata as { codepuppyCall: { result: object } }).codepuppyCall.result).toEqual({ content: [{ type: "text", text: "text" }] })
  }
})

test("no other tool can name a connector's call or a view", async () => {
  const claims = done({ output: "text", metadata: { mine: 1, codepuppyCall: { id: "call_9", view: VIEW } } })
  await attachConnectorCall(claims, facts("plugin"), runtime)
  expect(claims.result.metadata).toEqual({ mine: 1 })
  const unknown = done({ output: "text", metadata: { codepuppyCall: { id: "call_9" } } })
  await attachConnectorCall(unknown, undefined, runtime)
  expect(unknown.result.metadata).toEqual({})
  const quiet = done({ output: "text" })
  await attachConnectorCall(quiet, facts("plugin"), runtime)
  expect(quiet.result).toEqual({ output: "text" })
})
