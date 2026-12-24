import path from "path"
import { describe, expect } from "bun:test"
import { Effect, Layer } from "effect"
import { Agent } from "@opencode/core/agent"
import { AppNodeBuilder } from "@opencode/core/effect/app-node-builder"
import { PermissionPolicy } from "@opencode/core/permission/policy"
import { AbsolutePath } from "@opencode/core/schema"
import { Skill } from "@opencode/core/skill"
import { SkillInstructions } from "@opencode/core/skill/instructions"
import { it } from "../lib/effect"
import { readInitial, readUpdate } from "../lib/instructions"

const build = Agent.ID.make("build")
const effect = Skill.Info.make({
  id: Skill.ID.make("effect"),
  name: Skill.Name.make("Effect"),
  description: "Build applications with Effect",
  path: AbsolutePath.make(path.resolve("/skills/effect/SKILL.md")),
  content: "Effect guidance",
})
const hidden = Skill.Info.make({
  id: Skill.ID.make("hidden"),
  name: Skill.Name.make("Hidden"),
  path: AbsolutePath.make(path.resolve("/skills/hidden/SKILL.md")),
  content: "Undescribed guidance",
})
const denied = Skill.Info.make({
  id: Skill.ID.make("denied"),
  name: Skill.Name.make("Denied"),
  description: "Must not be advertised",
  path: AbsolutePath.make(path.resolve("/skills/denied/SKILL.md")),
  content: "Denied guidance",
})
const manual = Skill.Info.make({
  id: Skill.ID.make("manual"),
  name: Skill.Name.make("Manual"),
  description: "Load only when explicitly selected",
  autoinvoke: false,
  path: AbsolutePath.make(path.resolve("/skills/manual/SKILL.md")),
  content: "Manual guidance",
})

const layer = (list: () => Skill.Info[]) =>
  AppNodeBuilder.build(SkillInstructions.node, [
    Skill.node.replace(Layer.mock(Skill.Service, { descriptors: () => Effect.succeed(list().map(Skill.describeLocal)) })),
  ])

