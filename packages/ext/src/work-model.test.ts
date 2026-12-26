// Who pays for work done in a chat or an automatic automation: `generate_image`, `generate_video`, `classify` and agent fallbacks.
// Red-before-green proofs against the real upstream ImageGenerateTool, VideoGenerateTool, ClassifyTool, ConfigAgentPlugin and SessionRunnerModel.

import { describe, expect } from "bun:test"
import fs from "node:fs/promises"
import path from "node:path"
import { Effect, Layer, Schedule, Stream } from "effect"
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
import { SessionEvent } from "../../core/src/session/event.ts"
import { SessionMessage } from "../../core/src/session/message.ts"
import { SessionPrompt } from "../../core/src/session/prompt.ts"
import { SessionRunnerModel } from "../../core/src/session/runner/model.ts"
import { Tool } from "../../core/src/tool.ts"
import { ClassifyTool } from "../../core/src/tool/plugin/classify.ts"
import { ImageGenerateTool } from "../../core/src/tool/plugin/image-generate.ts"
import { VideoGenerateTool } from "../../core/src/tool/plugin/video-generate.ts"
import { testEffect } from "../../core/test/lib/effect.ts"
import { executeTool, toolIdentity } from "../../core/test/lib/tool.ts"
import { makePluginTestLayer } from "../../core/test/plugin/fixture.ts"
import { Document, Event, Info } from "../../schema/src/config.ts"
import { ConfigAgent } from "../../schema/src/config/agent.ts"
import { ConfigExperimental } from "../../schema/src/config/experimental.ts"
import type { DecisionRequest, ImageRequest, ImageResult } from "../../schema/src/generate.ts"
import { userToolModel } from "@opencode/plugin/codepuppy-agent-models"
import { watchesInMemory } from "./plugin-host.harness"
import { registerWorkModels, WORK_MODEL_KEY } from "./work-model"

const PNG = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg=="
const MP4 = Uint8Array.from([0, 0, 0, 0x18, 0x66, 0x74, 0x79, 0x70, 0x69, 0x73, 0x6f, 0x6d, 0, 0, 0, 0])
const PLATFORM = "codepuppy"

const fixture = {
  requests: [] as ImageRequest[],
  videoStarts: [] as Generate.VideoInput[],
  decisions: [] as DecisionRequest[],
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
        decisions: (input) =>
          Effect.sync(() => {
            fixture.decisions.push(input)
            return {
              answers: input.questions.map((question) =>
                question.type === "choice"
                  ? {
                      type: "choice" as const,
                      name: question.name,
                      choice: question.choices[0]!.value,
                      probabilities: [{ value: question.choices[0]!.value, probability: 1 }],
                      confidence: 1,
                    }
                  : { type: "predicate" as const, name: question.name, probability: 0.9 },
              ),
            }
          }),
        transcription: () => Effect.die("unused"),
        video: {
          start: (input) =>
            Effect.sync(() => {
              fixture.videoStarts.push(input)
              return { id: "vid_1" }
            }),
          status: () => Effect.succeed({ status: "completed" } as const),
          result: () => Effect.succeed([{ mime: "video/mp4", stream: Stream.make(MP4) }]),
          cancel: () => Effect.void,
        },
      }),
    ),
    [watchesInMemory],
  ),
)

