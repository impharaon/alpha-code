// codepuppy(I-01) ── OAuth 2.1 step-up (`403 insufficient_scope`). The SDK answers the challenge by asking the connection's
// provider to send the user to authorize the wider scope (the union of what was asked, what the token holds and what the
// challenge names). A connection cannot open a browser, so that provider refuses and the request ends in needs_auth
// (client.ts, index.ts). The scope the SDK asked for is recorded here and requested by the next interactive login, so
// signing in again grants what the tool needs instead of the same too-narrow scope.
import type { OAuthClientProvider } from "@modelcontextprotocol/client"
import { ConfigMCP } from "@opencode/schema/config/mcp"

/** The same provider; an authorization it is asked to start reports the scope it asked for first. */
export function recordStepUpScope(provider: OAuthClientProvider, record: (scope: string) => void): OAuthClientProvider {
  return {
    ...provider,
    redirectToAuthorization: (url) => {
      const scope = url.searchParams.get("scope")
      if (scope) record(scope)
      return provider.redirectToAuthorization(url)
    },
  }
}

/** The configured server with the recorded scope added to the scope its login asks for (each token once, in order). */
export function withStepUpScope(config: typeof ConfigMCP.Remote.Type, scope: string | undefined): typeof ConfigMCP.Remote.Type {
  if (!scope || config.oauth === false) return config
  const tokens = [...new Set([...(config.oauth?.scope ?? "").split(/\s+/), ...scope.split(/\s+/)].filter(Boolean))]
  return new ConfigMCP.Remote({ ...config, oauth: new ConfigMCP.OAuth({ ...config.oauth, scope: tokens.join(" ") }) })
}
