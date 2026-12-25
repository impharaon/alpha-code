import fs from "fs/promises"
import path from "path"
import { describe, expect } from "bun:test"
import { Effect, Layer } from "effect"
import { AppNodeBuilder } from "@opencode/core/effect/app-node-builder"
import { LayerNode } from "@opencode/util/effect/layer-node"
import { Permission } from "@opencode/core/permission"
import { AbsolutePath } from "@opencode/core/schema"
import { Session } from "@opencode/core/session"
import { Skill } from "@opencode/core/skill"
import { Config } from "@opencode/core/config"
import { Bus } from "@opencode/core/bus"
import { SkillTool } from "@opencode/core/tool/plugin/skill"
import { Tool } from "@opencode/core/tool"
import { Location } from "@opencode/core/location"
import { tempLocationLayer } from "./fixture/location"
import { tmpdirScoped } from "./fixture/tmpdir"
import { Image } from "@opencode/core/image"
import { it } from "./lib/effect"
import { imagePassthrough } from "./lib/image"
import { permissionLayer } from "./lib/permission"
import { makeLocationNode } from "@opencode/util/effect/app-node"
import { FSUtil } from "@opencode/util/fs-util"
import { toolIdentity, executeTool, registerToolPlugin, toolDefinitions, toolNodeReplacements } from "./lib/tool"
import { registerIntegrationPolicy, setOrganizationPolicy } from "./fixture/policy"

const skillToolNode = makeLocationNode({
  name: "test/skill-tool-plugin",
  layer: Layer.effectDiscard(registerToolPlugin(SkillTool.Plugin)),
  deps: [Tool.node, FSUtil.node, Skill.node, Permission.node],
})

const sessionID = Session.ID.make("ses_skill_tool_test")

