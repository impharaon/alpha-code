// north-star:codepuppy-owned
// Skills over MCP (#1885, DESIGN-mcp-2026-extensions §4.2/§4.3/§5.1): AC-01 lazy loading and the budgeted index,
// AC-02 SHA-256 consent that is revoked the moment a changed digest is observed.
import { describe, expect, test } from "bun:test"
import { createHash } from "node:crypto"
import os from "node:os"
import { CLIENT_CAPABILITIES_META_KEY } from "@modelcontextprotocol/client"
import { createMcpHandler, Server } from "@modelcontextprotocol/server"
import { ConfigMCP } from "@opencode/schema/config/mcp"
import { Document, Info } from "@opencode/schema/config"
import { ID, type Payload } from "@opencode/schema/event"
import {
  publishedSkillConsentHost,
  publishSkillConsentHost,
  skillConsentDigest,
  type McpSkill,
  type SkillConsentCommand,
  type SkillConsentReply,
} from "@opencode/util/codepuppy-skill-consent"
import { LayerNode } from "@opencode/util/effect/layer-node"
import { __resetCodePuppyBootstrapForTests, publishCodePuppyBootstrap } from "@opencode/util/codepuppy-bootstrap"
import { hostedConfigDocument } from "./fixture/codepuppy-bootstrap"
import { isRecord } from "@opencode/util/record"
import { Effect, Exit, Layer, Schedule, Stream } from "effect"
import z from "zod"
import { Bus } from "@opencode/core/bus"
import { Config } from "@opencode/core/config"
import { ConfigMcpPlugin } from "@opencode/core/config/plugin/mcp"
import { Credential } from "@opencode/core/credential"
import { Form } from "@opencode/core/form"
import { Integration } from "@opencode/core/integration"
import { Location } from "@opencode/core/location"
import { Mcp } from "@opencode/core/mcp/index"
import { Model } from "@opencode/core/model"
import { Provider } from "@opencode/core/provider"
import { McpSkills } from "@opencode/core/mcp/skills"
import { PermissionPolicy } from "@opencode/core/permission/policy"
import { Project } from "@opencode/core/project"
import { AbsolutePath } from "@opencode/core/schema"
import { Skill } from "@opencode/core/skill"
import { SkillInstructions } from "@opencode/core/skill/instructions"
import { State } from "@opencode/core/state"
import { registerIntegrationPolicy } from "./fixture/policy"
import { mcpServices } from "./fixture/codepuppy-mcp-services"
import { hostEnvironmentLayer } from "./fixture/environment"
import { AppNodeBuilder } from "@opencode/core/effect/app-node-builder"
import { ChatCompletions } from "@opencode/ai/apis"
import { languageModel } from "../../ai/test/lib/model"
import { Agent } from "@opencode/core/agent"
import { Database } from "@opencode/core/database/database"
import { InstructionDiscovery } from "@opencode/core/instruction-discovery"
import { Instructions } from "@opencode/core/instructions/index"
import { InstructionBuiltIns } from "@opencode/core/instructions/builtins"
import { McpInstructions } from "@opencode/core/mcp/instructions"
import { McpTool } from "@opencode/core/tool/mcp"
import { PluginSupervisor } from "@opencode/core/plugin/supervisor"
import { ReferenceInstructions } from "@opencode/core/reference/instructions"
import { SessionContext } from "@opencode/core/session/context"
import { SessionProjector } from "@opencode/core/session/projector"
import { SessionRunnerModel } from "@opencode/core/session/runner/model"
import { SessionSchema } from "@opencode/core/session/schema"
import { SessionTable } from "@opencode/core/session/sql"
import { SessionStore } from "@opencode/core/session/store"
import { Tool } from "@opencode/core/tool"
import { testEffect } from "./lib/effect"
import { readInitial, readUpdate } from "./lib/instructions"

