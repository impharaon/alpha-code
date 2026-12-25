// Who pays for work done in a chat or an automatic automation: `generate_image` and agent fallbacks.
// Red-before-green proofs against the real upstream ImageGenerateTool, ConfigAgentPlugin and SessionRunnerModel.

import { describe, expect } from "bun:test"
import fs from "node:fs/promises"
import path from "node:path"
import { Effect, Layer, Schedule } from "effect"
import { Agent } from "../../core/src/agent.ts"
import { Bus } from "../../core/src/bus.ts"
import { Config } from "../../core/src/config.ts"
import { ConfigAgentPlugin } from "../../core/src/config/plugin/agent.ts"
import { Generate } from "../../core/src/generate.ts"
import { Location } from "../../core/src/location.ts"
import { Model } from "../../core/src/model.ts"
import { Plugin } from "../../core/src/plugin.ts"
import { AgentPlugin } from "../../core/src/plugin/agent.ts"
import { PluginHost } from "../../core/src/plugin/host.ts"
import { PluginPromise } from "../../core/src/plugin/promise.ts"
import { Provider } from "../../core/src/provider.ts"
import { Session } from "../../core/src/session.ts"
import { SessionMessage } from "../../core/src/session/message.ts"
import { SessionPrompt } from "../../core/src/session/prompt.ts"
import { SessionRunnerModel } from "../../core/src/session/runner/model.ts"
import { Tool } from "../../core/src/tool.ts"
import { ImageGenerateTool } from "../../core/src/tool/plugin/image-generate.ts"
import { testEffect } from "../../core/test/lib/effect.ts"
import { executeTool, toolIdentity } from "../../core/test/lib/tool.ts"
import { makePluginTestLayer } from "../../core/test/plugin/fixture.ts"
import { Document, Event, Info } from "../../schema/src/config.ts"
import { ConfigAgent } from "../../schema/src/config/agent.ts"
import { ConfigExperimental } from "../../schema/src/config/experimental.ts"
import type { ImageRequest, ImageResult } from "../../schema/src/generate.ts"
import { watchesInMemory } from "./plugin-host.harness"
import { registerWorkModels } from "./work-model"

const PNG = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg=="
const PLATFORM = "codepuppy"

const fixture = {
  requests: [] as ImageRequest[],
  asked: [] as Array<{ chat: string; named: string }>,
  result: { images: [{ type: "image", data: PNG, mime: "image/png" }] } as ImageResult,
}

const it = testEffect(
  makePluginTestLayer(
    undefined,
    Layer.succeed(
      Generate.Service,
      Generate.Service.of({
        text: () => Effect.succeed(""),
        speech: () => Effect.die("unused"),
        image: (input) =>
          Effect.sync(() => {
            fixture.requests.push(input)
          }).pipe(Effect.as(fixture.result)),
        decisions: () => Effect.die("unused"),
        transcription: () => Effect.die("unused"),
        video: {
          start: () => Effect.die("unused"),
          status: () => Effect.die("unused"),
          result: () => Effect.die("unused"),
          cancel: () => Effect.die("unused"),
        },
      }),
    ),
    [watchesInMemory],
  ),
)

const addModel = (
  providerID: string,
  id: string,
  options: { type?: "chat" | "image"; released?: number; input?: string[] } = {},
) =>
  Effect.gen(function* () {
    const catalog = yield* Provider.Service
    yield* catalog.transform((editor) => {
      editor.models.update(Provider.ID.make(providerID), Model.ID.make(id), (model) => {
        model.enabled = true
        model.type = options.type ?? "chat"
        if (options.released !== undefined) model.time.released = options.released
        if (options.input !== undefined) model.capabilities.input = options.input
      })
    })
  })

const setDefaultModel = (providerID: string, modelID: string) =>
  Effect.gen(function* () {
    const models = yield* Model.Service
    yield* models.transform((editor) => {
      editor.default.set(Provider.ID.make(providerID), Model.ID.make(modelID))
    })
  })

const configure = (info: ConstructorParameters<typeof Info>[0]) =>
  Effect.gen(function* () {
    const config = yield* Config.Test
    yield* config.setEntries([new Document({ type: "document", info: new Info(info) })])
    const bus = yield* Bus.Service
    yield* bus.publish(Event.Updated, {})
  })

