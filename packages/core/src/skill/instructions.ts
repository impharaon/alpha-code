export * as SkillInstructions from "./instructions.js"

import { makeLocationNode } from "@opencode/util/effect/app-node"
import { Context, Effect, Layer, Schema } from "effect"
import { PermissionPolicy } from "../permission/policy.js"
import { Skill } from "../skill.js"
import { Instructions } from "../instructions/index.js"
import { Token } from "../util/token.js"

const Summary = Schema.Struct({
  id: Skill.ID,
  name: Schema.String,
  description: Schema.String,
})
type Summary = typeof Summary.Type

// codepuppy(#1885): one turn-stable snapshot of the budgeted index (§4.3, R-B). The source is always present, so an
// omission never reaches InstructionState as a removal; the full directory stays reachable through skill(action="list").
const Snapshot = Schema.Struct({ indexed: Schema.Array(Summary) })
type Snapshot = typeof Snapshot.Type

/** Fixed for one Session and model-configuration epoch; never counts the current history or tool results. */
export interface Budget {
  readonly contextWindowTokens: number
  readonly fixedInstructionTokens: number
  readonly reservedOutputTokens: number
}

export const HINT =
  'Use skill(action="list") to discover all available skills, including those omitted from this index; load a skill by its ID.'

const escape = (value: string) => value.replaceAll("&", "&amp;").replaceAll("<", "&lt;").replaceAll(">", "&gt;")

const entry = (skill: Summary) =>
  [
    "  <skill>",
    `    <id>${escape(skill.id)}</id>`,
    `    <name>${escape(skill.name)}</name>`,
    `    <description>${escape(skill.description)}</description>`,
    "  </skill>",
  ].join("\n")

const render = (snapshot: Snapshot) =>
  [
    "Skills provide specialized instructions and workflows for specific tasks.",
    "Use the skill tool to load a skill when a task matches its description.",
    "The user may also invoke a skill directly. When that happens, its instructions appear in the conversation as a <skill_content> block, the same shape the skill tool returns. A skill that is already present this way does not need to be invoked again.",
    ...(snapshot.indexed.length === 0 ? [] : ["<available_skills>", ...snapshot.indexed.map(entry), "</available_skills>"]),
    HINT,
  ].join("\n")

const changed = (_previous: Snapshot, current: Snapshot) =>
  ["The current skill index replaces the previous index; a skill omitted from it is not unavailable.", render(current)].join(
    "\n",
  )

/** Index prefix that fits `max(0, window - fixed - output)`, by UTF-8 ID order; the shell and hint are always kept. */
export function index(skills: ReadonlyArray<Summary>, budget: Budget | undefined): Snapshot {
  const sorted = skills.toSorted((a, b) => Buffer.compare(Buffer.from(a.id, "utf8"), Buffer.from(b.id, "utf8")))
  if (budget === undefined) return { indexed: sorted }
  const limit = Math.max(0, budget.contextWindowTokens - budget.fixedInstructionTokens - budget.reservedOutputTokens)
  let used = Token.estimate(render({ indexed: [] }))
  const indexed: Summary[] = []
  for (const skill of sorted) {
    const cost = Token.estimate(entry(skill)) + (indexed.length === 0 ? Token.estimate("<available_skills>\n</available_skills>") : 0)
    if (used + cost > limit) break
    used += cost
    indexed.push(skill)
  }
  return { indexed }
}

export interface Interface {
  /** Indexes skills the given policy does not deny within `budget`; callers pass the session's effective permission policy. */
  readonly load: (policy: PermissionPolicy.Policy, budget?: Budget) => Effect.Effect<Instructions.List>
}

export class Service extends Context.Service<Service, Interface>()("@opencode/SkillInstructions") {}

const layer = Layer.effect(
  Service,
  Effect.gen(function* () {
    const skills = yield* Skill.Service

    return Service.of({
      load: Effect.fn("SkillInstructions.load")(function* (policy, budget) {
        const available = (yield* skills.descriptors()).flatMap((skill) =>
          skill.description === undefined ||
          skill.autoinvoke === false ||
          PermissionPolicy.evaluate(policy, "skill", skill.id).effect === "deny"
            ? []
            : [{ id: Skill.ID.make(skill.id), name: skill.name, description: skill.description }],
        )
        return Instructions.make<Snapshot>({
          key: Instructions.Key.make("core/skill-guidance"),
          codec: Schema.toCodecJson(Snapshot),
          read: Effect.succeed(index(available, budget)),
          render: { initial: render, changed },
        })
      }),
    })
  }),
)

export const node = makeLocationNode({ service: Service, layer, deps: [Skill.node] })