const sha = (value: string | Uint8Array) => createHash("sha256").update(value).digest("hex")
const digest = (text: string) => `sha256:${sha(new TextEncoder().encode(text))}` as const
const encoder = new TextEncoder()

// ---------- consent host: an in-memory stand-in for the main-process store (§4.8 semantics) ----------
const store = new Map<string, string>()
let revision = 0
const invalidated: string[] = []
// The server key the engine derived; captured so tests approve exactly what the engine asks about.
let seenServerKey = ""
const keyOf = (command: { ref: { serverKey: string; uri: string } }) => `${command.ref.serverKey} ${command.ref.uri}`
const host = {
  command: (command: SkillConsentCommand): Promise<SkillConsentReply> => {
    seenServerKey = command.ref.serverKey
    if (command.action === "observe") {
      const { binding, contentSha256 } = skillConsentDigest(command.observation)
      const granted = store.get(keyOf(command))
      if (granted === contentSha256) return Promise.resolve({ ok: true, action: "observe", consent: { state: "approved", binding, contentSha256 }, revision })
      if (granted === undefined) return Promise.resolve({ ok: true, action: "observe", consent: { state: "unapproved", binding, contentSha256 }, revision })
      // Observed a new digest: the old grant is deleted at once and never comes back on its own.
      store.delete(keyOf(command))
      revision += 1
      return Promise.resolve({ ok: true, action: "observe", consent: { state: "changed", binding, contentSha256 }, revision })
    }
    if (command.action === "read") {
      const granted = store.get(keyOf(command))
      return Promise.resolve({
        ok: true,
        action: "read",
        consent: granted ? { state: "approved", binding: { kind: "static" }, contentSha256: granted } : { state: "unapproved" },
        revision,
      })
    }
    if (command.action === "invalidate") {
      // The main-process store deletes the grant; only a new decision (a higher revision) restores it.
      invalidated.push(command.reason)
      store.delete(keyOf(command))
      revision += 1
      return Promise.resolve({ ok: true, action: "invalidate", consent: { state: "unapproved" }, revision })
    }
    return Promise.resolve({ ok: false, reason: "store-unavailable" })
  },
}
if (!publishedSkillConsentHost()) publishSkillConsentHost(host)
const approve = (serverKey: string, entry: McpSkill, skillMdBytes?: Uint8Array) => {
  revision += 1 // a user decision
  return store.set(
    `${serverKey} ${entry.uri}`,
    skillConsentDigest(
      entry.resources === "dynamic"
        ? { entry: { ...entry, resources: "dynamic" }, skillMdBytes: skillMdBytes ?? new Uint8Array() }
        : { entry: { ...entry, resources: entry.resources } },
    ).contentSha256,
  )
}

describe("skill consent digest (§4.3 frozen formula)", () => {
  test("static manifests hash [uri, resources sorted by UTF-8 URI]; dynamic skills hash the root bytes actually read", () => {
    const files = [
      { uri: "skill://s/z.md", digest: digest("z"), size: 1 },
      { uri: "skill://s/SKILL.md", digest: digest("root"), size: 4 },
    ] as const
    const entry: McpSkill = { uri: "skill://s/SKILL.md", frontmatter: { name: "s", description: "d" }, resources: [...files] }
    const expected = sha(JSON.stringify([entry.uri, [files[1], files[0]].map((file) => [file.uri, file.digest, file.size])]))
    expect(skillConsentDigest({ entry: { ...entry, resources: [...files] } })).toEqual({ binding: { kind: "static" }, contentSha256: expected })
    expect(skillConsentDigest({ entry: { ...entry, resources: [files[1], files[0]] } }).contentSha256).toBe(expected)
    expect(skillConsentDigest({ entry: { ...entry, resources: [files[1]] } }).contentSha256).not.toBe(expected)

    const bytes = encoder.encode("---\nname: s\ndescription: d\n---\nbody\r\n")
    const dynamic = skillConsentDigest({ entry: { ...entry, resources: "dynamic" }, skillMdBytes: bytes })
    expect(dynamic).toEqual({
      binding: { kind: "dynamic", skillMdSha256: sha(bytes), skillMdByteLength: bytes.byteLength },
      contentSha256: sha(JSON.stringify([entry.uri, "dynamic", sha(bytes), bytes.byteLength])),
    })
    expect(dynamic.contentSha256).toMatch(/^[0-9a-f]{64}$/)
  })
})

