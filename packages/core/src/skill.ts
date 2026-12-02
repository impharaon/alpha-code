export * as Skill from "./skill.js"

import { makeLocationNode } from "@opencode/util/effect/app-node"
import { FSUtil } from "@opencode/util/fs-util"
import path from "path"
import { Context, Effect, Layer, Schema, Types } from "effect"
import { Skill } from "@opencode/schema/skill"
import type { SkillDescriptor, SkillFileRead } from "@opencode/util/codepuppy-skill-consent"
import { Bus } from "./bus.js"
import { Permission } from "./permission.js"
import { State } from "./state.js"

export const DirectorySource = Skill.DirectorySource
export type DirectorySource = Skill.DirectorySource

export const UrlSource = Skill.UrlSource
export type UrlSource = Skill.UrlSource

export const EmbeddedSource = Skill.EmbeddedSource
export type EmbeddedSource = Skill.EmbeddedSource

export const Source = Skill.Source
export type Source = Skill.Source

export const Info = Skill.Info
export type Info = Skill.Info
export const ID = Skill.ID
export type ID = Skill.ID
export const Name = Skill.Name
export type Name = Skill.Name

export { Event } from "@opencode/schema/skill"

export const available = (skills: ReadonlyArray<Info>, permissions: Permission.Ruleset) =>
  skills.filter((skill) => Permission.evaluate("skill", skill.id, permissions).effect !== "deny")

export const uri = (id: string, file?: string) => (file ? `skill://${id}/${file}` : `skill://${id}`)

export const isUri = (value: string) => value.startsWith("skill://")

export const toModelOutput = (skill: Info, files: ReadonlyArray<string>) => {
  const directory = isUri(skill.path) ? uri(skill.id) : path.dirname(skill.path)
  return [
    `<skill_content name="${skill.name}">`,
    `# Skill: ${skill.name}`,
    "",
    skill.content.trim(),
    "",
    `Base directory for this skill: ${directory}`,
    "Relative paths in this skill (e.g., scripts/, reference/) are relative to this base directory.",
    "Note: file list is sampled.",
    "",
    "<skill_files>",
    ...files.map((file) => `<file>${file}</file>`),
    "</skill_files>",
    "</skill_content>",
  ].join("\n")
}

export const prepare = Effect.fn("Skill.prepare")(function* (
  fs: FSUtil.Interface,
  skill: Info,
  virtualFiles?: ReadonlyMap<string, string>,
) {
  if (isUri(skill.path)) {
    const directory = uri(skill.id)
    const files = Array.from(virtualFiles?.keys() ?? [])
      .filter((file) => file !== "SKILL.md")
      .toSorted()
      .slice(0, 10)
      .map((file) => uri(skill.id, file))
    return {
      directory,
      output: toModelOutput(skill, files),
    }
  }
  const directory = path.dirname(skill.path)
  const files =
    path.basename(skill.path) === "SKILL.md"
      ? (yield* fs.scan("**/*", {
          cwd: directory,
          absolute: true,
          include: "file",
          dot: true,
          ignore: FSUtil.ignoreGlobs,
        }))
          .filter((file) => path.basename(file) !== "SKILL.md")
          .toSorted()
          .slice(0, 10)
      : []
  return {
    directory,
    output: toModelOutput(skill, files),
  }
})

export type Data = {
  skills: Map<ID, Types.DeepMutable<Info>>
  files: Map<ID, ReadonlyMap<string, string>>
}

export type Editor = {
  list: () => readonly Types.DeepMutable<Info>[]
  get: (id: string) => Types.DeepMutable<Info> | undefined
  add: (skill: Info, files?: Readonly<Record<string, string>>) => void
  update: (id: string, update: (skill: Types.DeepMutable<Info>) => void) => void
  remove: (id: string) => void
}

export type Descriptor = SkillDescriptor
export type FileRead = SkillFileRead

/** A remote skill could not be loaded; the message is safe to show the model. */
export class LoadError extends Schema.TaggedError<LoadError>()("Skill.LoadError", {
  message: Schema.String,
}) {}

/** Remote skills (Skills over MCP): listed without bodies, loaded and read only on demand (§4.3). */
export interface Remote {
  readonly descriptors: () => Effect.Effect<Descriptor[]>
  readonly load: (id: ID) => Effect.Effect<Info | undefined, LoadError>
  readonly readFile: (id: ID, path: string) => Effect.Effect<FileRead | undefined, LoadError>
}

/** Directory pages returned by `query`; paging never drops skills from the full set. */
export const QUERY_PAGE_SIZE = 50

export const describeLocal = (skill: Info): Descriptor => ({
  id: skill.id,
  name: skill.name,
  ...(skill.description === undefined ? {} : { description: skill.description }),
  ...(skill.autoinvoke === undefined ? {} : { autoinvoke: skill.autoinvoke }),
  origin: { kind: "local" },
})

