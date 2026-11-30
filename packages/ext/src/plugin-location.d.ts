// plugin-process-singleton.cases.ts evaluates this bundle twice through `?location=` URLs (bun keys a module by its URL).
declare module "*/plugin.ts?location=a" {
  const plugin: typeof import("./plugin")
  export = plugin
}
declare module "*/plugin.ts?location=b" {
  const plugin: typeof import("./plugin")
  export = plugin
}