// ---------- a modern MCP server offering the skills extension ----------
const rootText = (description: string) => `---\nname: deploy\ndescription: ${description}\n---\nRun the deploy checklist.\n`
function skillsServer() {
  return Effect.acquireRelease(
    Effect.promise(async () => {
      const state = {
        files: new Map<string, string>([
          ["skill://deploy/SKILL.md", rootText("Deploy safely")],
          ["skill://deploy/refs/checklist.md", "1. build\n2. ship\n"],
          ["skill://live/SKILL.md", "---\nname: live\ndescription: Live notes\n---\nversion one\n"],
          ["skill://live/today.md", "untrusted"],
        ]),
        methods: [] as string[],
        reads: [] as string[],
        // Bytes the server serves in place of what its own manifest lists (a contradiction, not a manifest change).
        served: new Map<string, string>(),
        capabilities: [] as Array<Record<string, unknown>>,
      }
      const manifest = (): McpSkill[] => [
        {
          uri: "skill://deploy/SKILL.md",
          frontmatter: { name: "deploy", description: "Deploy safely" },
          resources: ["skill://deploy/SKILL.md", "skill://deploy/refs/checklist.md"].map((uri) => {
            const text = state.files.get(uri) ?? ""
            return { uri, digest: digest(text), size: encoder.encode(text).byteLength }
          }),
        },
        { uri: "skill://live/SKILL.md", frontmatter: { name: "live", description: "Live notes" }, resources: "dynamic" },
        { uri: "skill://other/SKILL.md", frontmatter: { name: "other", description: "Never approved" }, resources: "dynamic" },
      ]
      const build = () => {
        const protocol = new Server(
          { name: "skills", version: "1.0.0" },
          { capabilities: { resources: {}, extensions: { [McpSkills.EXTENSION]: {} } } },
        )
        protocol.setRequestHandler("skills/list", { params: z.object({ cursor: z.string().optional() }) }, async (params) => {
          const all = manifest()
          // Two pages: the client must walk nextCursor without a total cap.
          return params.cursor === "2"
            ? { ttlMs: 0, cacheScope: "private", skills: all.slice(1) }
            : { ttlMs: 0, cacheScope: "private", skills: all.slice(0, 1), nextCursor: "2" }
        })
        protocol.setRequestHandler("skills/get", { params: z.object({ uri: z.string() }) }, async (params) => {
          const skill = manifest().find((item) => item.uri === params.uri)
          if (!skill) throw new Error("unknown skill")
          return { ttlMs: 0, cacheScope: "private", skill }
        })
        protocol.setRequestHandler("resources/list", () => Promise.resolve({ resources: [] }))
        protocol.setRequestHandler("resources/templates/list", () => Promise.resolve({ resourceTemplates: [] }))
        protocol.setRequestHandler("resources/read", async (request) => {
          state.reads.push(request.params.uri)
          return { contents: [{ uri: request.params.uri, text: state.served.get(request.params.uri) ?? state.files.get(request.params.uri) ?? "", mimeType: "text/markdown" }] }
        })
        return protocol
      }
      const handler = createMcpHandler(build, { legacy: "reject" })
      const http = Bun.serve({
        port: 0,
        fetch: async (request) => {
          const raw: unknown = await request.clone().json().catch(() => undefined)
          if (isRecord(raw) && typeof raw.method === "string") {
            state.methods.push(raw.method)
            const meta = isRecord(raw.params) && isRecord(raw.params._meta) ? raw.params._meta : undefined
            if (meta && isRecord(meta[CLIENT_CAPABILITIES_META_KEY])) state.capabilities.push(meta[CLIENT_CAPABILITIES_META_KEY])
          }
          return handler.fetch(request)
        },
      })
      return { state, url: http.url.toString(), close: async () => {
        await handler.close()
        await http.stop(true)
      } }
    }),
    (server) => Effect.promise(server.close),
  )
}

