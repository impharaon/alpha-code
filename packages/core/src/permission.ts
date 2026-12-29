export * as Permission from "./permission.js"

import { makeLocationNode } from "@opencode/util/effect/app-node"
import { isRecord } from "@opencode/util/record"
import path from "node:path"
import { Context, Deferred, Effect, Layer, Option, Schema, Scope, Stream } from "effect"
import { Permission } from "@opencode/schema/permission"
import type { Tool } from "@opencode/schema/tool"
import { Bus } from "./bus.js"
import { Config } from "./config.js"
import { Environment } from "./environment/index.js"
import { Location } from "./location.js"
import { Machines } from "./machine/machines.js"
import { ManagedPolicy } from "./managed-policy.js"
import { Agent } from "./agent.js"
import { SessionErrors } from "./session/error.js"
import { SessionEvent } from "./session/event.js"
import { InteractionSettlement } from "./session/interaction-settlement.js"
import { SessionSchema } from "./session/schema.js"
import { SessionStore } from "./session/store.js"
import { PermissionPolicy } from "./permission/policy.js"
import { PermissionSaved } from "./permission/saved.js"
import { approvalRulesAway } from "./plugin/codepuppy-activation.js" // codepuppy(#366)
import { PluginHooks } from "./plugin/hooks.js"
// codepuppy(ADR-038, #668): the deadline failure ends the step and shows its own message, as a question dismissal does.
import type { QuestionTool } from "./tool/plugin/question.js" // codepuppy(ADR-038)
import { isCodePuppyPolicyRequest } from "@opencode/schema/codepuppy-tool-policy" // codepuppy(I-05)
import { codepuppyEngineSettings } from "@opencode/util/codepuppy-bootstrap" // codepuppy(ADR-038, #1698)
import type { PermissionEvaluation } from "@opencode/plugin/effect/permission" // codepuppy(#2000 U-53)
import type { PermissionEvaluationSave } from "@opencode/plugin/codepuppy-permission" // codepuppy(#2000 U-53)

export * as Policy from "./permission/policy.js"
const PermissionEffect = Permission.Effect
export { PermissionEffect as Effect }
export { Rule, Ruleset } from "@opencode/schema/permission"
const missingAgentPermissions: Permission.Ruleset = [{ action: "*", resource: "*", effect: "deny" }]
// codepuppy(#366): the reason the model reads when our plugin, which holds the approval rules, is not active in the folder.
const approvalRulesReason = {
  missing:
    "Code Puppy's approval rules are not active in this folder, so nothing was run. Restarting the engine brings them back.",
  reloading: "Code Puppy's approval rules are being reloaded in this folder, so nothing was run. Try again.",
}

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

export class CancelledError extends Schema.TaggedError<CancelledError>()("Permission.CancelledError", {}) {
  override get message() {
    return "Permission request cancelled because the location shut down."
  }
}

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

export class AlreadyExistsError extends Schema.TaggedError<AlreadyExistsError>()("Permission.AlreadyExistsError", {
  requestID: ID,
}) {
  override get message() {
    return `Permission request already pending: ${this.requestID}`
  }
}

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
 * decline would read "The user declined this tool call", which is not what happened). `CancelledError` above would not
 * do: the runner keeps that turn to resume after a restart, which would ask again. Loaded on first use, because the
 * question module reaches this one through Code Mode and file access.
 */
