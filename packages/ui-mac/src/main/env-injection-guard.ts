// #1850:进程环境里能改变应用行为的两类名字,只在这一处定义。
//
// ① 开发开关:界面来源(ELECTRON_RENDERER_URL)、截图钩子(CODEPUPPY_SHOT*)、跳过目录选择(CODEPUPPY_OPEN_DIR)。它们服务
//   `bun run dev` 与验证脚本;打包给用户的应用一个都不读 —— 否则本机任何能改这个进程环境的东西都能借它换掉界面来源
//   (连同「可信渲染页」的判定)或替用户选定目录。打包态的远程调试端口与 CSP 逃生门已直接删除(index.ts / windows.ts),
//   它们只在打包态有意义,不再是开关。
// ② 运行时注入键:会让 Node / Electron / 动态链接器在进程启动时加载别的代码,或关掉 TLS 校验。KEY=VALUE 环境文件
//   (codepuppy-secrets.ts)一律不收它们;打包态的 CODEPUPPY_ENV_ALLOWLIST_EXTRA 也放不进 sidecar(sidecar-env.ts)。
//   用户 shell 自己导出的 NODE_OPTIONS 照旧经白名单进 sidecar。
//
// 名字按大写比较:Windows 的环境变量不分大小写,`node_options=` 写进 process.env 就是 NODE_OPTIONS。

export type DevSwitch =
  | "ELECTRON_RENDERER_URL"
  | "CODEPUPPY_SHOT"
  | "CODEPUPPY_SHOT_DELAY"
  | "CODEPUPPY_SHOT_CLICK"
  | "CODEPUPPY_SHOT_SCHEME"
  | "CODEPUPPY_OPEN_DIR"

const DEV_SWITCHES: ReadonlySet<string> = new Set<DevSwitch>([
  "ELECTRON_RENDERER_URL",
  "CODEPUPPY_SHOT",
  "CODEPUPPY_SHOT_DELAY",
  "CODEPUPPY_SHOT_CLICK",
  "CODEPUPPY_SHOT_SCHEME",
  "CODEPUPPY_OPEN_DIR",
])

/** 开发开关的值;打包态恒为 undefined(不看环境)。 */
export function devSwitch(name: DevSwitch, packaged: boolean, env: Record<string, string | undefined> = process.env): string | undefined {
  return packaged ? undefined : env[name]
}

const INJECTION_NAMES = new Set(["NODE_OPTIONS", "NODE_TLS_REJECT_UNAUTHORIZED"])
const INJECTION_PREFIXES = ["ELECTRON_", "DYLD_", "LD_"]

/** 会在进程启动时加载代码、关掉 TLS 校验或改变开发开关的环境名(不分大小写)。 */
export function isRuntimeInjectionKey(name: string): boolean {
  const upper = name.toUpperCase()
  return INJECTION_NAMES.has(upper) || DEV_SWITCHES.has(upper) || INJECTION_PREFIXES.some((prefix) => upper.startsWith(prefix))
}