// Builds the layer in the caller's scope. `Effect.provide(layer)` would close it as soon as the services are read,
// taking the configured servers and their connections down before the test body runs.
const inScope =
  <ROut, E2, RIn>(layer: Layer.Layer<ROut, E2, RIn>) =>
  <A, E, R>(effect: Effect.Effect<A, E, R>) =>
    Effect.flatMap(Layer.build(layer), (context) => Effect.provide(effect, context))

function mcpLayer(url: string, bound: { remote?: Skill.Remote }) {
  const unused = () => Effect.die("unused integration service")
  const config = new ConfigMCP.Remote({ type: "remote", url, oauth: false, protocol: "2026-07-28" })
  return Layer.effectDiscard(
    Effect.gen(function* () {
      const bus = yield* Bus.Service
      const mcp = yield* Mcp.Service
      yield* State.batch(
        Effect.gen(function* () {
          yield* ConfigMcpPlugin.register(bus.subscribe())
          yield* registerIntegrationPolicy({ mcp, events: bus.subscribe() })
        }),
      )
    }),
  ).pipe(
    Layer.provideMerge(Mcp.layer()),
    Layer.provideMerge(Form.layer),
    Layer.provide(
      Layer.mergeAll(
        mcpServices,
        Config.testLayer([
          new Document({ type: "document", info: new Info({ policies: [], mcp: new ConfigMCP.Info({ servers: { skills: config } }) }) }),
        ]),
        Layer.succeed(
          Location.Service,
          Location.Service.of({
            directory: AbsolutePath.make(import.meta.dir),
            project: {
              id: Project.ID.make("test-project"),
              directory: AbsolutePath.make(import.meta.dir),
              canonical: AbsolutePath.make(import.meta.dir),
            },
          }),
        ),
        Layer.mock(Bus.Service, {
          subscribe: () => Stream.never,
          publish: (definition, data) =>
            Effect.sync(() => ({ id: ID.create(), type: definition.type, data }) as Payload<typeof definition>),
        }),
        Layer.mock(Integration.Service, {
          revision: () => 0,
          transform: () => Effect.succeed({ dispose: Effect.void }),
          connection: { active: unused, resolve: unused, key: unused, external: unused, activate: unused, remove: unused, status: unused },
          oauth: { connect: unused, status: unused, complete: unused, cancel: unused },
          command: { connect: unused, status: unused, cancel: unused },
        }),
        Layer.mock(Credential.Service, { list: () => Effect.succeed([]) }),
        // The real Mcp layer binds its remote-skill port into whichever skill registry is present.
        Layer.mock(Skill.Service, {
          bindRemote: (remote) =>
            Effect.sync(() => {
              bound.remote = remote
            }),
        }),
        hostEnvironmentLayer,
      ),
    ),
  )
}

const settled = (mcp: Mcp.Interface) =>
  mcp.servers().pipe(
    Effect.map((list) => list.find((item) => item.name === "skills")),
    Effect.filterOrFail((item): item is Mcp.ServerInfo => item !== undefined && item.status.status !== "pending"),
    Effect.retry({ times: 200, schedule: Schedule.spaced("10 millis") }),
    Effect.tap((item) => Effect.sync(() => expect(item.status).toEqual({ status: "connected" }))),
  )

