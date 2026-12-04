// ADR-056 决定 1 / `#1911` 3D:渲染端 Vite 插件由 Code Puppy 自己持有(原冻结 app 包的 vite 插件)——
// Solid、Tailwind、渠道常量、Worker 形态。静态资源在 `src/renderer/public/`(root 下的默认 publicDir)。
import tailwindcss from "@tailwindcss/vite"
import type { PluginOption } from "vite"
import solidPlugin from "vite-plugin-solid"

/** 发布渠道:`OPENCODE_CHANNEL` 为 dev / beta / prod(`latest` 记为 prod),其余一律 dev(与 main 的 resolveChannel 同义)。 */
export function rendererChannel(raw: string | undefined): "dev" | "beta" | "prod" {
  if (raw === "dev" || raw === "beta" || raw === "prod") return raw
  if (raw === "latest") return "prod"
  return "dev"
}

export function rendererPlugins(channel = rendererChannel(process.env.OPENCODE_CHANNEL)): PluginOption[] {
  return [
    {
      name: "codepuppy-renderer:config",
      config: () => ({
        define: { "import.meta.env.VITE_OPENCODE_CHANNEL": JSON.stringify(channel) },
        worker: { format: "es" },
      }),
    },
    tailwindcss(),
    solidPlugin(),
  ]
}
