export * as Permission from "./permission.js"

import { makeLocationNode } from "@opencode/util/effect/app-node"
import { Context, Deferred, Effect, Layer, Schema } from "effect"
import { Permission } from "@opencode/schema/permission"
import type { Tool } from "@opencode/schema/tool"
import { Bus } from "./bus.js"
import { Location } from "./location.js"
import { Agent } from "./agent.js"
import { SessionErrors } from "./session/error.js"
import { SessionSchema } from "./session/schema.js"
import { SessionStore } from "./session/store.js"
import { Wildcard } from "./util/wildcard.js"
import { PermissionSaved } from "./permission/saved.js"
import { PluginHooks } from "./plugin/hooks.js"
// codepuppy(ADR-038, #668): the deadline failure ends the step and shows its own message, as a question dismissal does.
import { QuestionTool } from "./tool/plugin/question.js"
import { isCodePuppyPolicyRequest } from "@opencode/schema/codepuppy-tool-policy" // codepuppy(I-05)
import { codepuppyEngineSettings } from "@opencode/util/codepuppy-bootstrap" // codepuppy(ADR-038, #1698)
import type { PermissionEvaluation } from "@opencode/plugin/effect/permission" // codepuppy(#2000 U-53)
import type { PermissionEvaluationSave } from "@opencode/plugin/codepuppy-permission" // codepuppy(#2000 U-53)

const PermissionEffect = Permission.Effect
export { PermissionEffect as Effect }
export { Rule, Ruleset } from "@opencode/schema/permission"
const missingAgentPermissions: Permission.Ruleset = [{ action: "*", resource: "*", effect: "deny" }]

export const ID = Permission.ID
export type ID = typeof ID.Type

export const Source = Permission.Source
export type Source = typeof Source.Type

export const Request = Permission.Request
export type Request = typeof Request.Type

export const Reply = Permission.Reply
export type Reply = typeof Reply.Type

export interface AssertInput extends Omit<Request, "id" | "message"> {
  readonly id?: ID
  readonly agent?: Agent.ID
}

/** The requester fields of a permission request made by a tool call. */
export const invocation = (context: Pick<Tool.Context, "sessionID" | "agent" | "messageID" | "id">) => ({
  sessionID: context.sessionID,
  agent: context.agent,
  source: { type: "tool" as const, messageID: context.messageID, id: context.id },
})

export interface ReplyInput {
  readonly requestID: ID
  readonly reply: Reply
  readonly message?: string
}

export interface AskResult {
  readonly id: ID
  readonly effect: Permission.Effect
}

export { Event } from "@opencode/schema/permission"

/**
 * Rules that settle a request which would otherwise ask, for work nobody is present to answer, such as a schedule's
 * check. A request they do not allow is denied. Configured denies still win, as they are evaluated first.
 */
export const Unattended = Context.Reference<Permission.Ruleset | undefined>("@opencode/Permission/Unattended", {
  defaultValue: () => undefined,
})

export class DeclinedError extends Schema.TaggedError<DeclinedError>()("Permission.DeclinedError", {}) {}

export class CorrectedError extends Schema.TaggedError<CorrectedError>()("Permission.CorrectedError", {
  feedback: Schema.String,
}) {
  override get message() {
    return this.feedback
  }
}

export class BlockedError extends Schema.TaggedError<BlockedError>()("Permission.BlockedError", {
  rules: Permission.Ruleset,
  permission: Schema.String,
  resources: Schema.Array(Schema.String),
  reason: Schema.String.pipe(Schema.optional),
}) {
  override get message() {
    return this.reason ?? `Permission denied: ${this.permission}`
  }
}

export class NotFoundError extends Schema.TaggedError<NotFoundError>()("Permission.NotFoundError", {
  requestID: ID,
}) {}

export type Error = BlockedError | CorrectedError