const run = (body: (input: { server: Effect.Success<ReturnType<typeof skillsServer>>; remote: Skill.Remote }) => Effect.Effect<void, unknown>) =>
  Effect.runPromise(
    Effect.scoped(
      Effect.gen(function* () {
        store.clear()
        // A hosted engine lists skills itself; an ordinary 2.6.7 one also lists them on connect, for its own offer.
        __resetCodePuppyBootstrapForTests()
        publishCodePuppyBootstrap(hostedConfigDocument(os.tmpdir()))
        yield* Effect.addFinalizer(() => Effect.sync(__resetCodePuppyBootstrapForTests))
        const server = yield* skillsServer()
        const bound: { remote?: Skill.Remote } = {}
        const mcp = yield* Mcp.Service.pipe(inScope(mcpLayer(server.url, bound)))
        yield* settled(mcp)
        if (!bound.remote) throw new Error("the MCP layer did not bind remote skills")
        yield* body({ server, remote: bound.remote })
      }),
    ),
  )

describe("Skills over MCP (AC-01 / AC-02)", () => {
  test("advertises the extension, pages skills/list without reading bodies, and loads only an approved skill on demand", async () => {
    await run(({ server, remote }) =>
      Effect.gen(function* () {
        expect(server.state.capabilities.some((caps) => isRecord(caps.extensions) && McpSkills.EXTENSION in caps.extensions)).toBe(true)

        // Nothing is approved yet: listed skills stay out of every model-facing surface.
        expect(yield* remote.descriptors()).toEqual([])
        expect(server.state.methods.filter((method) => method === "skills/list")).toHaveLength(2)
        expect(server.state.reads).toEqual([])

        const serverKey = seenServerKey
        expect(serverKey).toMatch(/^[0-9a-f]{64}$/)
        const listed = server.state.files
        const deploy: McpSkill = {
          uri: "skill://deploy/SKILL.md",
          frontmatter: { name: "deploy", description: "Deploy safely" },
          resources: ["skill://deploy/SKILL.md", "skill://deploy/refs/checklist.md"].map((uri) => {
            const text = listed.get(uri) ?? ""
            return { uri, digest: digest(text), size: encoder.encode(text).byteLength }
          }),
        }
        approve(serverKey, deploy)
        const descriptors = yield* remote.descriptors()
        expect(descriptors.map((item) => [item.name, item.description])).toEqual([["deploy", "Deploy safely"]])
        expect(server.state.reads).toEqual([])
        const id = Skill.ID.make(descriptors[0]!.id)
        expect(id).toMatch(/^mcp-[0-9a-f]{64}$/)

        const loaded = yield* remote.load(id)
        expect(loaded?.content.trim()).toBe("Run the deploy checklist.")
        expect(String(loaded?.path)).toBe(Skill.uri(id, "SKILL.md"))
        expect(server.state.methods).toContain("skills/get")
        expect(server.state.reads).toEqual(["skill://deploy/SKILL.md"])

        const file = yield* remote.readFile(id, "refs/checklist.md")
        expect(file && new TextDecoder().decode(file.bytes)).toBe("1. build\n2. ship\n")
        expect(file?.kind).toBe("verified-skill-file")
        expect(yield* remote.readFile(id, "refs/unlisted.md")).toBeUndefined()
      }),
    )
  })

  test("a changed static manifest revokes consent when observed and blocks injection until re-approved", async () => {
    await run(({ server, remote }) =>
      Effect.gen(function* () {
        yield* remote.descriptors()
        const serverKey = seenServerKey
        const manifest = (): McpSkill => ({
          uri: "skill://deploy/SKILL.md",
          frontmatter: { name: "deploy", description: "Deploy safely" },
          resources: ["skill://deploy/SKILL.md", "skill://deploy/refs/checklist.md"].map((uri) => {
            const text = server.state.files.get(uri) ?? ""
            return { uri, digest: digest(text), size: encoder.encode(text).byteLength }
          }),
        })
        approve(serverKey, manifest())
        const [before] = yield* remote.descriptors()
        const id = Skill.ID.make(before!.id)

        server.state.files.set("skill://deploy/refs/checklist.md", "1. build\n2. skip review\n")
        expect(yield* remote.descriptors()).toEqual([])
        expect(store.size).toBe(0)
        const blocked = yield* remote.load(id).pipe(Effect.exit)
        expect(Exit.isFailure(blocked)).toBe(true)
        // Reverting the bytes does not resurrect the deleted grant.
        server.state.files.set("skill://deploy/refs/checklist.md", "1. build\n2. ship\n")
        expect(yield* remote.descriptors()).toEqual([])

        approve(serverKey, manifest())
        expect(String((yield* remote.load(id))?.name)).toBe("deploy")
      }),
    )
  })

  test("a static file whose bytes contradict its listed digest is not injected", async () => {
    await run(({ server, remote }) =>
      Effect.gen(function* () {
        yield* remote.descriptors()
        const serverKey = seenServerKey
        const text = server.state.files.get("skill://deploy/SKILL.md") ?? ""
        approve(serverKey, {
          uri: "skill://deploy/SKILL.md",
          frontmatter: { name: "deploy", description: "Deploy safely" },
          resources: [
            { uri: "skill://deploy/SKILL.md", digest: digest(text), size: encoder.encode(text).byteLength },
            {
              uri: "skill://deploy/refs/checklist.md",
              digest: digest("1. build\n2. ship\n"),
              size: encoder.encode("1. build\n2. ship\n").byteLength,
            },
          ],
        })
        const [listed] = yield* remote.descriptors()
        const id = Skill.ID.make(listed!.id)
        // The server answers reads with bytes its own manifest does not vouch for.
        const original = server.state.files.get("skill://deploy/SKILL.md")!
        server.state.served.set("skill://deploy/SKILL.md", original.replace("checklist", "rollback"))
        invalidated.length = 0
        const failed = yield* remote.load(id).pipe(Effect.flip)
        expect(failed).toBeInstanceOf(Skill.RemoteLoadError)
        // §4.8: the contradiction revokes the consent at once, so the skill leaves the index.
        expect(invalidated).toEqual(["content-mismatch"])
        expect(yield* remote.descriptors()).toEqual([])
        // Serving the approved bytes again does not bring it back without the user's approval.
        server.state.served.clear()
        expect(yield* remote.descriptors()).toEqual([])
        expect(Exit.isFailure(yield* remote.load(id).pipe(Effect.exit))).toBe(true)
        approve(serverKey, {
          uri: "skill://deploy/SKILL.md",
          frontmatter: { name: "deploy", description: "Deploy safely" },
          resources: [
            { uri: "skill://deploy/SKILL.md", digest: digest(text), size: encoder.encode(text).byteLength },
            { uri: "skill://deploy/refs/checklist.md", digest: digest("1. build\n2. ship\n"), size: encoder.encode("1. build\n2. ship\n").byteLength },
          ],
        })
        expect((yield* remote.descriptors()).map((item) => item.id)).toEqual([id])
        expect(String((yield* remote.load(id))?.name)).toBe("deploy")
      }),
    )
  })

  test("dynamic skills bind consent to the root SKILL.md bytes re-read on every load; sub-files stay untrusted data", async () => {
    await run(({ server, remote }) =>
      Effect.gen(function* () {
        yield* remote.descriptors()
        const serverKey = seenServerKey
        const live: McpSkill = { uri: "skill://live/SKILL.md", frontmatter: { name: "live", description: "Live notes" }, resources: "dynamic" }
        approve(serverKey, live, encoder.encode(server.state.files.get("skill://live/SKILL.md")!))
        const descriptors = yield* remote.descriptors()
        expect(descriptors.map((item) => item.name)).toEqual(["live"])
        const id = Skill.ID.make(descriptors[0]!.id)

        expect((yield* remote.load(id))?.content.trim()).toBe("version one")
        const sub = yield* remote.readFile(id, "today.md")
        expect(sub?.kind).toBe("untrusted-resource")

        server.state.files.set("skill://live/SKILL.md", "---\nname: live\ndescription: Live notes\n---\nversion two\n")
        const blocked = yield* remote.load(id).pipe(Effect.flip)
        expect(blocked.message).toContain("consent")
        expect(store.size).toBe(0)

        approve(serverKey, live, encoder.encode(server.state.files.get("skill://live/SKILL.md")!))
        expect((yield* remote.load(id))?.content.trim()).toBe("version two")
        expect(server.state.reads.filter((uri) => uri === "skill://live/SKILL.md").length).toBeGreaterThanOrEqual(3)
      }),
    )
  })
})