describe("SkillTool", () => {
  it.effect("refuses a policy-blocked skill before authorization or content preparation", () =>
    Effect.gen(function* () {
      const skills = yield* Skill.Service
      const tools = yield* Tool.Service
      // This path does not exist; an attempted content scan would fail the test.
      yield* skills.transform((editor) =>
        editor.add(
          Skill.Info.make({
            id: Skill.ID.make("private"),
            name: Skill.Name.make("Private"),
            path: AbsolutePath.make("/unavailable/private/SKILL.md"),
            content: "Private instructions",
          }),
        ),
      )
      yield* setOrganizationPolicy([{ action: "integration.use", resource: "skill:private", effect: "deny" }])
      yield* registerIntegrationPolicy({ skill: skills })
      expect(
        yield* executeTool(tools, {
          sessionID,
          ...toolIdentity,
          call: { type: "tool-call", id: "call-policy-denied-skill", name: "skill", input: { id: "private" } },
        }),
      ).toEqual({ status: "error", error: { type: "tool.execution", message: "Unable to load skill private" } })
    }).pipe(
      Effect.provide(
        AppNodeBuilder.build(LayerNode.group([Tool.node, skillToolNode, Skill.node, Config.node, Bus.node]), [
          Location.node.replace(tempLocationLayer), // codepuppy(#1885): SkillTool now builds under Tool's Location (ADR-051)
          Config.node.replace(Config.testLayer()),
          Permission.node.replace(permissionLayer({ assert: () => Effect.die("Blocked skill reached authorization") })),
          Image.node.replace(imagePassthrough),
        ]),
      ),
    ),
  )

  it.live("lists available skills, authorizes the selected ID, and loads model-facing content", () =>
    tmpdirScoped().pipe(
      Effect.flatMap((tmp) =>
        Effect.gen(function* () {
          const directory = path.join(tmp.path, "effect")
          const location = path.join(directory, "SKILL.md")
          const reference = path.join(directory, "reference.md")
          yield* Effect.promise(() => fs.mkdir(directory, { recursive: true }))
          yield* Effect.promise(() =>
            Promise.all([fs.writeFile(location, "unused"), fs.writeFile(reference, "reference")]),
          )

          const info: Skill.Info = {
            id: Skill.ID.make("effect"),
            name: Skill.Name.make("Effect"),
            description: "Use Effect",
            path: AbsolutePath.make(location),
            content: "# Effect\n\nGuidance",
          }
          let current = [info]
          const assertions: Permission.AssertInput[] = []
          let deny = false
          const permission = permissionLayer({
            assert: (input) =>
              Effect.sync(() => assertions.push(input)).pipe(
                Effect.andThen(
                  deny
                    ? Effect.fail(
                        new Permission.BlockedError({
                          rules: [],
                          permission: input.action,
                          resources: input.resources,
                          reason: "Blocked by Acme's policy",
                        }),
                      )
                    : Effect.void,
                ),
              ),
          })
          const skills = Layer.mock(Skill.Service, {
            get: (id) => Effect.succeed(current.find((skill) => skill.id === id)),
            load: (id) => Effect.succeed(current.find((skill) => skill.id === id)),
            describe: (id) => {
              const found = current.find((skill) => skill.id === id)
              return Effect.succeed(found && Skill.describeLocal(found))
            },
            resolve: (id) => Effect.succeed(current.find((skill) => skill.id === id)),
            instructions: (id) => Effect.succeed(current.find((skill) => skill.id === id)?.content ?? ""),
            files: () => Effect.undefined,
            approval: (id) => Effect.succeed({ resources: [id], save: [id] }),
            list: () => Effect.succeed(current),
          })
          const skillToolLayer = AppNodeBuilder.build(LayerNode.group([Tool.node, skillToolNode]), [
            Location.node.replace(tempLocationLayer), // codepuppy(#1885)
            ...toolNodeReplacements(permission),
            Skill.node.replace(skills),
          ])

          return yield* Effect.gen(function* () {
            const registry = yield* Tool.Service
            expect((yield* toolDefinitions(registry))[0]).toMatchObject({
              name: "skill",
              description: SkillTool.description,
            })
            expect(
              yield* executeTool(registry, {
                sessionID,
                ...toolIdentity,
                call: { type: "tool-call", id: "call-skill", name: "skill", input: { id: "effect" } },
              }),
            ).toMatchObject({
              status: "completed",
              content: [{ type: "text", text: Skill.toModelOutput(info, [reference]) }],
            })
            expect(Skill.toModelOutput(info, [reference])).toContain(`Base directory for this skill: ${directory}`)
            expect(
              yield* executeTool(registry, {
                sessionID,
                ...toolIdentity,
                call: { type: "tool-call", id: "call-skill-overflow", name: "skill", input: { id: "effect" } },
              }),
            ).toEqual({
              status: "completed",
              output: { directory, content: Skill.toModelOutput(info, [reference]) },
              content: [{ type: "text", text: Skill.toModelOutput(info, [reference]) }],
              metadata: { name: "Effect", directory },
            })
            expect(assertions).toMatchObject([
              { sessionID, action: "skill", resources: ["effect"], save: ["effect"] },
              { sessionID, action: "skill", resources: ["effect"], save: ["effect"] },
            ])
            expect(
              yield* executeTool(registry, {
                sessionID,
                ...toolIdentity,
                call: { type: "tool-call", id: "call-missing-skill", name: "skill", input: { id: "missing" } },
              }),
            ).toEqual({
              status: "error",
              error: { type: "tool.execution", message: "Unable to load skill missing" },
            })
            deny = true
            const deniedCall = {
              sessionID,
              ...toolIdentity,
              call: { type: "tool-call" as const, id: "call-denied-skill", name: "skill", input: { id: "effect" } },
            }
            expect(yield* executeTool(registry, deniedCall)).toEqual({
              status: "error",
              error: { type: "permission.rejected", message: "Blocked by Acme's policy" },
            })
            const denied = yield* registry.snapshot().pipe(
              Effect.flatMap((tools) => tools.execute(deniedCall)),
              Effect.flip,
            )
            expect(denied.message).toBe("Blocked by Acme's policy")
            deny = false
            const flat = Skill.Info.make({
              id: Skill.ID.make("public"),
              name: Skill.Name.make("Public"),
              description: "Public guidance",
              path: AbsolutePath.make(path.join(tmp.path, "public.md")),
              content: "Public",
            })
            yield* Effect.promise(() =>
              Promise.all([
                fs.writeFile(flat.path, "public"),
                fs.writeFile(path.join(tmp.path, "secret.md"), "secret"),
              ]),
            )
            current = [flat]
            expect(
              yield* executeTool(registry, {
                sessionID,
                ...toolIdentity,
                call: { type: "tool-call", id: "call-flat-skill", name: "skill", input: { id: "public" } },
              }),
            ).toMatchObject({
              status: "completed",
              content: [{ type: "text", text: Skill.toModelOutput(flat, []) }],
            })
          }).pipe(Effect.provide(skillToolLayer))
        }),
      ),
    ),
  )

  // codepuppy(#1885, AC-01): a direct /skill invocation resolves through Skill.get, so an approved remote skill must
  // load there exactly as it does through the skill tool; an unavailable one is simply not found.
  it.effect("Skill.get loads an approved remote skill on demand and reports an unavailable one as not found", () =>
    Effect.gen(function* () {
      const skills = yield* Skill.Service
      const remoteID = Skill.ID.make("mcp-approved")
      const loads: string[] = []
      yield* skills.bindRemote({
        descriptors: () => Effect.succeed([]),
        load: (id) =>
          Effect.suspend(() => {
            loads.push(id)
            return id === remoteID
              ? Effect.succeed(
                  Skill.Info.make({
                    id,
                    name: Skill.Name.make("Remote"),
                    path: AbsolutePath.make(Skill.uri(id, "SKILL.md")),
                    content: "Remote instructions",
                  }),
                )
              : Effect.fail(new Skill.RemoteLoadError({ message: "Remote skill is not approved" }))
          }),
        readFile: () => Effect.undefined,
      })
      expect((yield* skills.get(remoteID))?.content).toBe("Remote instructions")
      expect(yield* skills.get(Skill.ID.make("mcp-revoked"))).toBeUndefined()
      expect(loads).toEqual([remoteID, "mcp-revoked"])
    }).pipe(
      Effect.provide(
        AppNodeBuilder.build(LayerNode.group([Skill.node, Config.node, Bus.node]), [
          Location.node.replace(tempLocationLayer),
          Config.node.replace(Config.testLayer()),
        ]),
      ),
    ),
  )
})