const addModel = (
  providerID: string,
  id: string,
  options: { type?: "chat" | "image" | "video" | "decision"; released?: number; input?: string[] } = {},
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
    fixture.videoStarts.length = 0
    fixture.decisions.length = 0
    fixture.asked.length = 0
    const plugins = yield* Plugin.Service
    const sessions = yield* Session.Service
    const location = yield* Location.Service

    yield* AgentPlugin.Plugin.effect(yield* PluginHost.make(plugins, AgentPlugin.Plugin.id))
    yield* ConfigAgentPlugin.Plugin.effect(yield* PluginHost.make(plugins, ConfigAgentPlugin.Plugin.id))
    yield* ImageGenerateTool.Plugin.effect(yield* PluginHost.make(plugins, ImageGenerateTool.Plugin.id))
    yield* VideoGenerateTool.Plugin.effect(yield* PluginHost.make(plugins, VideoGenerateTool.Plugin.id))
    yield* ClassifyTool.Plugin.effect(yield* PluginHost.make(plugins, ClassifyTool.Plugin.id))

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
    const waitTool = (name: string) =>
      registry.list().pipe(
        Effect.map((tools) => tools.some((tool) => tool.name === name)),
        Effect.repeat({ until: Boolean, schedule: Schedule.spaced("5 millis") }),
        Effect.timeout("5 seconds"),
      )
    const waitImageTool = waitTool(ImageGenerateTool.name)

    const session = yield* sessions.create({
      location: Location.Ref.make({ directory: location.directory }),
      ...(options.chat
        ? { model: Model.Ref.make({ providerID: Provider.ID.make(options.chat.providerID), id: Model.ID.make(options.chat.id) }) }
        : {}),
    })

    const runTool = (name: string, input: Record<string, unknown>, messageID = toolIdentity.messageID) =>
      executeTool(registry, {
        sessionID: session.id,
        ...toolIdentity,
        messageID,
        call: { type: "tool-call", id: `call-${name}-${JSON.stringify(input)}`, name, input },
      })

    const runImage = (input: Record<string, unknown>, messageID?: SessionMessage.ID) =>
      runTool(ImageGenerateTool.name, input, messageID)
    const runVideo = (input: Record<string, unknown>, messageID?: SessionMessage.ID) =>
      runTool(VideoGenerateTool.name, input, messageID)
    const runClassify = (input: Record<string, unknown>, messageID?: SessionMessage.ID) =>
      runTool(ClassifyTool.name, input, messageID)

    const startStep = (providerID: string, modelID: string, targetSessionID = session.id) =>
      Effect.gen(function* () {
        const bus = yield* Bus.Service
        const assistantMessageID = SessionMessage.ID.create()
        yield* bus.publish(SessionEvent.Step.Started, {
          sessionID: targetSessionID,
          assistantMessageID,
          agent: Agent.ID.make("build"),
          model: Model.Ref.make({ providerID: Provider.ID.make(providerID), id: Model.ID.make(modelID) }),
          started: Date.now(),
        })
        return assistantMessageID
      })

    return { session, runImage, runVideo, runClassify, waitTool, waitImageTool, startStep, directory: location.directory }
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

      // Even if the working model explicitly names the platform image model, it did not come from the user:
      // the refusal names the model, says why it was not used, and points to the user's setting.
      const suggested = yield* runImage({ prompt: "a cat", model: `${PLATFORM}/painter` })
      expect(suggested.error?.message).toContain(`${PLATFORM}/painter`)
      expect(suggested.error?.message).toContain("experimental.image_generate.model")
      expect(fixture.requests).toHaveLength(0)

      // With input images, reports the same missing-input-images message without calling the platform model.
      const edit = yield* runImage({ prompt: "make it blue", images: ["in.png"] })
      expect(edit.error?.message).toBe("None of the available image models accept input images.")
      expect(fixture.requests).toHaveLength(0)
    }),
  )

  it.live("an automatic plan running on the user's own service never calls a platform image model even after another chat uses the platform", () =>
    Effect.gen(function* () {
      yield* addModel("lab", "own-large")
      yield* addModel(PLATFORM, "deepseek-v4-flash")
      yield* addModel(PLATFORM, "painter", { type: "image", input: ["text", "image"] })
      yield* setDefaultModel("lab", "own-large")
      const { runImage, waitImageTool, startStep } = yield* setup()
      yield* waitImageTool

      // The automatic plan (no session.model) starts a step on the user's own service `lab/own-large`.
      const stepID = yield* startStep("lab", "own-large")

      // Meanwhile another chat uses a platform model, moving the global default to the platform.
      const sessions = yield* Session.Service
      const location = yield* Location.Service
      const other = yield* sessions.create({
        location: Location.Ref.make({ directory: location.directory }),
        model: Model.Ref.make({ providerID: Provider.ID.make(PLATFORM), id: Model.ID.make("deepseek-v4-flash") }),
      })
      yield* startStep(PLATFORM, "deepseek-v4-flash", other.id)
      yield* setDefaultModel(PLATFORM, "deepseek-v4-flash")

      // The plan's step still runs on `lab`: calling generate_image must NOT use the platform image model.
      const result = yield* runImage({ prompt: "a diagram" }, stepID)
      expect(result.error?.message).toBe("No image model is available.")
      expect(fixture.requests).toHaveLength(0)
      expect(fixture.asked).toContainEqual({ chat: "lab", named: PLATFORM })
    }),
  )

  it.live("a named image model from another payer is never exchanged silently and preserves upstream fallback note", () =>
    Effect.gen(function* () {
      yield* addModel("lab", "own-large")
      yield* addModel(PLATFORM, "painter", { type: "image", released: 200, input: ["text", "image"] })
      yield* addModel("openai-byok", "gpt-image", { type: "image", released: 100, input: ["text", "image"] })
      yield* configure({
        experimental: new ConfigExperimental.Info({
          image_generate: { model: { providerID: Provider.ID.make("lab"), model: Model.ID.make("gone") } },
        }),
      })
      const { runImage, waitImageTool } = yield* setup({ chat: { providerID: "lab", id: "own-large" } })
      yield* waitImageTool

      // Named model from another payer is exchanged for the same-payer model AND tells the caller what happened.
      const exchanged = yield* runImage({ prompt: "a cat", model: `${PLATFORM}/painter` })
      expect(exchanged.error).toBeUndefined()
      expect(exchanged.metadata).toMatchObject({
        model: "openai-byok/gpt-image",
        [WORK_MODEL_KEY]: {
          model: { providerID: "openai-byok", id: "gpt-image" },
          insteadOf: { providerID: PLATFORM, id: "painter" },
        },
      })
      const exchangedText = String(exchanged.output ?? "")
      expect(exchangedText).toContain("openai-byok/gpt-image")
      expect(exchangedText).toContain(`${PLATFORM}/painter`)
      expect(exchangedText).toContain("experimental.image_generate.model")

      // Unavailable configured pick falling back to a same-payer model keeps upstream's "X isn't available; used Y".
      const fallback = yield* runImage({ prompt: "a cat" })
      expect(fallback.error).toBeUndefined()
      expect(fallback.metadata).toMatchObject({ model: "openai-byok/gpt-image" })
      expect(String(fallback.output ?? "")).toContain("lab/gone isn't available; used openai-byok/gpt-image.")
    }),
  )

  it.live("generate_video uses the step's payer and never falls back to a platform video model", () =>
    Effect.gen(function* () {
      yield* addModel("lab", "own-large")
      yield* addModel(PLATFORM, "deepseek-v4-flash")
      yield* addModel(PLATFORM, "director", { type: "video", released: 200 })
      yield* setDefaultModel(PLATFORM, "deepseek-v4-flash")
      const { runVideo, waitTool, startStep } = yield* setup()
      yield* waitTool(VideoGenerateTool.name)
      const stepID = yield* startStep("lab", "own-large")

      const refused = yield* runVideo({ prompt: "waves on a beach" }, stepID)
      expect(refused.error?.message).toBe("No video model is available.")
      expect(fixture.videoStarts).toHaveLength(0)

      const namedRefused = yield* runVideo({ prompt: "waves on a beach", model: `${PLATFORM}/director` }, stepID)
      expect(namedRefused.error?.message).toContain(`${PLATFORM}/director`)
      expect(namedRefused.error?.message).toContain("experimental.video_generate.model")
      expect(fixture.videoStarts).toHaveLength(0)

      // Adding an older user-paid video model lets the step pick it over the newer platform model.
      yield* addModel("openai-byok", "veo-byok", { type: "video", released: 100 })
      const picked = yield* runVideo({ prompt: "waves on a beach" }, stepID)
      expect(picked.error).toBeUndefined()
      expect(picked.metadata).toMatchObject({ model: "openai-byok/veo-byok" })

    }),
  )

  // Apart from the case above: a video that was started is followed in the background by the services of its folder,
  // which here are a second set with a configuration of their own.
  it.live("the user's own video model overrides payer isolation, also when it is set while the engine runs", () =>
    Effect.gen(function* () {
      yield* addModel("lab", "own-large")
      yield* addModel(PLATFORM, "deepseek-v4-flash")
      yield* addModel(PLATFORM, "director", { type: "video", released: 200 })
      yield* addModel("openai-byok", "veo-byok", { type: "video", released: 100 })
      yield* setDefaultModel(PLATFORM, "deepseek-v4-flash")
      const { runVideo, waitTool, startStep, directory } = yield* setup()
      yield* waitTool(VideoGenerateTool.name)
      const stepID = yield* startStep("lab", "own-large")

      yield* configure({
        experimental: new ConfigExperimental.Info({
          video_generate: { model: { providerID: Provider.ID.make(PLATFORM), model: Model.ID.make("director") } },
        }),
      })
      const agents = yield* Agent.Service
      yield* agents.list().pipe(
        Effect.map(() => userToolModel(directory, "video_generate") !== undefined),
        Effect.repeat({ until: Boolean, schedule: Schedule.spaced("15 millis") }),
        Effect.timeout("2 seconds"),
      )
      const configuredPick = yield* runVideo({ prompt: "waves on a beach" }, stepID)
      expect(configuredPick.error).toBeUndefined()
      expect(configuredPick.metadata).toMatchObject({ model: `${PLATFORM}/director` })
    }),
  )

  it.live("classify uses the step's payer and never falls back to a platform decision model", () =>
    Effect.gen(function* () {
      yield* addModel("lab", "own-large")
      yield* addModel(PLATFORM, "deepseek-v4-flash")
      yield* addModel(PLATFORM, "judge", { type: "decision", released: 200 })
      yield* setDefaultModel(PLATFORM, "deepseek-v4-flash")
      const { runClassify, waitTool, startStep } = yield* setup()
      yield* waitTool(ClassifyTool.name)
      const stepID = yield* startStep("lab", "own-large")
      const questions = [{ type: "predicate", name: "bug", instructions: "Is it a bug?" }]

      const refused = yield* runClassify({ input: "crash on start", questions }, stepID)
      expect(refused.error?.message).toBe("No decision model is available.")
      expect(fixture.decisions).toHaveLength(0)

      const namedRefused = yield* runClassify({ input: "crash on start", questions, model: `${PLATFORM}/judge` }, stepID)
      expect(namedRefused.error?.message).toContain(`${PLATFORM}/judge`)
      expect(fixture.decisions).toHaveLength(0)

      yield* addModel("openai-byok", "clf-byok", { type: "decision", released: 100 })
      const picked = yield* runClassify({ input: "crash on start", questions }, stepID)
      expect(picked.error).toBeUndefined()
      expect(picked.metadata).toMatchObject({ model: "openai-byok/clf-byok" })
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
