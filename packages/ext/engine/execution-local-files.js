// The engine's own host file driver. Plain JS behind a hand-written declaration: since OpenCode 2.6.7 this module's types
// reach most of the engine sources, which must stay out of ui-mac's type program (same rule as `virtual:opencode-server`).
export { localFiles } from "@opencode/core/environment/local"
