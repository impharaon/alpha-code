// The host sends every request of the engine through its policy proxy by installing Node's global dispatcher before it imports
// the engine (sidecar.ts `useEnvProxy`). Since 2.6.7 the engine also bundles the npm `undici`, for client certificates
// (core/effect/client-tls), and that package puts a dispatcher of its own in Node's place the moment it loads: from then on
// Node's `fetch` leaves the machine directly. The bundled copy keeps its own slot and leaves Node's alone; its only caller
// passes a dispatcher with every request, and that one goes through the proxy as well (below). Judged on the built engine by
// net-failure-real-stack.test.ts.
const INSTALL = `if (getGlobalDispatcher() === undefined) {
  setGlobalDispatcher(new Agent())
}`
const OWN_SLOT = `if (getGlobalDispatcher() === undefined) {
  Object.defineProperty(globalThis, globalDispatcher, { value: new Agent(), writable: true, enumerable: false, configurable: false })
}`

/** The rewritten source of undici's `lib/global.js`, or undefined for any other file. */
export function keepHostDispatcher(code: string, file: string): string | undefined {
  if (!/\/undici\/lib\/global\.js$/.test(file)) return
  if (code.split(INSTALL).length !== 2) throw new Error(`${file}: undici installs its global dispatcher another way now; read it again before the engine ships`)
  return code.replace(INSTALL, OWN_SLOT)
}

const CERTIFICATE_AGENT = `new Agent({ connect: { cert: tls.cert, key: tls.key, passphrase: tls.passphrase } })`
const CERTIFICATE_IMPORT = `import { Agent, fetch } from "undici/index.js"`

/**
 * The rewritten source of core's `effect/client-tls/client-tls.node.ts`, or undefined for any other file. Upstream gives every
 * client certificate a direct connection of its own, past the policy proxy and out of its log. The same package's agent for the
 * proxy environment reads the variables the host's `setGlobalProxyFromEnv()` reads: it asks the proxy for the tunnel and
 * presents the certificate only inside it, to the server at its end. The proxy itself never sees the certificate.
 */
export function certificateThroughProxy(code: string, file: string): string | undefined {
  if (!/\/core\/src\/effect\/client-tls\/client-tls\.node\.ts$/.test(file)) return
  for (const line of [CERTIFICATE_AGENT, CERTIFICATE_IMPORT])
    if (code.split(line).length !== 2) throw new Error(`${file}: client certificates are sent another way now; read it again before the engine ships`)
  const certificate = `{ cert: tls.cert, key: tls.key, passphrase: tls.passphrase }`
  return code
    .replace(CERTIFICATE_IMPORT, `import { EnvHttpProxyAgent as Agent, fetch } from "undici/index.js"`)
    .replace(CERTIFICATE_AGENT, `new Agent({ connect: ${certificate}, requestTls: ${certificate} })`)
}