export async function unansweredError(input: UnansweredInput): Promise<QuestionTool.CancelledError> {
  const question = await import("./tool/plugin/question.js")
  unansweredClass ??= class UnansweredError extends question.CancelledError {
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

export { type EvaluateOptions, ignoresCase, pathActions } from "./permission/policy.js"

/** Path case-sensitivity options for the enclosing Location and any paired machines. */
export const evaluateOptions = Effect.gen(function* () {
  const environment = Option.getOrUndefined(yield* Effect.serviceOption(Environment.Service))
  const location = Option.getOrUndefined(yield* Effect.serviceOption(Location.Service))
  const machines = Option.getOrUndefined(yield* Effect.serviceOption(Machines.Service))
  const isServerLocation =
    (!environment || environment.id === Environment.localID) && location?.workspaceID === undefined
  const caseInsensitive = locationCaseInsensitive(environment, location)
  const machineCaseInsensitive =
    isServerLocation && machines
      ? (machine: string) => machines.caseInsensitive(Environment.ID.make(machine))
      : undefined
  if (caseInsensitive === undefined && machineCaseInsensitive === undefined) return undefined
  return {
    ...(caseInsensitive !== undefined ? { caseInsensitive } : {}),
    ...(machineCaseInsensitive ? { machineCaseInsensitive } : {}),
  } satisfies PermissionPolicy.EvaluateOptions
})

function locationCaseInsensitive(environment?: Environment.Interface, location?: Location.Interface) {
  if (environment && !environment.local) return environment.caseInsensitive ?? environment.path === path.win32
  if (location?.workspaceID !== undefined) return false
  return environment?.caseInsensitive
}

/**
 * What "Allow always" saves for a web URL: its site, so approving one page doesn't allow every URL. Rules match the URL
 * as written, so the site is kept as written, with and without a path. The site ends where URL parsing ends it,
 * including at `\`, which parsers treat as `/`. A URL with credentials or whitespace in its site
 * (`https://opencode.ai@evil.com` goes to evil.com) saves only itself. Rules treat `*` and `?` as wildcards, so a site
 * with either, such as `https://*`, gets no pattern, and neither does an unusual URL with either: no "Allow always".
 */
export function site(url: string) {
  const origin = /^https?:\/\/[^/\\?#@\s*]+(?=[/\\?#]|$)/i.exec(url)?.[0]
  if (origin) return [origin, `${origin}/*`]
  return /[*?]/.test(url) ? [] : [url]
}

export function evaluate(action: string, resource: string, ...rulesets: Permission.Ruleset[]): Permission.Rule {
  return PermissionPolicy.evaluate(PermissionPolicy.fromRules(...rulesets), action, resource)
}

/** True when every resource for `action` is denied; trailing narrow denies preserve a blanket deny while any `allow` or `ask` keeps the action reachable. */
export function isActionDenied(action: string, ...rulesets: Permission.Ruleset[]): boolean {
  return PermissionPolicy.isActionDenied(PermissionPolicy.fromRules(...rulesets), action)
}

export interface Interface {
  readonly close: Effect.Effect<void>
  readonly ask: (input: AssertInput) => Effect.Effect<AskResult, SessionErrors.NotFoundError | AlreadyExistsError>
  readonly assert: (input: AssertInput) => Effect.Effect<void, Error | SessionErrors.NotFoundError>
  /** Fails only when the rules deny the request; never asks the user. */
  readonly assertNotDenied: (input: AssertInput) => Effect.Effect<void, BlockedError | SessionErrors.NotFoundError>
  /** True only when the rules already allow the request; never asks the user. */
  readonly allows: (input: AssertInput) => Effect.Effect<boolean, SessionErrors.NotFoundError>
  readonly reply: (input: ReplyInput) => Effect.Effect<void, NotFoundError>
  readonly get: (id: ID) => Effect.Effect<Request | undefined>
  readonly forSession: (sessionID: SessionSchema.ID) => Effect.Effect<ReadonlyArray<Request>>
  readonly list: () => Effect.Effect<ReadonlyArray<Request>>
  /**
   * Marks `call` as made by `parent`, such as a call inside a Code Mode program. It has an ID of its own but no row,
   * so until the scope closes, requests naming it as their source show on `parent`'s row.
   */
  readonly nested: (call: Tool.CallID, parent: Tool.CallID) => Effect.Effect<void, never, Scope.Scope>
}

export class Service extends Context.Service<Service, Interface>()("@opencode/Permission") {}

interface Pending {
  readonly request: Request
  readonly agent?: Agent.ID
  readonly deferred: Deferred.Deferred<void, DeclinedError | CancelledError | CorrectedError>
}

const layer = Layer.effect(
  Service,
  Effect.gen(function* () {
    const bus = yield* Bus.Service
    const config = yield* Config.Service
    // codepuppy(I-13 L1, #366): upstream's line; its saved-approval merge is gone, `evaluateInput` asks with it for our approval rules.
    const location = yield* Location.Service
    const agents = yield* Agent.Service
    const sessions = yield* SessionStore.Service
    // codepuppy(I-13 L1): upstream's `const saved = yield* PermissionSaved.Service` was here; only the removed saved-approval merge used it.
    const hooks = yield* PluginHooks.Service
    const options = yield* evaluateOptions
    const pending = new Map<ID, Pending>()
    // codepuppy(#1128 §4.4, I-05) ── "allow for this session" as in 0.1.26: an always reply grants (action, each save
    // item) to its session only, in this service's memory — never the session row, never the project's saved approvals,
    // not inherited by sessions created later, gone when the engine stops. It settles asks only: configured denies are
    // decided before it is merged (evaluateInput). Design upgrade-fewer-takeovers §4 contract A.
    const sessionGrants = new Map<SessionSchema.ID, Permission.Rule[]>()
    // codepuppy ── end
    const parents = new Map<string, Tool.CallID>()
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
          .pipe(Effect.ensuring(Deferred.fail(item.deferred, new CancelledError()))),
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
      return PermissionPolicy.fromRules(
        agent?.permissions ?? missingAgentPermissions,
        (session.permissions ?? []).filter((rule) => rule.effect === "deny"),
      )
      // codepuppy ── end
    })

    const nested: Interface["nested"] = (call, parent) =>
      Effect.acquireRelease(
        // A call nested in a nested call shows on the row the outer one shows on.
        Effect.sync(() => void parents.set(call, parents.get(parent) ?? parent)),
        () => Effect.sync(() => void parents.delete(call)),
      )

    function row(source: AssertInput["source"]) {
      const parent = source && parents.get(source.id)
      return parent ? { ...source, id: parent } : source
    }

    const evaluateInput = Effect.fnUntraced(function* (input: AssertInput) {
      const statements = ManagedPolicy.statements(yield* config.entries())
      const base = yield* configured(input.sessionID, input.agent)
      if (PermissionPolicy.evaluateAll(base, input.action, input.resources, options) === "deny")
        return { effect: "deny" as const, policy: base }
      const policy = ManagedPolicy.toolPolicy(statements, input, options)
      if (policy?.effect === "deny") return { effect: "deny" as const, message: policy.message, policy: base }
      const saveDenied = ManagedPolicy.saveDenied(statements, input, options)
      // codepuppy(I-05, I-13 L1): the session's in-memory grants take the place of upstream's saved approvals; `fallback` settles asks only.
      const grants = PermissionPolicy.fromRules(sessionGrants.get(input.sessionID) ?? [])
      const effective = saveDenied ? base : PermissionPolicy.fallback(base, grants)
      const effect = PermissionPolicy.evaluateAll(effective, input.action, input.resources, options)
      // codepuppy(#2000 U-53): the event also carries what "always allow" saves; a hook may narrow it on this same object.
      const evaluation: PermissionEvaluation & PermissionEvaluationSave = {
        sessionID: input.sessionID,
        agent: input.agent,
        action: input.action,
        resources: input.resources,
        metadata: input.metadata,
        source: row(input.source),
        effect,
        save: input.save,
      }
      const awayBefore = approvalRulesAway(location) // codepuppy(#366)
      const event = yield* hooks.trigger("permission", "evaluate", evaluation)
      // codepuppy(#366): asked on both sides of the hooks, so that no judgement slips through while our plugin is taken out
      // or put back.
      const away = approvalRulesAway(location) ?? awayBefore
      if (away) return { effect: "deny" as const, message: approvalRulesReason[away], policy: effective }
      const unattended = yield* Unattended
      if (event.effect !== "deny" && policy?.effect === "ask") {
        if (unattended === undefined)
          return { effect: "ask" as const, message: event.message, policy: effective, required: true }
        return {
          effect: "deny" as const,
          message: `Permission ${input.action} needs approval, and nobody is present to give it`,
          policy: effective,
        }
      }
      const save = saveDenied ? undefined : evaluation.save // codepuppy(#2000 U-53)
      if (event.effect !== "ask" || unattended === undefined)
        return { effect: event.effect, message: event.message, policy: effective, save }
      // When an evaluate hook downgraded `allow` to `ask`, unattended rules must explicitly allow the request
      // rather than inheriting the pre-hook `allow` from `effective`.
      const settled =
        effect === "ask" ? PermissionPolicy.override(effective, unattended) : PermissionPolicy.fromRules(unattended)
      if (
        (effect === "ask" || input.resources.length > 0) &&
        PermissionPolicy.evaluateAll(settled, input.action, input.resources, options) === "allow"
      )
        return { effect: "allow" as const, policy: effective }
      return {
        effect: "deny" as const,
        message: `Permission ${input.action} needs approval, and nobody is present to give it`,
        policy: effective,
      }
    })

    const blocked = (
      input: AssertInput,
      result: { readonly policy: PermissionPolicy.Policy; readonly message?: string },
    ) =>
      new BlockedError({
        rules: PermissionPolicy.relevant(result.policy, input.action),
        permission: input.action,
        resources: input.resources,
        reason: result.message,
      })

    function request(
      input: AssertInput,
      result: { readonly message?: string; readonly required?: boolean; readonly save?: readonly string[] },
    ): Request {
      const base = input.metadata && withoutUndefined(input.metadata)
      const metadata = result.required ? { ...base, required: true } : base
      return {
        id: input.id ?? ID.create(),
        sessionID: input.sessionID,
        action: input.action,
        resources: input.resources,
        save: result.save,
        metadata,
        source: row(input.source),
        message: result.message,
      }
    }

    const create = (request: Request, agent?: Agent.ID) =>
      Effect.uninterruptible(
        Effect.gen(function* () {
          const deferred = yield* Deferred.make<void, DeclinedError | CancelledError | CorrectedError>()
          const item = { request, agent, deferred }
          if (closed) {
            yield* Deferred.fail(deferred, new CancelledError())
            return item
          }
          if (pending.has(request.id)) return yield* new AlreadyExistsError({ requestID: request.id })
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
      const value = request(input, result)
      if (result.effect === "ask") yield* create(value, input.agent)
      return { id: value.id, effect: result.effect }
    })

    const assert = Effect.fn("Permission.assert")((input: AssertInput) =>
      Effect.gen(function* () {
        // A running step still borrows this Location after reload. Only creating a prompt needs an open Location.
        const result = yield* evaluateInput(input)
        return yield* Effect.uninterruptibleMask((restore) =>
          Effect.gen(function* () {
            if (result.effect === "deny") return yield* blocked(input, result)
            if (result.effect === "allow") return
            const item = yield* create(request(input, result), input.agent).pipe(
              // Internal callers never supply a request ID, so a duplicate is a defect here, not caller input.
              Effect.catchTag("Permission.AlreadyExistsError", (error) => Effect.die(error)),
            )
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
                    return yield* Effect.flatMap(
                      Effect.promise(() =>
                        unansweredError({ action: item.request.action, resources: item.request.resources, timeoutMs }),
                      ),
                      Effect.die,
                    )
                  }),
              }),
            )
            return yield* restore(bounded).pipe(
              // Raise defects so tool mapError handlers can't turn a stop into a regular tool result.
              // SessionModelRequest recovers them. Corrections stay typed so the model gets the feedback.
              Effect.catchTag(["Permission.DeclinedError", "Permission.CancelledError"], Effect.die),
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
      return yield* blocked(input, result)
    })

    const allows = Effect.fn("Permission.allows")(function* (input: AssertInput) {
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
              if (item.request.source?.messageID !== existing.request.source?.messageID) continue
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
            if (item.request.metadata?.required === true) continue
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

    // Standalone asks have no awaiting fiber, so a Session delete must reject them at the owner.
    yield* bus.subscribe(SessionEvent.Deleted).pipe(
      Stream.runForEach((event) =>
        InteractionSettlement.settle({ sessionID: event.data.sessionID, permission: { forSession, reply } }),
      ),
      Effect.forkScoped({ startImmediately: true }),
    )

    return Service.of({ ask, assert, assertNotDenied, allows, reply, get, forSession, list, nested, close })
  }),
)

// Tools copy optional inputs straight into metadata, nested objects included; undefined values are not JSON
// and would fail the HttpApi response encoder when clients list pending requests.
function withoutUndefined(record: Record<string, unknown>): Record<string, unknown> {
  return Object.fromEntries(
    Object.entries(record)
      .filter(([, value]) => value !== undefined)
      .map(([key, value]) => [key, isRecord(value) ? withoutUndefined(value) : value]),
  )
}

export const node = makeLocationNode({
  service: Service,
  layer,
  deps: [
    Bus.node,
    Config.node,
    Environment.node,
    Location.node,
    Machines.node,
    Agent.node,
    SessionStore.node,
    PermissionSaved.node,
    PluginHooks.node,
  ],
})