// codepuppy(ADR-038, #668, #1698) ── an approval request nobody answers fails by name after a deadline; it never allows.
// 300 s by default; Code Puppy's bootstrap document (`permission.askTimeoutMs`, written by the desktop main process from
// CODEPUPPY_PERMISSION_ASK_TIMEOUT_MS) overrides it. Without a document (the in-repo CLI host) the variable itself does,
// through the one compatibility reader `codepuppyEngineSettings` (packages/util/src/codepuppy-bootstrap.ts); any value that is not
// a positive integer of milliseconds falls back to the default — never to "no deadline". Read on every request (below).

type UnansweredInput = { action: string; resources: ReadonlyArray<string>; timeoutMs: number }
let unansweredClass: (new (input: UnansweredInput) => QuestionTool.CancelledError) | undefined

/**
 * The named deadline failure. It extends the question tool's dismissal so the session runner ends the step and
 * writes this message on the tool call (`session/runner/step.ts` passes a dismissal's message through; a plain
 * decline would read "The user declined this tool call", which is not what happened). Created on first use: the
 * question module imports this one, so its class is only touched at call time.
 */
export function unansweredError(input: UnansweredInput): QuestionTool.CancelledError {
  unansweredClass ??= class UnansweredError extends QuestionTool.CancelledError {
    readonly unanswered = true as const
    readonly detail: string
    constructor(value: UnansweredInput) {
      super()
      // The 0.1.26 text (v1 permission/index.ts UnansweredError): the desktop's tool card recognises its first line
      // (tool-card-model.ts PERMISSION_ASK_TIMEOUT_PATTERN) and the model reads the same sentence.
      this.detail =
        `审批请求等待 ${Math.round(value.timeoutMs / 1000)} 秒无人应答,已按 fail-closed 结束:本次操作**没有**被放行。\n` +
        `请求:permission=${value.action} patterns=${JSON.stringify(value.resources)}\n` +
        `常见原因:审批对话框所在的会话页没有打开(切到了别的会话/别的页面),或审批面未连上本会话。\n` +
        `下一步:回到该会话页后重试这次操作;若这类操作应当长期放行,把它写进 permission 规则(config 里配成 allow),不要靠等待。`
    }
    override get message() {
      return this.detail
    }
  }
  return new unansweredClass(input)
}
// codepuppy(ADR-038) ── end

export function evaluate(action: string, resource: string, ...rulesets: Permission.Ruleset[]): Permission.Rule {
  return (
    rulesets
      .flat()
      .findLast((rule) => Wildcard.match(action, rule.action) && Wildcard.match(resource, rule.resource)) ?? {
      action,
      resource: "*",
      effect: "ask",
    }
  )
}

export function merge(...rulesets: Permission.Ruleset[]): Permission.Ruleset {
  return rulesets.flat()
}

export interface Interface {
  readonly close: Effect.Effect<void>
  readonly ask: (input: AssertInput) => Effect.Effect<AskResult, SessionErrors.NotFoundError>
  readonly assert: (input: AssertInput) => Effect.Effect<void, Error | SessionErrors.NotFoundError>
  /** Fails only when the rules deny the request; never asks the user. */
  readonly assertNotDenied: (input: AssertInput) => Effect.Effect<void, BlockedError | SessionErrors.NotFoundError>
  /** True only when the rules already allow the request; never asks the user. */
  readonly allows: (input: AssertInput) => Effect.Effect<boolean, SessionErrors.NotFoundError>
  readonly reply: (input: ReplyInput) => Effect.Effect<void, NotFoundError>
  readonly get: (id: ID) => Effect.Effect<Request | undefined>
  readonly forSession: (sessionID: SessionSchema.ID) => Effect.Effect<ReadonlyArray<Request>>
  readonly list: () => Effect.Effect<ReadonlyArray<Request>>
}

export class Service extends Context.Service<Service, Interface>()("@opencode/Permission") {}

interface Pending {
  readonly request: Request
  readonly agent?: Agent.ID
  readonly deferred: Deferred.Deferred<void, DeclinedError | CorrectedError>
}

