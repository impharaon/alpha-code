// The host sends every request of the engine through its policy proxy by installing Node's global dispatcher before it imports
// the engine (sidecar.ts `useEnvProxy`). Since 2.6.7 the engine also bundles the npm `undici`, for client certificates
// (core/effect/client-tls), and that package puts a dispatcher of its own in Node's place the moment it loads: from then on
// Node's `fetch` leaves the machine directly. The bundled copy keeps its own slot and leaves Node's alone; its only caller
// passes a dispatcher with every request.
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