export interface Interface extends State.Transformable<Editor> {
  readonly get: (id: ID) => Effect.Effect<Info | undefined>
  readonly files: (id: ID) => Effect.Effect<ReadonlyMap<string, string> | undefined>
  readonly list: () => Effect.Effect<Info[]>
  // codepuppy(#1885): the descriptor and lazy-load surface for Skills over MCP (§4.3).
  /** Local and remote skills without their bodies, sorted by ID. */
  readonly descriptors: () => Effect.Effect<Descriptor[]>
  readonly describe: (id: ID) => Effect.Effect<Descriptor | undefined>
  /** Like `get`, but also activates a consented remote skill, re-verifying it first. */
  readonly load: (id: ID) => Effect.Effect<Info | undefined, LoadError>
  readonly readFile: (id: ID, path: string) => Effect.Effect<FileRead | undefined, LoadError>
  readonly query: (input: {
    readonly query?: string | undefined
    readonly cursor?: string | undefined
  }) => Effect.Effect<{ skills: Descriptor[]; nextCursor?: string }>
  readonly bindRemote: (remote: Remote) => Effect.Effect<void>
}

export class Service extends Context.Service<Service, Interface>()("@opencode/Skill") {}

const layer = Layer.effect(
  Service,
  Effect.gen(function* () {
    const bus = yield* Bus.Service

    const state = State.create<Data, Editor>({
      name: "skill",
      initial: () => ({ skills: new Map(), files: new Map() }),
      editor: (editor) => ({
        list: () => Array.from(editor.skills.values()),
        get: (id) => editor.skills.get(ID.make(id)),
        add: (skill, files) => {
          editor.skills.set(skill.id, { ...skill })
          const entries = files
            ? Object.entries(files)
                .filter(([file]) => file !== "SKILL.md")
                .toSorted(([a], [b]) => a.localeCompare(b))
            : []
          if (entries.length === 0) {
            editor.files.delete(skill.id)
            return
          }
          editor.files.set(skill.id, new Map(entries))
        },
        update: (id, update) => {
          const key = ID.make(id)
          const current = editor.skills.get(key)
          if (!current) return
          update(current)
          current.id = key
        },
        remove: (id) => {
          const key = ID.make(id)
          editor.skills.delete(key)
          editor.files.delete(key)
        },
      }),
      notify: State.changes(
        (data) => [
          Array.from(data.skills.values()),
          Array.from(data.files, ([id, entries]) => [id, Array.from(entries)]),
        ],
        () => bus.publish(Skill.Event.Updated, {}).pipe(Effect.asVoid),
      ),
    })

    let remote: Remote | undefined
    const descriptors = Effect.fn("Skill.descriptors")(function* () {
      const local = Array.from(state.get().skills.values()).map(describeLocal)
      const remoteDescriptors = remote ? yield* remote.descriptors() : []
      const seen = new Set(local.map((skill) => skill.id))
      return [...local, ...remoteDescriptors.filter((skill) => !seen.has(skill.id))].toSorted((a, b) =>
        Buffer.compare(Buffer.from(a.id, "utf8"), Buffer.from(b.id, "utf8")),
      )
    })

    return Service.of({
      descriptors,
      describe: Effect.fn("Skill.describe")(function* (id) {
        const local = state.get().skills.get(id)
        if (local) return describeLocal(local)
        return (yield* descriptors()).find((skill) => skill.id === id)
      }),
      load: Effect.fn("Skill.load")(function* (id) {
        const local = state.get().skills.get(id)
        if (local || !remote) return local
        return yield* remote.load(id)
      }),
      readFile: Effect.fn("Skill.readFile")(function* (id, file) {
        if (state.get().skills.has(id) || !remote) return undefined
        return yield* remote.readFile(id, file)
      }),
      query: Effect.fn("Skill.query")(function* (input) {
        const needle = input.query?.trim().toLowerCase()
        const matched = (yield* descriptors()).filter(
          (skill) =>
            !needle ||
            skill.id.toLowerCase().includes(needle) ||
            skill.name.toLowerCase().includes(needle) ||
            (skill.description ?? "").toLowerCase().includes(needle),
        )
        const start = input.cursor && /^\d+$/.test(input.cursor) ? Number(input.cursor) : 0
        const end = start + QUERY_PAGE_SIZE
        return {
          skills: matched.slice(start, end),
          ...(end < matched.length ? { nextCursor: String(end) } : {}),
        }
      }),
      bindRemote: (next) =>
        Effect.sync(() => {
          remote = next
        }),
      transform: state.transform,
      reload: state.reload,
      get: Effect.fn("Skill.get")(function* (id) {
        const local = state.get().skills.get(id)
        // codepuppy(#1885): an approved remote skill resolves the same way for a direct /skill invocation as for the
        // skill tool; a revoked or unreachable one is simply not found (the reason is logged, never guessed).
        if (local || !remote) return local
        return yield* remote.load(id).pipe(
          Effect.catch((error) => Effect.logWarning("remote skill unavailable", { id, error: error.message }).pipe(Effect.as(undefined))),
        )
      }),
      files: Effect.fn("Skill.files")(function* (id) {
        const current = state.get()
        return current.skills.has(id) ? current.files.get(id) : undefined
      }),
      list: Effect.fn("Skill.list")(function* () {
        return Array.from(state.get().skills.values())
      }),
    })
  }),
)

export const node = makeLocationNode({
  service: Service,
  layer,
  deps: [Bus.node],
})