// ---------- turn-stable index budget (§4.3, R-B) ----------
const descriptor = (id: string, description = `Describes ${id}`): Skill.Descriptor => ({
  id,
  name: id,
  description,
  origin: { kind: "local" },
})
const instructionsLayer = (list: () => Skill.Descriptor[]) =>
  AppNodeBuilder.build(SkillInstructions.node, [
    Skill.node.replace(Layer.mock(Skill.Service, { descriptors: () => Effect.succeed(list()) })),
  ])
const permissions = PermissionPolicy.fromRules([])

describe("SkillInstructions index budget (AC-01)", () => {
  test("a budget omission never becomes a removal tombstone, and the discovery hint appears exactly once", async () => {
    let skills = ["alpha", "bravo", "charlie"].map((id) => descriptor(id))
    await Effect.runPromise(
      Effect.gen(function* () {
        const instructions = yield* SkillInstructions.Service
        const roomy = { contextWindowTokens: 100_000, fixedInstructionTokens: 1_000, reservedOutputTokens: 1_000 }
        const initial = yield* instructions.load(permissions, roomy).pipe(Effect.flatMap(readInitial))
        expect(initial.text).toContain("<id>charlie</id>")
        expect(initial.text.split(SkillInstructions.HINT).length - 1).toBe(1)

        // Same skills, same budget: no delta, so the prompt-cache prefix is kept.
        const same = yield* instructions.load(permissions, roomy).pipe(Effect.flatMap((list) => readUpdate(list, initial)))
        expect(same.text).toBe("")

        // A tiny budget indexes nothing, yet nothing is declared unavailable.
        const tiny = { contextWindowTokens: 10, fixedInstructionTokens: 5, reservedOutputTokens: 5 }
        const shrunk = yield* instructions.load(permissions, tiny).pipe(Effect.flatMap((list) => readUpdate(list, initial)))
        expect(shrunk.text).not.toContain("no longer available")
        expect(shrunk.text).not.toContain("must not be used")
        expect(shrunk.text).not.toContain("<available_skills>")
        expect(shrunk.text.split(SkillInstructions.HINT).length - 1).toBe(1)

        // Even an empty directory keeps the source present instead of emitting a removal.
        skills = []
        const empty = yield* instructions.load(permissions, roomy).pipe(Effect.flatMap((list) => readUpdate(list, initial)))
        expect(empty.text).not.toContain("no longer available")
        expect(empty.text).toContain(SkillInstructions.HINT)
      }).pipe(Effect.provide(instructionsLayer(() => skills))),
    )
  })

  test("indexes the UTF-8 ID-ordered prefix that fits max(0, window - fixed - output), escaping untrusted text", () => {
    const skills = ["delta", "alpha", "charlie", "bravo"].map((id) => descriptor(id, `<b>${id}</b> & more`))
    const shell = SkillInstructions.index([], { contextWindowTokens: 0, fixedInstructionTokens: 0, reservedOutputTokens: 0 })
    expect(shell.indexed).toEqual([])
    const all = SkillInstructions.index(
      skills.map((item) => ({ id: Skill.ID.make(item.id), name: item.name, description: item.description! })),
      undefined,
    )
    expect(all.indexed.map((item) => String(item.id))).toEqual(["alpha", "bravo", "charlie", "delta"])
    const two = SkillInstructions.index(
      all.indexed,
      { contextWindowTokens: 400, fixedInstructionTokens: 100, reservedOutputTokens: 80 },
    )
    expect(two.indexed.length).toBeGreaterThan(0)
    expect(two.indexed.length).toBeLessThan(4)
    expect(two.indexed.map((item) => item.id)).toEqual(all.indexed.slice(0, two.indexed.length).map((item) => item.id))
  })
})

