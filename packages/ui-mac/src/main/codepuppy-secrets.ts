import * as fs from "node:fs"
import * as path from "node:path"
import { layoutPaths } from "../../../ext/host/main/user-data-layout"
import { isRuntimeInjectionKey } from "../../../ext/host/main/env-injection-guard"

// alpha-code secrets loader. Reads a plain KEY=VALUE file (".env" style) at main-process startup
// and fills any MISSING environment variables from it -- so app users can keep their API keys
// (EXA_API_KEY, PARALLEL_API_KEY, DEEPSEEK_API_KEY, ZHIPU_API_KEY, ...) in ONE file instead of
// exporting them in ~/.zshrc. Called from preferAppEnv() BEFORE the sidecar is forked, so the
// values ride into opencode through the same process.env the sidecar inherits (createSidecarEnv).
//
// Discipline (ADR-005/006/007): alpha's OWN file, zero upstream change. opencode itself does NOT
// read .env files; this is the alpha shim that bridges a file into process.env.
//
// Precedence (strongest first): a real shell `export` > $CODEPUPPY_ENV_FILE > <userData>/codepuppy.env.
// We NEVER overwrite a variable that is already set, so shell exports always win and earlier files
// win over later ones.
//
// File format: one `KEY=VALUE` per line. Blank lines and `#` comments are ignored. A leading
// `export ` is tolerated. Surrounding single/double quotes are stripped. Example codepuppy.env:
//   EXA_API_KEY=exa_xxx
//   DEEPSEEK_API_KEY=sk-xxx
//   # OPENCODE_WEBSEARCH_PROVIDER=exa   # pin the provider, optional
//
// Escape hatch: CODEPUPPY_SECRETS_DISABLE=1 skips loading entirely.
//
// #1850: a file only ever supplies ordinary keys (API keys, provider pins). Names that make Node /
// Electron / the dynamic linker load other code, switch TLS verification off, or flip a developer
// switch (env-injection-guard.ts) are skipped and logged by name — a file is not a way to inject them.

type SecretsLogger = { log: (message: string) => void }

/**
 * 用户指定的环境文件(`$CODEPUPPY_ENV_FILE`),相对路径按主进程当前目录解析(与 readFileSync 一致)。唯一来源:启动时读它的
 * loadCodePuppySecrets 与把它放进受保护配置集的围栏计划(server.ts → planProcessFence,DESIGN-engine-config-fence CF-4 / 实现期修订 2 A)。
 */
export function userEnvFile(env: Record<string, string | undefined>): string | undefined {
  const value = env.CODEPUPPY_ENV_FILE
  return value ? path.resolve(value) : undefined
}

export function loadCodePuppySecrets(userDataPath: string, logger?: SecretsLogger) {
  if (process.env.CODEPUPPY_SECRETS_DISABLE) return

  const candidates = [
    userEnvFile(process.env),
    layoutPaths(userDataPath).envFile,
  ].filter((value): value is string => Boolean(value))

  for (const file of candidates) {
    let text: string
    try {
      text = fs.readFileSync(file, "utf8")
    } catch {
      continue // missing / unreadable -> try the next candidate
    }
    const { count, refused } = applyEnvFile(text)
    logger?.log(`[server] Loaded ${count} secret(s) from ${file}`)
    if (refused.length) logger?.log(`[server] Ignored ${refused.join(", ")} in ${file}: runtime injection keys are never read from an env file`)
  }
}

function applyEnvFile(text: string): { count: number; refused: string[] } {
  let count = 0
  const refused: string[] = []
  for (const rawLine of text.split(/\r?\n/)) {
    let line = rawLine.trim()
    if (!line || line.startsWith("#")) continue
    if (line.startsWith("export ")) line = line.slice("export ".length).trim()
    const eq = line.indexOf("=")
    if (eq <= 0) continue
    const key = line.slice(0, eq).trim()
    if (!key) continue
    if (isRuntimeInjectionKey(key)) {
      refused.push(key)
      continue
    }
    if (process.env[key]) continue // never override an already-set variable (shell wins)
    let value = line.slice(eq + 1).trim()
    if (
      value.length >= 2 &&
      ((value.startsWith('"') && value.endsWith('"')) || (value.startsWith("'") && value.endsWith("'")))
    )
      value = value.slice(1, -1)
    process.env[key] = value
    count++
  }
  return { count, refused }
}
