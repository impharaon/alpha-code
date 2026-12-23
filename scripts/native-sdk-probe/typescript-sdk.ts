// The TypeScript model clients the Rust SDK is held against. `engineSdk` is the one the engine of this repository calls
// today, `packages/ai` through `LLMClient.stream`. `PinnedSdk` is `AI.Service` of the pinned upstream commit, the
// contract the engine would call after an upgrade; `opencode-ai` is upstream's port of that one.
import assert from "node:assert/strict"
import { spawnSync } from "node:child_process"
import { mkdirSync, readFileSync, realpathSync, symlinkSync } from "node:fs"
import { dirname, join } from "node:path"
import { AIClient, ai, AIError, isRetryable, LLMClient, type LLMEvent, type Message } from "../../packages/ai/src/effect"
import * as Anthropic from "../../packages/ai/src/providers/anthropic"
import * as Google from "../../packages/ai/src/providers/google"
import * as OpenAICompatible from "../../packages/ai/src/providers/openai-compatible"
import { Effect, Stream } from "./effect"
import type { CallOptions, ModelRef, RustCall, RustEvent } from "./rust-bridge"

/** One model call in the shapes of today's engine. */
export type EngineCall = {
  model: ModelRef
  key?: string
  system?: string
  messages: readonly Message[]
  tools?: ReadonlyArray<{ name: string; description: string; inputSchema: Record<string, unknown> }>
  maxTokens?: number
  headers?: Record<string, string>
}

const plain = <T>(value: T) => JSON.parse(JSON.stringify(value)) as T

function engineModel({ provider, providerID, baseURL, id }: ModelRef, key: string | undefined) {
  // Without `false` a missing key would be looked up in the environment.
  const settings = { baseURL, apiKey: key ?? (false as const) }
  if (provider === "anthropic") return Anthropic.configure(settings).model(id)
  if (provider === "google") return Google.configure(settings).model(id)
  return OpenAICompatible.configure({ ...settings, provider: providerID }).model(id)
}

export const engineSdk = {
  async stream(call: EngineCall, options: CallOptions<LLMEvent> = {}): Promise<LLMEvent[]> {
    const events: LLMEvent[] = []
    const request = ai.request({
      model: engineModel(call.model, call.key), messages: [...call.messages], tools: call.tools ? [...call.tools] : [],
      ...(call.system === undefined ? {} : { system: call.system }), ...(call.maxTokens === undefined ? {} : { maxTokens: call.maxTokens }),
      ...(call.headers === undefined ? {} : { headers: call.headers }),
    })
    const run = LLMClient.stream(request, options.http ? { http: options.http } : {}).pipe(
      Stream.runForEach(event => Effect.sync(() => {
        events.push(event)
        options.onEvent?.(event)
      })),
      Effect.provide(AIClient.layer),
    )
    await Effect.runPromise(run, options.signal ? { signal: options.signal } : {})
    return events
  },
}

/** What an error of either TypeScript SDK says, in the words the Rust bridge uses. */
export function described(error: unknown, retryable = error instanceof AIError && isRetryable(error)) {
  const { reason, message } = error as { reason: { _tag: string; retryAfterMs?: number; http?: { response?: { status: number }; status?: number } }; message: string }
  return { reason: reason._tag, message, retryable, retryAfterMs: reason.retryAfterMs ?? null }
}

/** The packages the pinned SDK needs, taken from what is installed for this repository. Nothing is downloaded. */
const INSTALLED = ["effect", "aws4fetch", "google-auth-library", "@smithy/eventstream-codec", "@smithy/util-utf8", "@aws-sdk/credential-providers"]

export class PinnedSdk {
  private constructor(
    private readonly sdk: any,
    private readonly providers: Record<ModelRef["provider"], (settings: Record<string, unknown>) => any>,
    readonly version: string,
    /** Installed packages whose version is not the one the pinned commit asks for. */
    readonly otherVersions: string[],
  ) {}

  /** Unpacks `packages/ai` and `packages/schema` of the pinned commit into `work`, outside the repository. */
  static async load(root: string, pin: string, work: string) {
    const source = join(work, "upstream-ts")
    mkdirSync(join(source, "node_modules/@opencode"), { recursive: true })
    const archive = join(work, "upstream-ts.tar")
    const packed = spawnSync("git", ["archive", "--output=" + archive, pin, "packages/ai/src", "packages/ai/package.json", "packages/schema/src", "packages/schema/package.json"],
      { cwd: root, encoding: "utf8" })
    assert.equal(packed.status, 0, packed.stderr)
    assert.equal(spawnSync("tar", ["-xf", archive, "-C", source]).status, 0, "cannot unpack the pinned packages/ai")
    const manifest = JSON.parse(readFileSync(join(source, "packages/ai/package.json"), "utf8")) as { version: string; dependencies: Record<string, string> }
    const catalog = (JSON.parse(spawnSync("git", ["show", pin + ":package.json"], { cwd: root, encoding: "utf8" }).stdout) as { workspaces: { catalog: Record<string, string> } }).workspaces.catalog
    const otherVersions: string[] = []
    for (const name of INSTALLED) {
      const installed = realpathSync(join(root, "packages/ai/node_modules", name))
      const link = join(source, "node_modules", name)
      mkdirSync(dirname(link), { recursive: true })
      symlinkSync(installed, link)
      const { version } = JSON.parse(readFileSync(join(installed, "package.json"), "utf8")) as { version: string }
      const wanted = manifest.dependencies[name] === "catalog:" ? catalog[name] : manifest.dependencies[name]
      if (version !== wanted) otherVersions.push(`${name} ${version}, pinned ${wanted}`)
    }
    symlinkSync(join(source, "packages/schema"), join(source, "node_modules/@opencode/schema"))
    const at = join(source, "packages/ai/src")
    const [sdk, anthropic, google, compatible] = await Promise.all(
      ["effect.ts", "providers/anthropic.ts", "providers/google.ts", "providers/openai-compatible.ts"].map(file => import(join(at, file))))
    return new PinnedSdk(sdk, { anthropic: anthropic.anthropic, google: google.google, "openai-compatible": compatible.openaiCompatible }, manifest.version, otherVersions)
  }

  /** `AI.Service.stream`, the call `session/runner/step.ts` of the pinned engine makes. */
  async stream({ model, key, ...input }: RustCall): Promise<RustEvent[]> {
    const { ai, AI } = this.sdk
    const provider = this.providers[model.provider]({ baseURL: model.baseURL, apiKey: key ?? false, ...(model.provider === "openai-compatible" ? { provider: model.providerID } : {}) })
    const events: RustEvent[] = []
    await Effect.runPromise(Effect.gen(function* () {
      const service = yield* AI.Service
      yield* (service as any).stream(ai.request({ ...input, model: provider.model(model.id) })).pipe(
        Stream.runForEach((event: RustEvent) => Effect.sync(() => { events.push(plain(event)) })))
    }).pipe(Effect.provide(AI.layerFetch)) as Effect.Effect<void>)
    return events
  }

  describe(error: unknown) {
    return described(error, this.sdk.isRetryable(error))
  }
}
