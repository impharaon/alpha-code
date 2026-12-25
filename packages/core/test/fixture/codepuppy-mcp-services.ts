// north-star:codepuppy-owned — what OpenCode 2.6.7's `Mcp.layer` needs beyond a suite's own config, bus, forms, integrations
// and credentials, for the Code Puppy suites that build that layer by hand (production gets the same from `Mcp.node`).
import { Flag } from "@opencode/core/flag"
import { KV } from "@opencode/core/kv"
import { McpPool } from "@opencode/core/mcp/pool"
import { McpTarget } from "@opencode/core/mcp/target"
import type { ConfigMCP } from "@opencode/schema/config/mcp"
import { AppNodeBuilder } from "@opencode/core/effect/app-node-builder"
import { httpFetch } from "@opencode/util/effect/app-node-platform"
import { LayerNode } from "@opencode/util/effect/layer-node"
import { Layer, Result } from "effect"
import { TestDatabase } from "../lib/database"
import { noIdentities } from "./identity"

/** Every flag at its default, without `Flag.testLayer`'s own `Config`, which would answer for the suite's. */
const flags = Layer.effect(Flag.Service, Flag.Service).pipe(Layer.provide(Flag.testLayer()))

/** The pool, KV, fetch, identities and flags of one process, with an empty database of its own. */
export const mcpServices = Layer.mergeAll(
  AppNodeBuilder.build(LayerNode.group([McpPool.node, KV.node, httpFetch]), [TestDatabase.replacement]),
  noIdentities,
  flags,
)

/** A server's config as the service hands it to `McpClient.connect` and `McpConnection.make`. */
export const mcpTarget = (config: typeof ConfigMCP.Server.Type, server = "p") => Result.getOrThrow(McpTarget.parse(server, config))