const layer = Layer.effect(
  Service,
  Effect.gen(function* () {
    const bus = yield* Bus.Service
    // codepuppy(I-13 L1): upstream's `const location = yield* Location.Service` was here; only the removed saved-approval merge used it.
    const agents = yield* Agent.Service
    const sessions = yield* SessionStore.Service
    // codepuppy(I-13 L1): upstream's `const saved = yield* PermissionSaved.Service` was here; only the removed saved-approval merge used it.
    const hooks = yield* PluginHooks.Service
    const pending = new Map<ID, Pending>()
    // codepuppy(#1128 §4.4, I-05) ── "allow for this session" as in 0.1.26: an always reply grants (action, each save
    // item) to its session only, in this service's memory — never the session row, never the project's saved approvals,
    // not inherited by sessions created later, gone when the engine stops. It settles asks only: configured denies are
    // decided before it is merged (evaluateInput). Design upgrade-fewer-takeovers §4 contract A.
    const sessionGrants = new Map<SessionSchema.ID, Permission.Rule[]>()
    // codepuppy ── end
    let closed = false

    const close = Effect.gen(function* () {
      closed = true
      yield* Effect.forEach(Array.from(pending.values()), (item) =>
        bus
          .publish(Permission.Event.Replied, {
            sessionID: item.request.sessionID,
            requestID: item.request.id,
            reply: "reject",
          })
          .pipe(Effect.ensuring(Deferred.fail(item.deferred, new DeclinedError()))),
      )
      pending.clear()
      sessionGrants.clear() // codepuppy(I-05)
    }).pipe(Effect.uninterruptible)
    yield* Effect.addFinalizer(() => close)

    // codepuppy(I-13 L1) ── the project's saved approvals take no part in a decision (upstream merged them after the
    // configured rules as allow). A fenced process can write the engine database, and Code Puppy never writes them: "allow
    // for this session" is the in-memory grant above. The PermissionSaved service and its routes are unchanged.
    // DESIGN-engine-config-fence §4.6, D8.
    // codepuppy ── end

    const configured = Effect.fnUntraced(function* (sessionID: SessionSchema.ID, agentID?: Agent.ID) {
      const session = yield* sessions.get(sessionID)
      if (!session) return yield* new SessionErrors.NotFoundError({ sessionID })
      const agent = yield* agents.resolve(agentID ?? session.agent)
      // codepuppy(I-13 L2) ── only deny entries of the session row take part. The row lives in the engine database, which a
      // fenced process can write; Code Puppy writes only deny there. ask is dropped too: it sorts after the agent's rules and
      // would soften a tier's static deny into a question. DESIGN-engine-config-fence §4.6, D9.
      return merge(agent?.permissions ?? missingAgentPermissions, (session.permissions ?? []).filter((rule) => rule.effect === "deny"))
      // codepuppy ── end
    })

    function denied(input: Pick<Request, "action" | "resources">, rules: Permission.Ruleset) {
      return input.resources.some((resource) => evaluate(input.action, resource, rules).effect === "deny")
    }

    function relevant(input: AssertInput, rules: Permission.Ruleset) {
      return rules.filter((rule) => Wildcard.match(input.action, rule.action))
    }

    const evaluateInput = Effect.fnUntraced(function* (input: AssertInput) {
      const rules = yield* configured(input.sessionID, input.agent)
      if (denied(input, rules)) return { effect: "deny" as const, rules }
      const all = [...rules, ...(sessionGrants.get(input.sessionID) ?? [])] // codepuppy(I-05, I-13 L1)
      const effects = input.resources.map((resource) => evaluate(input.action, resource, all).effect)
      const effect: Permission.Effect = effects.includes("ask") ? "ask" : "allow"
      // codepuppy(#2000 U-53): the event also carries what "always allow" saves; a hook may narrow it on this same object.
      const evaluation: PermissionEvaluation & PermissionEvaluationSave = {
        sessionID: input.sessionID,
        agent: input.agent,
        action: input.action,
        resources: input.resources,
        metadata: input.metadata,
        source: input.source,
        effect,
        save: input.save,
      }
      const event = yield* hooks.trigger("permission", "evaluate", evaluation)
      const unattended = yield* Unattended
      if (event.effect !== "ask" || unattended === undefined)
        return { effect: event.effect, message: event.message, rules: all, save: evaluation.save }
      const settled = [...all, ...unattended]
      const allowed = input.resources.every((resource) => evaluate(input.action, resource, settled).effect === "allow")
      if (allowed) return { effect: "allow" as const, rules: all }
      return {
        effect: "deny" as const,
        message: `Permission ${input.action} needs approval, and nobody is present to give it`,
        rules: all,
      }
    })

    function request(input: AssertInput, message?: string): Request {
      return {
        id: input.id ?? ID.create(),
        sessionID: input.sessionID,
        action: input.action,
        resources: input.resources,
        save: input.save,
        // Tools copy optional inputs straight into metadata; undefined values are not JSON and would
        // fail the HttpApi response encoder when clients list pending requests.
        metadata:
          input.metadata &&
          Object.fromEntries(Object.entries(input.metadata).filter(([, value]) => value !== undefined)),
        source: input.source,
        message,
      }
    }

    const create = (request: Request, agent?: Agent.ID) =>
      Effect.uninterruptible(
        Effect.gen(function* () {
          const deferred = yield* Deferred.make<void, DeclinedError | CorrectedError>()
          const item = { request, agent, deferred }
          if (closed) {
            yield* Deferred.fail(deferred, new DeclinedError())
            return item
          }
          if (pending.has(request.id))
            return yield* Effect.die(new Error(`Duplicate pending permission ID: ${request.id}`))
          pending.set(request.id, item)
          yield* bus
            .publish(Permission.Event.Asked, request)
            .pipe(Effect.onError(() => Effect.sync(() => pending.delete(request.id))))
          return item
        }),
      )

    const ask = Effect.fn("Permission.ask")(function* (input: AssertInput) {
      if (closed) return { id: input.id ?? ID.create(), effect: "deny" as const }
      const result = yield* evaluateInput(input)
      const value = request({ ...input, save: "save" in result ? result.save : input.save }, result.message)
      if (result.effect === "ask") yield* create(value, input.agent)
      return { id: value.id, effect: result.effect }
    })

    const assert = Effect.fn("Permission.assert")((input: AssertInput) =>
      Effect.gen(function* () {
        if (closed) return yield* Effect.die(new DeclinedError())
        const result = yield* evaluateInput(input)
        return yield* Effect.uninterruptibleMask((restore) =>
          Effect.gen(function* () {
            if (result.effect === "deny") {
              return yield* new BlockedError({
                rules: relevant(input, result.rules),
                permission: input.action,
                resources: input.resources,
                reason: result.message,
              })
            }
            if (result.effect === "allow") return
            const item = yield* create(request({ ...input, save: "save" in result ? result.save : input.save }, result.message), input.agent)
            // codepuppy(ADR-038): bounded wait; at the deadline only this request ends (no cascade), its card is
            // retracted with a replied event, and the call fails by name.
            const timeoutMs = codepuppyEngineSettings().askTimeoutMs
            const bounded = Deferred.await(item.deferred).pipe(
              Effect.timeoutOrElse({
                duration: timeoutMs,
                orElse: () =>
                  Effect.gen(function* () {
                    if (!pending.delete(item.request.id)) return yield* Deferred.await(item.deferred)
                    yield* bus.publish(Permission.Event.Replied, {
                      sessionID: item.request.sessionID,
                      requestID: item.request.id,
                      reply: "reject",
                    })
                    return yield* Effect.die(
                      unansweredError({ action: item.request.action, resources: item.request.resources, timeoutMs }),
                    )
                  }),
              }),
            )
            return yield* restore(bounded).pipe(
              // Deliberate defect tunnel: leaves wrap execution in blanket `mapError`, which
              // must not convert a user's decline into model-facing tool output. The decline
              // resurfaces as a typed failure at SessionModelRequest.executeTool. A decline
              // WITH feedback (CorrectedError) intentionally stays typed so the leaf can turn
              // it into ToolFailure and the model continues.
              Effect.catchTag("Permission.DeclinedError", (error) => Effect.die(error)),
              Effect.ensuring(
                Effect.sync(() => {
                  pending.delete(item.request.id)
                }),
              ),
            )
          }),
        )
      }),
    )

    const assertNotDenied = Effect.fn("Permission.assertNotDenied")(function* (input: AssertInput) {
      const result = yield* evaluateInput(input)
      if (result.effect !== "deny") return
      return yield* new BlockedError({
        rules: relevant(input, result.rules),
        permission: input.action,
        resources: input.resources,
        reason: result.message,
      })
    })

    const allows = Effect.fn("Permission.allows")(function* (input: AssertInput) {
      if (closed) return false
      return (yield* evaluateInput(input)).effect === "allow"
    })

    const reply = Effect.fn("Permission.reply")((input: ReplyInput) =>
      Effect.uninterruptible(
        Effect.gen(function* () {
          const existing = pending.get(input.requestID)
          if (!existing) return yield* new NotFoundError({ requestID: input.requestID })
          yield* bus.publish(Permission.Event.Replied, {
            sessionID: existing.request.sessionID,
            requestID: existing.request.id,
            reply: input.reply,
          })

          if (input.reply === "reject") {
            yield* Deferred.fail(
              existing.deferred,
              input.message ? new CorrectedError({ feedback: input.message }) : new DeclinedError(),
            )
            pending.delete(input.requestID)
            for (const [id, item] of pending) {
              if (item.request.sessionID !== existing.request.sessionID) continue
              yield* bus.publish(Permission.Event.Replied, {
                sessionID: item.request.sessionID,
                requestID: item.request.id,
                reply: "reject",
              })
              // Feedback applies to the whole batch, so parallel asks don't end the step.
              yield* Deferred.fail(
                item.deferred,
                input.message ? new CorrectedError({ feedback: input.message }) : new DeclinedError(),
              )
              pending.delete(id)
            }
            return
          }

          if (input.reply === "always" && existing.request.save?.length) {
            // codepuppy(#1128 §4.4, I-05) ── the session's in-memory grant replaces upstream's project-level saved approval.
            const added = existing.request.save.map((resource) => ({ action: existing.request.action, resource, effect: "allow" as const }))
            sessionGrants.set(existing.request.sessionID, [...(sessionGrants.get(existing.request.sessionID) ?? []), ...added])
            // codepuppy ── end
          }
          yield* Deferred.succeed(existing.deferred, undefined)
          pending.delete(input.requestID)
          if (input.reply !== "always" || !existing.request.save?.length) return

          for (const [id, item] of pending) {
            if (item.request.sessionID !== existing.request.sessionID) continue // codepuppy(I-05): the cascade stays in the session
            if (isCodePuppyPolicyRequest(item.request.metadata)) continue // codepuppy(I-05): only its own card settles a Code Puppy policy ask
            const result = yield* evaluateInput({ ...item.request, agent: item.agent }).pipe(
              Effect.catchTag("Session.NotFoundError", () => Effect.undefined),
            )
            if (result?.effect !== "allow") continue
            yield* bus.publish(Permission.Event.Replied, {
              sessionID: item.request.sessionID,
              requestID: item.request.id,
              reply: "always",
            })
            yield* Deferred.succeed(item.deferred, undefined)
            pending.delete(id)
          }
        }),
      ),
    )

    const list = Effect.fn("Permission.list")(function* () {
      return Array.from(pending.values(), (item) => item.request)
    })

    const get = Effect.fn("Permission.get")(function* (id: ID) {
      return pending.get(id)?.request
    })

    const forSession = Effect.fn("Permission.forSession")(function* (sessionID: SessionSchema.ID) {
      return Array.from(pending.values(), (item) => item.request).filter((request) => request.sessionID === sessionID)
    })

    return Service.of({ ask, assert, assertNotDenied, allows, reply, get, forSession, list, close })
  }),
)

export const node = makeLocationNode({
  service: Service,
  layer,
  deps: [Bus.node, Location.node, Agent.node, SessionStore.node, PermissionSaved.node, PluginHooks.node],
})
