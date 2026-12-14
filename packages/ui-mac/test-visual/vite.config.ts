// REQ-229 / REQ-230 视觉证据 harness(L2):挂载**生产组件** + 真实 CSS,只桩数据与 IPC。
// 不进 `bun test src`(本目录不在 src 下);运行:`bun test-visual/capture.ts`(见 README)。
import os from "node:os"
import { join } from "node:path"
import { fileURLToPath } from "node:url"
import solidPlugin from "vite-plugin-solid"
import { defineConfig } from "vite"
import { VISUAL_RISKS } from "./risk-fixtures"

const providersStub = fileURLToPath(new URL("./providers-stub.ts", import.meta.url))

export default defineConfig({
  // The test preload gives each process a temporary root and removes it after the run.
  cacheDir: join(os.tmpdir(), "vite-browser"),
  root: fileURLToPath(new URL(".", import.meta.url)),
  plugins: [
    {
      // composer 的 `./providers` 借上游 command 上下文 —— 与 codepuppy-composer-model.cases.ts 同一处桩。
      name: "codepuppy-visual:providers-stub",
      enforce: "pre",
      resolveId(id, importer) {
        if (id === "./providers" && (importer?.includes("/codepuppy-ui/codepuppy-composer") || importer?.endsWith("/codepuppy-ui/composer-autocomplete.tsx"))) return providersStub
        // #1686:Banner 的 providers 同样转口整棵前端;云预检场景只需 useContractHealth。
        if (id === "./providers" && importer?.endsWith("/codepuppy-ui/Banner.tsx")) return providersStub
      },
    },
    solidPlugin(),
  ],
  // `#1314` 批准面板的 `?risk=` 场景:分类在 Node 侧算(见 risk-fixtures.ts)。
  define: { __CODEPUPPY_VISUAL_RISKS__: JSON.stringify(VISUAL_RISKS) },
  server: { host: "127.0.0.1", port: 5199, strictPort: true, fs: { allow: [fileURLToPath(new URL("../../..", import.meta.url))] } },
})
