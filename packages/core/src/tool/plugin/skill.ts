export * as SkillTool from "./skill.js"

import type { Context } from "@opencode/plugin/effect/plugin"
import { ToolFailure } from "@opencode/ai/effect"
import { Effect, Schema } from "effect"
import { FSUtil } from "@opencode/util/fs-util"
import { Skill } from "../../skill.js"
import { Permission } from "../../permission.js"

export const name = "skill"

// codepuppy(#1885): one skill tool, two typed actions; `list` pages the full directory, including skills the index omits.
export const Input = Schema.Struct({
  action: Schema.optional(Schema.Literals(["list", "load"])).annotate({
    description: 'Defaults to "load". Use "list" to discover skills, including those omitted from the skill index.',
  }),
  id: Schema.optional(
    Skill.ID.annotate({ description: 'For "load": the ID of an available skill or a skill explicitly referenced by the user' }),
  ),
  query: Schema.optional(Schema.String.annotate({ description: 'For "list": text to match against skill IDs, names and descriptions' })),
  cursor: Schema.optional(Schema.String.annotate({ description: 'For "list": the nextCursor of a previous page' })),
})

const LoadOutput = Schema.Struct({
  directory: Schema.String,
  content: Schema.String,
})
const ListOutput = Schema.Struct({
  skills: Schema.Array(Schema.Struct({ id: Schema.String, name: Schema.String, description: Schema.optional(Schema.String) })),
  nextCursor: Schema.optional(Schema.String),
})
export const Output = Schema.Union([LoadOutput, ListOutput])
export const description = [
  "Load a specialized skill's instructions and resources into the current conversation when the task at hand matches its description.",
  "",
  "The skill ID must match an available skill or a skill explicitly referenced by the user.",
  'Use action "list" to discover available skills, including those omitted from the skill index.',
].join("\n")

const listText = (page: typeof ListOutput.Type) =>
  [
    ...page.skills.map((skill) => `- ${skill.id}: ${skill.name}${skill.description ? ` — ${skill.description}` : ""}`),
    ...(page.skills.length === 0 ? ["No skills match."] : []),
    ...(page.nextCursor === undefined ? [] : [`More skills are available; continue with cursor "${page.nextCursor}".`]),
  ].join("\n")

export const toModelOutput = Skill.toModelOutput

const unableToLoad = (name: string, error?: unknown) =>
  new ToolFailure({ message: `Unable to load skill ${name}`, error })

export const Plugin = {
  id: "opencode.tool.skill",
  effect: Effect.fn("SkillTool.Plugin")(function* (ctx: Context) {
    const fs = yield* FSUtil.Service
    const skills = yield* Skill.Service
    const permission = yield* Permission.Service
    yield* ctx.tool
      .transform((editor) =>
        editor.add({
          name,
          options: { codemode: false },
          description,
          input: Input,
          output: Output,
          execute: (input, context) =>
            Effect.gen(function* () {
              if (input.action === "list") {
                const page = yield* skills.query({ query: input.query, cursor: input.cursor })
                // Loading still asks `skill` permission per ID, exactly as for indexed skills.
                const listed = {
                  skills: page.skills.map((skill) => ({
                    id: skill.id,
                    name: skill.name,
                    ...(skill.description === undefined ? {} : { description: skill.description }),
                  })),
                  ...(page.nextCursor === undefined ? {} : { nextCursor: page.nextCursor }),
                }
                return { output: listed, content: listText(listed), metadata: {} }
              }
              if (!input.id) return yield* new ToolFailure({ message: 'The skill ID is required for action "load"' })
              const requested = input.id
              // Permission comes before a remote skill is fetched; only a known skill asks. A resolver may know the address
              // of one that is not listed.
              const id = (yield* skills.describe(requested))
                ? requested
                : (yield* skills.resolve(requested).pipe(Effect.mapError((error) => unableToLoad(requested, error))))?.id
              if (!id) return yield* unableToLoad(requested)
              yield* permission
                .assert({ action: name, ...(yield* skills.approval(id)), ...Permission.invocation(context) })
                .pipe(Effect.mapError((error) => unableToLoad(id, error)))
              const skill = yield* skills.load(id).pipe(Effect.mapError((error) => new ToolFailure({ message: error.message, error })))
              if (!skill) return yield* unableToLoad(id)
              // The remote body was verified by `load`; a local one may still be read from its source on first use.
              const local = (yield* skills.describe(id))?.origin.kind === "local"
              const { directory, output: content } = yield* Effect.gen(function* () {
                return yield* Skill.prepare(
                  fs,
                  local ? { ...skill, content: yield* skills.instructions(skill.id) } : skill,
                  yield* skills.files(skill.id),
                )
              }).pipe(Effect.mapError((error) => unableToLoad(id, error)))
              return { output: { directory, content }, content, metadata: { name: skill.name, directory } }
            }),
        }),
      )
      .pipe(Effect.orDie)
  }),
}
