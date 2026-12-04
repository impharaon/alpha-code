// ADR-056 决定 1 / `#1911` 3D:渲染端 Vite 插件由 Code Puppy 自己持有(原 `@opencode-ai/app/vite`)——
// Solid、Tailwind、渠道常量、Worker 形态。静态资源在 `src/renderer/public/`(root 下的默认 publicDir)。
import tailwindcss from "@tailwindcss/vite"
import { fileURLToPath } from "node:url"
import type { PluginOption } from "vite"
import solidPlugin from "vite-plugin-solid"

/** 发布渠道:`OPENCODE_CHANNEL` 为 dev / beta / prod(`latest` 记为 prod),其余一律 dev(与 main 的 resolveChannel 同义)。 */
export function rendererChannel(raw: string | undefined): "dev" | "beta" | "prod" {
  if (raw === "dev" || raw === "beta" || raw === "prod") return raw
  if (raw === "latest") return "prod"
  return "dev"
}

// 过渡:冻结前端包(`@opencode-ai/app` 源码)仍随 AppInterface 一起打包,它的内部导入写作 `@/…`。
// 卸 AppInterface 并删五包的同一提交里连同这一项删掉(plan.md Slice 3 · 3D 偏离记录)。
const FROZEN_APP_SOURCE = fileURLToPath(new URL("../../codepuppy-app/src", import.meta.url))

export function rendererPlugins(channel = rendererChannel(process.env.OPENCODE_CHANNEL)): PluginOption[] {
  return [
    {
      name: "codepuppy-renderer:config",
      config: () => ({
        resolve: { alias: { "@": FROZEN_APP_SOURCE } },
        define: { "import.meta.env.VITE_OPENCODE_CHANNEL": JSON.stringify(channel) },
        worker: { format: "es" },
      }),
    },
    tailwindcss(),
    solidPlugin(),
  ]
}