const setup = (options: { chat?: { providerID: string; id: string }; ownPackageModel?: (agent: string) => Promise<string | undefined> } = {}) =>
  Effect.gen(function* () {
    fixture.requests.length = 0
    fixture.asked.length = 0
    const plugins = yield* Plugin.Service
    const sessions = yield* Session.Service
    const location = yield* Location.Service

    yield* AgentPlugin.Plugin.effect(yield* PluginHost.make(plugins, AgentPlugin.Plugin.id))
    yield* ConfigAgentPlugin.Plugin.effect(yield* PluginHost.make(plugins, ConfigAgentPlugin.Plugin.id))
    yield* ImageGenerateTool.Plugin.effect(yield* PluginHost.make(plugins, ImageGenerateTool.Plugin.id))

    const workPlugin = {
      id: "test.work-models",
      async setup(context: Parameters<typeof registerWorkModels>[0]) {
        await registerWorkModels(context, {
          counts: async (input) => {
            fixture.asked.push(input)
            return (input.chat === PLATFORM) === (input.named === PLATFORM)
          },
          ownPackageModel: options.ownPackageModel ?? (async () => undefined),
        })
      },
    }
    yield* PluginPromise.fromPromise(workPlugin).effect(yield* PluginHost.make(plugins, workPlugin.id))

    const registry = yield* Tool.Service
    const waitImageTool = registry.list().pipe(
      Effect.map((tools) => tools.some((tool) => tool.name === ImageGenerateTool.name)),
      Effect.repeat({ until: Boolean, schedule: Schedule.spaced("5 millis") }),
      Effect.timeout("5 seconds"),
    )

    const session = yield* sessions.create({
      location: Location.Ref.make({ directory: location.directory }),
      ...(options.chat
        ? { model: Model.Ref.make({ providerID: Provider.ID.make(options.chat.providerID), id: Model.ID.make(options.chat.id) }) }
        : {}),
    })

    const runImage = (input: Record<string, unknown>) =>
      executeTool(registry, {
        sessionID: session.id,
        ...toolIdentity,
        call: { type: "tool-call", id: `call-${JSON.stringify(input)}`, name: ImageGenerateTool.name, input },
      })

    return { session, runImage, waitImageTool, directory: location.directory }
  })

describe("generate_image payer isolation", () => {
  it.live("chat on user's own key with only a platform image model never calls it", () =>
    Effect.gen(function* () {
      yield* addModel("lab", "own-large")
      yield* addModel(PLATFORM, "painter", { type: "image", input: ["text", "image"] })
      const { runImage, waitImageTool, directory } = yield* setup({ chat: { providerID: "lab", id: "own-large" } })
      yield* waitImageTool
      yield* Effect.promise(() => fs.writeFile(path.join(directory, "in.png"), Buffer.from(PNG, "base64")))

      const automatic = yield* runImage({ prompt: "a cat" })
      expect(automatic.error?.message).toBe("No image model is available.")
      expect(fixture.requests).toHaveLength(0)
      expect(fixture.asked).toContainEqual({ chat: "lab", named: PLATFORM })

      // Even if the working model explicitly names the platform image model, it did not come from the user.
      const suggested = yield* runImage({ prompt: "a cat", model: `${PLATFORM}/painter` })
      expect(suggested.error?.message).toBe("No image model is available.")
      expect(fixture.requests).toHaveLength(0)

      // With input images, reports the same missing-input-images message without calling the platform model.
      const edit = yield* runImage({ prompt: "make it blue", images: ["in.png"] })
      expect(edit.error?.message).toBe("None of the available image models accept input images.")
      expect(fixture.requests).toHaveLength(0)
    }),
  )

  it.live("chat on user's own key picks another user-paid image model over a newer platform image model", () =>
    Effect.gen(function* () {
      yield* addModel("lab", "own-large")
      yield* addModel(PLATFORM, "painter", { type: "image", released: 200, input: ["text", "image"] })
      yield* addModel("openai-byok", "gpt-image", { type: "image", released: 100, input: ["text", "image"] })
      const { runImage, waitImageTool } = yield* setup({ chat: { providerID: "lab", id: "own-large" } })
      yield* waitImageTool

      const result = yield* runImage({ prompt: "a cat" })
      expect(result.error).toBeUndefined()
      expect(result.metadata).toMatchObject({ model: "openai-byok/gpt-image" })
      expect(fixture.asked).toContainEqual({ chat: "lab", named: PLATFORM })
      expect(fixture.asked).toContainEqual({ chat: "lab", named: "openai-byok" })
    }),
  )

  it.live("user's own configured image model is honored, but its fallback never switches payer", () =>
    Effect.gen(function* () {
      yield* addModel("lab", "own-large")
      yield* addModel(PLATFORM, "text-only", { type: "image", released: 100, input: ["text"] })
      yield* addModel(PLATFORM, "painter", { type: "image", released: 200, input: ["text", "image"] })
      yield* configure({
        experimental: new ConfigExperimental.Info({
          image_generate: { model: { providerID: Provider.ID.make(PLATFORM), model: Model.ID.make("text-only") } },
        }),
      })
      const { runImage, waitImageTool, directory } = yield* setup({ chat: { providerID: "lab", id: "own-large" } })
      yield* waitImageTool
      yield* Effect.promise(() => fs.writeFile(path.join(directory, "in.png"), Buffer.from(PNG, "base64")))

      // The user explicitly picked codepuppy/text-only: it is used even in a lab chat.
      const picked = yield* runImage({ prompt: "a cat" })
      expect(picked.error).toBeUndefined()
      expect(picked.metadata).toMatchObject({ model: `${PLATFORM}/text-only` })

      // When the user's pick cannot accept input images, fallback must NOT jump to another platform model.
      const edit = yield* runImage({ prompt: "edit", images: ["in.png"] })
      expect(edit.error?.message).toBe("None of the available image models accept input images.")
    }),
  )

  it.live("platform chat uses platform image model and never falls back to a user BYOK image model", () =>
    Effect.gen(function* () {
      yield* addModel(PLATFORM, "deepseek-v4-flash")
      yield* addModel("openai-byok", "gpt-image", { type: "image", input: ["text"] })
      const { runImage, waitImageTool } = yield* setup({ chat: { providerID: PLATFORM, id: "deepseek-v4-flash" } })
      yield* waitImageTool

      const refused = yield* runImage({ prompt: "a cat" })
      expect(refused.error?.message).toBe("No image model is available.")
      expect(fixture.requests).toHaveLength(0)

      yield* addModel(PLATFORM, "painter", { type: "image", input: ["text"] })
      const allowed = yield* runImage({ prompt: "a cat" })
      expect(allowed.error).toBeUndefined()
      expect(allowed.metadata).toMatchObject({ model: `${PLATFORM}/painter` })
    }),
  )
})

