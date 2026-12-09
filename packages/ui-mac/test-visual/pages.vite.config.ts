// 页面级视觉 harness(新外壳 · 对话 / 批准 / 安装卡 / 找不到对话 / 首次引导 / 自动化 / 设置):
// 同 vite.config.ts 的桩口径,但设置页要经上游命令层读默认键位,所以带上 app 的 vite 插件(含 `@/` 别名)。
import { fileURLToPath } from "node:url"
import { rendererPlugins } from "../scripts/renderer-vite"
import { defineConfig } from "vite"

const providersStub = fileURLToPath(new URL("./providers-stub.ts", import.meta.url))

export default defineConfig({
  root: fileURLToPath(new URL(".", import.meta.url)),
  plugins: [
    {
      name: "codepuppy-visual:providers-stub",
      enforce: "pre",
      resolveId(id, importer) {
        if (id === "./providers" && importer?.includes("/codepuppy-ui/codepuppy-composer")) return providersStub
        if (id === "./providers" && importer?.endsWith("/codepuppy-ui/Banner.tsx")) return providersStub
      },
    },
    ...rendererPlugins(),
  ],
  // 与 vite.config.ts 同一个地址族(IPv4)。缺省的 localhost 绑在 ::1,同一端口号还能被那边的 127.0.0.1 再绑一次;
  // 并行的真浏览器测试于是会连到别的测试进程的服务器(取不到自己的预构建依赖、连接断开后整页重载)。
  server: { host: "127.0.0.1", port: 5198, strictPort: true, fs: { allow: [fileURLToPath(new URL("../../..", import.meta.url))] } },
})
