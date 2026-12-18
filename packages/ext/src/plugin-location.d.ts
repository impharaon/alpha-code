// plugin-process-singleton.cases.ts evaluates this bundle twice through `?location=` URLs (bun keys a module by its URL).
declare module "*/plugin.ts?location=a" {
  const plugin: typeof import("./plugin")
  export = plugin
}
declare module "*/plugin.ts?location=b" {
  const plugin: typeof import("./plugin")
  export = plugin
}
// The same cases file evaluates core's first-party module (inlined into the ext bundle) through two addresses: two copies of its
// module top level, as two Location evaluations of the bundle have (#2000 item 21).
declare module "*/codepuppy-first-party-mcp.ts?location=a" {
  const firstParty: typeof import("../../core/src/mcp/codepuppy-first-party-mcp")
  export = firstParty
}
declare module "*/codepuppy-first-party-mcp.ts?location=b" {
  const firstParty: typeof import("../../core/src/mcp/codepuppy-first-party-mcp")
  export = firstParty
}