describe("automatic session (automation) payer isolation", () => {
  it.live("a session without an explicit model rejects a non-user agent model from another payer", () =>
    Effect.gen(function* () {
      yield* addModel("lab", "own-large")
      yield* addModel(PLATFORM, "deepseek-v4-flash")
      yield* setDefaultModel("lab", "own-large")
      const { session } = yield* setup()

      // Simulate a trusted project overriding `build`'s model to the platform (not in user's config).
      const agents = yield* Agent.Service
      yield* agents.transform((editor) => {
        editor.update(Agent.ID.make("build"), (agent) => {
          agent.model = Model.Ref.make({ providerID: Provider.ID.make(PLATFORM), id: Model.ID.make("deepseek-v4-flash") })
        })
      })

      const sessions = yield* Session.Service
      yield* sessions.switchAgent({ sessionID: session.id, agent: Agent.ID.make("build") })
      yield* SessionPrompt.prepare({
        session: yield* sessions.get(session.id),
        messageID: SessionMessage.ID.create(),
        input: { text: "daily summary" },
      })

      const updated = yield* sessions.get(session.id)
      const models = yield* Model.Service
      const runner = yield* SessionRunnerModel.Service
      const selected = yield* runner.select(updated, models.available)
      expect(selected.info.providerID).toBe("lab")
      expect(selected.info.id).toBe("own-large")
      expect(fixture.asked).toContainEqual({ chat: "lab", named: PLATFORM })
    }),
  )

  it.live("a session without an explicit model honors a user-configured agent model from another payer", () =>
    Effect.gen(function* () {
      yield* addModel("lab", "own-large")
      yield* addModel(PLATFORM, "deepseek-v4-flash")
      yield* setDefaultModel("lab", "own-large")
      yield* configure({
        agents: {
          build: new ConfigAgent.Info({
            model: { providerID: Provider.ID.make(PLATFORM), model: Model.ID.make("deepseek-v4-flash") },
          }),
        },
      })
      const { session } = yield* setup()

      const sessions = yield* Session.Service
      yield* sessions.switchAgent({ sessionID: session.id, agent: Agent.ID.make("build") })
      yield* SessionPrompt.prepare({
        session: yield* sessions.get(session.id),
        messageID: SessionMessage.ID.create(),
        input: { text: "daily summary" },
      })

      const updated = yield* sessions.get(session.id)
      const models = yield* Model.Service
      const runner = yield* SessionRunnerModel.Service
      const selected = yield* runner.select(updated, models.available)
      expect(selected.info.providerID).toBe(PLATFORM)
      expect(selected.info.id).toBe("deepseek-v4-flash")
    }),
  )
})