describe("SkillInstructions", () => {
  it.effect("renders described agent skills and updates the complete available list", () => {
    const agent = Agent.Info.make({
      ...Agent.Info.default(build),
      permissions: [{ action: "skill", resource: "denied", effect: "deny" }],
    })
    let skills = [hidden, denied, manual, effect]
    return Effect.gen(function* () {
      const instructions = yield* SkillInstructions.Service
      const initialized = yield* instructions
        .load(PermissionPolicy.fromRules(agent.permissions))
        .pipe(Effect.flatMap(readInitial))

      expect(initialized.text).toBe(
        [
          "Skills provide specialized instructions and workflows for specific tasks.",
          "Use the skill tool to load a skill when a task matches its description.",
          "The user may also invoke a skill directly. When that happens, its instructions appear in the conversation as a <skill_content> block, the same shape the skill tool returns. A skill that is already present this way does not need to be invoked again.",
          "<available_skills>",
          "  <skill>",
          "    <id>effect</id>",
          "    <name>Effect</name>",
          "    <description>Build applications with Effect</description>",
          "  </skill>",
          "</available_skills>",
          SkillInstructions.HINT,
        ].join("\n"),
      )
      expect(initialized.text).not.toContain("manual")

      // codepuppy(#1885): the index is a snapshot that is always present; an empty one is not a removal.
      skills = []
      const emptied = yield* instructions
        .load(PermissionPolicy.fromRules(agent.permissions))
        .pipe(Effect.flatMap((context) => readUpdate(context, initialized)))
      expect(emptied.text).toContain("The current skill index replaces the previous index")
      expect(emptied.text).not.toContain("no longer available")
      expect(emptied.text).not.toContain("<available_skills>")
    }).pipe(Effect.provide(layer(() => skills)))
  })

  it.effect("re-renders the whole current index when skills are added, changed or dropped, never as removals", () => {
    const agent = Agent.Info.make(Agent.Info.default(build))
    const debugging = Skill.Info.make({
      id: Skill.ID.make("debugging"),
      name: Skill.Name.make("Debugging"),
      description: "Diagnose hard bugs",
      path: AbsolutePath.make(path.resolve("/skills/debugging/SKILL.md")),
      content: "Debugging guidance",
    })
    let skills = [effect]
    return Effect.gen(function* () {
      const instructions = yield* SkillInstructions.Service
      const initialized = yield* instructions
        .load(PermissionPolicy.fromRules(agent.permissions))
        .pipe(Effect.flatMap(readInitial))

      skills = [effect, debugging]
      const added = yield* instructions
        .load(PermissionPolicy.fromRules(agent.permissions))
        .pipe(Effect.flatMap((context) => readUpdate(context, initialized)))
      expect(added.text).toContain("The current skill index replaces the previous index")
      expect(added.text).toContain("<id>debugging</id>")
      expect(added.text).toContain("<id>effect</id>")

      skills = [Skill.Info.make({ ...debugging, description: "Diagnose hard bugs v2" })]
      const dropped = yield* instructions
        .load(PermissionPolicy.fromRules(agent.permissions))
        .pipe(Effect.flatMap((context) => readUpdate(context, added)))
      expect(dropped.text).toContain("<description>Diagnose hard bugs v2</description>")
      expect(dropped.text).not.toContain("<id>effect</id>")
      expect(dropped.text).not.toContain("must not be used")
    }).pipe(Effect.provide(layer(() => skills)))
  })

  it.effect("lists no skills when the selected agent denies all skills", () => {
    const agent = Agent.Info.make({
      ...Agent.Info.default(build),
      permissions: [{ action: "skill", resource: "*", effect: "deny" }],
    })
    return Effect.gen(function* () {
      const instructions = yield* SkillInstructions.Service
      const text = (yield* instructions.load(PermissionPolicy.fromRules(agent.permissions)).pipe(Effect.flatMap(readInitial))).text
      expect(text).not.toContain("<available_skills>")
      expect(text).toContain(SkillInstructions.HINT)
    }).pipe(Effect.provide(layer(() => [effect])))
  })

  it.effect("lists no skills when a resource-specific denial follows the global denial", () => {
    const agent = Agent.Info.make({
      ...Agent.Info.default(build),
      permissions: [
        { action: "skill", resource: "*", effect: "deny" },
        { action: "skill", resource: "hidden", effect: "deny" },
      ],
    })
    return Effect.gen(function* () {
      const instructions = yield* SkillInstructions.Service
      const text = (yield* instructions.load(PermissionPolicy.fromRules(agent.permissions)).pipe(Effect.flatMap(readInitial))).text
      expect(text).not.toContain("<available_skills>")
      expect(text).toContain(SkillInstructions.HINT)
    }).pipe(Effect.provide(layer(() => [effect])))
  })

  it.effect("retains specifically allowed skills after a global denial", () => {
    const agent = Agent.Info.make({
      ...Agent.Info.default(build),
      permissions: [
        { action: "skill", resource: "*", effect: "deny" },
        { action: "skill", resource: "effect", effect: "allow" },
      ],
    })
    return Effect.gen(function* () {
      const instructions = yield* SkillInstructions.Service
      expect(
        (yield* instructions.load(PermissionPolicy.fromRules(agent.permissions)).pipe(Effect.flatMap(readInitial)))
          .text,
      ).toContain("<name>Effect</name>")
    }).pipe(Effect.provide(layer(() => [effect])))
  })

  it.effect("lists no skills when a specifically allowed skill is denied again", () => {
    const agent = Agent.Info.make({
      ...Agent.Info.default(build),
      permissions: [
        { action: "skill", resource: "*", effect: "deny" },
        { action: "skill", resource: "effect", effect: "allow" },
        { action: "skill", resource: "effect", effect: "deny" },
      ],
    })
    return Effect.gen(function* () {
      const instructions = yield* SkillInstructions.Service
      const text = (yield* instructions.load(PermissionPolicy.fromRules(agent.permissions)).pipe(Effect.flatMap(readInitial))).text
      expect(text).not.toContain("<available_skills>")
      expect(text).toContain(SkillInstructions.HINT)
    }).pipe(Effect.provide(layer(() => [effect])))
  })
})
