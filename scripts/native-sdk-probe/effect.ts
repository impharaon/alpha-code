// `scripts/` is no workspace package and has no `effect` of its own. This is the copy the engine runs on, so that what
// the harness builds and what the engine's modules expect are the same classes.
export { Effect, Schema, Scope, Stream } from "../../packages/core/node_modules/effect/dist/index.js"
export { HttpClientRequest, HttpClientResponse } from "../../packages/core/node_modules/effect/dist/http/index.js"
