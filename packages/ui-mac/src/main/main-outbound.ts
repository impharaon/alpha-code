// Main installs its transport at the composition root. This module also belongs to Node/sidecar
// import closures, so it must never import Electron or authentication services.
let transport: typeof fetch | undefined
export function setMainOutboundFetch(next: typeof fetch): void { transport = next }
export const mainOutboundFetch = ((input: string | URL | Request, init?: RequestInit) =>
  (transport ?? fetch)(input, init)) as typeof fetch