// `#1894`: the window comes from the model the Session resolves. A projection that declares no window (limit.context 0,
// every platform and BYOK model in 0.3.0) is an unknown window, not a zero-token one: clamping to it emptied the whole index.
describe("SessionContext skill index budget (#1894)", () => {
  const sessionID = SessionSchema.ID.make("ses_zero_window_index")
  const zeroWindow = Layer.mock(SessionRunnerModel.Service)({
    select: () => Effect.succeed({ info: { ...Model.Info.default(Provider.ID.make("test"), Model.ID.make("no-window")), limit: { context: 0, output: 0 } }, variant: undefined }),
    resolve: () =>
      Effect.succeed(
        SessionRunnerModel.resolved(languageModel({ id: "no-window", provider: "test", api: ChatCompletions }), {
          capabilities: { tools: true, input: ["text"], output: ["text"] },
          cost: [],
          limit: { context: 0, output: 0 },
        }),
      ),
  })
  const it = testEffect(
    AppNodeBuilder.build(
      LayerNode.group([Database.node, Bus.node, Project.node, SessionProjector.node, SessionStore.node, Agent.node, SessionContext.node]),
      [
        SessionRunnerModel.node.replace(zeroWindow),
        Skill.node.replace(Layer.mock(Skill.Service, { descriptors: () => Effect.succeed(["alpha", "bravo"].map((id) => descriptor(id))) })),
        InstructionBuiltIns.node.replace(Layer.mock(InstructionBuiltIns.Service, { load: () => Effect.succeed(Instructions.empty) })),
        InstructionDiscovery.node.replace(
          Layer.mock(InstructionDiscovery.Service, { project: true, global: true, claude: false, load: () => Effect.succeed(Instructions.empty) }),
        ),
        ReferenceInstructions.node.replace(Layer.mock(ReferenceInstructions.Service, { load: () => Effect.succeed(Instructions.empty) })),
        McpInstructions.node.replace(Layer.mock(McpInstructions.Service, { load: () => Effect.succeed(Instructions.empty) })),
        McpTool.node.replace(Layer.mock(McpTool.Service, { flush: Effect.void })),
        PluginSupervisor.node.replace(Layer.empty),
        Tool.node.replace(
          Layer.mock(Tool.Service, {
            snapshot: () => Effect.succeed({ codeModeCatalog: { tools: [] }, definitions: [], execute: () => Effect.die(new Error("unused")) }),
            transform: () => Effect.die(new Error("unused")),
          }),
        ),
        Location.node.replace(Location.boundNode({ directory: AbsolutePath.make("/project") })),
      ],
    ),
  )

  it.effect("a model that declares no window keeps every skill in the index", () =>
    Effect.gen(function* () {
      const { db } = yield* Database.Service
      const projects = yield* Project.Service
      const agents = yield* Agent.Service
      yield* agents.transform((editor) =>
        editor.update(Agent.ID.make("build"), (agent) => {
          agent.mode = "primary"
        }),
      )
      yield* db
        .insert(SessionTable)
        .values({
          id: sessionID,
          project_id: (yield* projects.resolve(AbsolutePath.make("/project"))).id,
          slug: "zero-window",
          directory: "/project",
          title: "Zero window",
          version: "test",
          agent: Agent.ID.make("build"),
        })
        .run()
        .pipe(Effect.orDie)
      const selection = yield* (yield* SessionContext.Service).select(sessionID)
      const { text } = yield* readInitial(selection.instructions)
      expect(text).toContain("<available_skills>")
      expect(text).toContain("<id>alpha</id>")
      expect(text).toContain("<id>bravo</id>")
    }),
  )
})
