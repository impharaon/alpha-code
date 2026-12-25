// codepuppy(I-01) ── OAuth 2.1 step-up (`403 insufficient_scope`). A connection cannot open a browser, so it holds bearer
// tokens only and the SDK fails the challenged request with the scope the server named. That request ends in needs_auth
// (client.ts, index.ts), and the scope is recorded here and requested by the next interactive login together with what
// the token already held, so signing in again grants what the tool needs instead of the same too-narrow scope.
import type { AuthProvider } from "@modelcontextprotocol/client"
import type { McpTarget } from "./target.js"

// Kept beside the provider, not on it: a shared connection carries only its provider from the server that opened it.
const recorders = new WeakMap<AuthProvider, (scope: string) => void>()

/** The same provider; a challenge for a wider scope than its token holds is reported to `record`. */
export function recordStepUpScope(provider: AuthProvider, record: (scope: string) => void): AuthProvider {
  recorders.set(provider, record)
  return provider
}

/** Records what a challenge asked for. False when no login of this provider could widen its scope. */
export function requestStepUp(provider: AuthProvider | undefined, scope: string | undefined): boolean {
  const record = provider && recorders.get(provider)
  if (!record) return false
  if (scope) record(scope)
  return true
}

/** Every scope token once, in order. The SDK's own `computeScopeUnion` would load the SDK before any server connects. */
export const scopeUnion = (...scopes: ReadonlyArray<string | undefined>): string | undefined =>
  [...new Set(scopes.flatMap((scope) => scope?.split(/\s+/).filter(Boolean) ?? []))].join(" ") || undefined

/** The configured server with the recorded scope added to the scope its login asks for (each token once, in order). */
export function withStepUpScope(target: McpTarget.Remote, scope: string | undefined): McpTarget.Remote {
  const oauth = target.config.oauth
  if (!scope || oauth === false) return target
  return { ...target, config: { ...target.config, oauth: { ...oauth, scope: scopeUnion(oauth?.scope, scope) } } }
}
