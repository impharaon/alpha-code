// The Solid component cases compile `.tsx` through babel at load time; these packages ship no
// declarations, so only the surface the cases call is declared here.
declare module "@babel/core" {
  export function transformAsync(
    code: string,
    options: { filename: string; presets: unknown[]; sourceMaps?: "inline" | boolean },
  ): Promise<{ code?: string | null } | null>
}
declare module "@babel/preset-typescript" {
  const preset: unknown
  export default preset
}
declare module "babel-preset-solid" {
  const preset: unknown
  export default preset
}
declare module "solid-js/dist/solid.js" {
  export * from "solid-js"
}
declare module "solid-js/web/dist/web.js" {
  export * from "solid-js/web"
}
declare module "solid-js/store/dist/store.js" {
  export * from "solid-js/store"
}
