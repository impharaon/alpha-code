// B1:shell env 缓存单测。红线:形状/键控严格(坏缓存→null 走同步路径,宁慢不错);空探测不缓存。

import { afterEach, beforeEach, describe, expect, test } from "bun:test"
import * as fs from "node:fs"
import * as os from "node:os"
import * as path from "node:path"
import { readShellEnvCache, sanitizeCachedShellEnv, shellEnvCachePath, writeShellEnvCache } from "./shell-env-cache"
import { sidecarEgressProxyEnv } from "../../../ext/host/main/sidecar-env"

let tmp = ""
beforeEach(() => {
  tmp = fs.mkdtempSync(path.join(os.tmpdir(), "shell-env-cache-"))
})
afterEach(() => {
  fs.rmSync(tmp, { recursive: true, force: true })
})

describe("shell env cache", () => {
  test("write → read 回路(同 shell)", () => {
    writeShellEnvCache(tmp, "/bin/zsh", { PATH: "/opt/homebrew/bin:/usr/bin", NVM_DIR: "/Users/u/.nvm" })
    expect(readShellEnvCache(tmp, "/bin/zsh")).toEqual({ PATH: "/opt/homebrew/bin:/usr/bin", NVM_DIR: "/Users/u/.nvm" })
  })

  test("shell 换了 → 缓存失效(键控,回退同步探测)", () => {
    writeShellEnvCache(tmp, "/bin/zsh", { PATH: "/x" })
    expect(readShellEnvCache(tmp, "/bin/bash")).toBeNull()
  })

  test("空探测不缓存(失败下次启动重试,不固化坏态)", () => {
    writeShellEnvCache(tmp, "/bin/zsh", {})
    expect(fs.existsSync(shellEnvCachePath(tmp))).toBe(false)
  })

  test("坏 JSON / 坏形状 → null", () => {
    fs.mkdirSync(`${tmp}/cache`, { recursive: true })
    fs.writeFileSync(shellEnvCachePath(tmp), "{nope")
    expect(readShellEnvCache(tmp, "/bin/zsh")).toBeNull()
    fs.writeFileSync(shellEnvCachePath(tmp), JSON.stringify({ shell: "/bin/zsh", env: [1, 2] }))
    expect(readShellEnvCache(tmp, "/bin/zsh")).toBeNull()
    fs.writeFileSync(shellEnvCachePath(tmp), JSON.stringify({ shell: "/bin/zsh", env: { A: 1 } }))
    expect(readShellEnvCache(tmp, "/bin/zsh")).toBeNull()
  })

  // ── REQ-047:存量毒化缓存(会话级隔离/调试键被腌入)读侧剥离;用户真环境(PATH/API key)存活 ──

  test("REQ-047 毒化缓存 → 控制键剥离、用户键存活(S27 真机批真实形态)", () => {
    writeShellEnvCache(tmp, "/bin/zsh", {
      PATH: "/opt/homebrew/bin:/usr/bin",
      DEEPSEEK_API_KEY: "sk-user-real",
      CODEPUPPY_GLOBAL_DIR: "/tmp/claude-501/dead-session/m1-codepuppy-home",
      CODEPUPPY_ENV_BASE_DIR: "/tmp/claude-501/dead-session/state-base",
      OPENCODE_CONFIG_DIR: "/tmp/claude-501/dead-session/m1-legacy",
      CODEPUPPY_OPENCODE_HOME: "/tmp/claude-501/dead-session/m1-opencode-home",
      CODEPUPPY_MIGRATE_ENABLE: "1",
      CODEPUPPY_CDP: "1",
      OPENCODE_DB: "/tmp/somewhere.db",
      CODEPUPPY_LEGACY_INSTALL_ROOT: "1",
      OPENCODE_TEST_ONBOARDING: "1",
    })
    expect(readShellEnvCache(tmp, "/bin/zsh")).toEqual({
      PATH: "/opt/homebrew/bin:/usr/bin",
      DEEPSEEK_API_KEY: "sk-user-real",
    })
  })

  test("REQ-047 缓存只剩控制键 → 剥离后为空 = null(回退同步干净探测,不套用空集装成功)", () => {
    writeShellEnvCache(tmp, "/bin/zsh", { CODEPUPPY_CDP: "1", CODEPUPPY_GLOBAL_DIR: "/tmp/x" })
    expect(readShellEnvCache(tmp, "/bin/zsh")).toBeNull()
  })

  test("REQ-051 剥离与自愈重建正式留痕,日志只含动作和控制键名", () => {
    const logs: Array<{ message: string; extra: Record<string, unknown> | undefined }> = []
    const log = (message: string, extra?: Record<string, unknown>) => logs.push({ message, extra })
    writeShellEnvCache(tmp, "/bin/zsh", {
      PATH: "/opt/req051-private/bin",
      DEEPSEEK_API_KEY: "sk-req051-credential-do-not-log",
      CODEPUPPY_GLOBAL_DIR: "/tmp/req051-control-value-do-not-log",
      CODEPUPPY_CDP: "req051-debug-value-do-not-log",
    })

    expect(readShellEnvCache(tmp, "/bin/zsh", log)).toEqual({
      PATH: "/opt/req051-private/bin",
      DEEPSEEK_API_KEY: "sk-req051-credential-do-not-log",
    })

    const refreshed = { PATH: "/usr/bin", DEEPSEEK_API_KEY: "sk-req051-fresh-do-not-log" }
    writeShellEnvCache(tmp, "/bin/zsh", refreshed, log)
    expect(readShellEnvCache(tmp, "/bin/zsh")).toEqual(refreshed)
    expect(logs).toEqual([
      {
        message: "req047: stripped session-control keys from cached shell env",
        extra: { stripped: ["CODEPUPPY_GLOBAL_DIR", "CODEPUPPY_CDP"] },
      },
      {
        message: "req047: rebuilt shell env cache after successful probe",
        extra: undefined,
      },
    ])

    const logged = JSON.stringify(logs)
    expect(logged).toContain("CODEPUPPY_GLOBAL_DIR")
    expect(logged).toContain("CODEPUPPY_CDP")
    expect(logged).not.toContain("/opt/req051-private/bin")
    expect(logged).not.toContain("/usr/bin")
    expect(logged).not.toContain("sk-req051-credential-do-not-log")
    expect(logged).not.toContain("/tmp/req051-control-value-do-not-log")
    expect(logged).not.toContain("req051-debug-value-do-not-log")
    expect(logged).not.toContain("sk-req051-fresh-do-not-log")
    expect(logged).not.toContain("DEEPSEEK_API_KEY")
  })

  test("sanitizeCachedShellEnv 纯函数:stripped 列表如实、干净输入原样返回(不复制)", () => {
    const dirty = sanitizeCachedShellEnv({ A: "1", CODEPUPPY_CDP: "1", CODEPUPPY_ENV_BASE_DIR: "/state", OPENCODE_CONFIG_DIR: "/x" }, tmp)
    expect(dirty.env).toEqual({ A: "1" })
    expect(dirty.stripped.sort()).toEqual(["CODEPUPPY_CDP", "CODEPUPPY_ENV_BASE_DIR", "OPENCODE_CONFIG_DIR"])
    const clean = { PATH: "/usr/bin", MY_KEY: "v" }
    const r = sanitizeCachedShellEnv(clean, tmp)
    expect(r.env).toBe(clean)
    expect(r.stripped).toEqual([])
  })

  // ── #1899:探针底座(sidecar 出网代理 + 围栏包管理器缓存)被登录 shell 原样回吐、写进了缓存 ──
  // 0.2.9 / 0.3.0 写出的就是这种形状(无版本号);下次启动在后台刷新之前同步套用它,死端口被固化进全局网络调度器。

  const poisoned = (port: number) => ({
    PATH: "/opt/homebrew/bin:/usr/bin",
    DEEPSEEK_API_KEY: "sk-user-real",
    ...sidecarEgressProxyEnv(port),
    GOCACHE: path.join(tmp, "package-managers", "go", "cache"),
    npm_config_cache: path.join(tmp, "package-managers", "npm"),
    UV_CACHE_DIR: path.join(tmp, "package-managers", "uv"),
  })

  test("#1899 0.2.9 / 0.3.0 写的无版本缓存 = 未命中:死端口与围栏缓存一个也到不了主进程,改走同步干净探测", () => {
    fs.mkdirSync(path.join(tmp, "cache"), { recursive: true })
    fs.writeFileSync(shellEnvCachePath(tmp), JSON.stringify({ probedAt: "2026-12-02T06:33:55.000Z", shell: "/bin/zsh", env: poisoned(60145) }))
    expect(readShellEnvCache(tmp, "/bin/zsh")).toBeNull()
  })

  test("#1899 兜底:缓存里的 package-managers 围栏缓存路径被剥掉,用户自己的环境存活", () => {
    const { GOCACHE, npm_config_cache, UV_CACHE_DIR, ...user } = poisoned(60145)
    writeShellEnvCache(tmp, "/bin/zsh", { ...user, GOCACHE, npm_config_cache, UV_CACHE_DIR })
    expect(readShellEnvCache(tmp, "/bin/zsh")).toEqual(user)
    const fenced = path.join(fs.realpathSync(tmp), "package-managers", "pnpm")
    const { env, stripped } = sanitizeCachedShellEnv({ PATH: "/usr/bin", PNPM_STORE_DIR: fenced }, tmp)
    expect(env).toEqual({ PATH: "/usr/bin" })
    expect(stripped).toEqual(["PNPM_STORE_DIR"])
  })

  test("#1899 用户自己导出的本机代理(Clash 那种)不是探针底座:缓存读写都原样保留", () => {
    const user = {
      PATH: "/usr/bin",
      https_proxy: "http://127.0.0.1:7890",
      http_proxy: "http://127.0.0.1:7890",
      all_proxy: "socks5://127.0.0.1:7890",
      NO_PROXY: "localhost,127.0.0.1",
    }
    writeShellEnvCache(tmp, "/bin/zsh", user)
    expect(readShellEnvCache(tmp, "/bin/zsh")).toEqual(user)
  })

  // R1:用户 .zshrc 里一整组本机代理(六个 URL 键同一个端口 + NO_PROXY 与 index.ts 的 ensureLoopbackNoProxy 同值),
  // 形状上与 sidecarEgressProxyEnv 的八键逐字相同。缓存侧不知道这一次探针注入的是哪个端口,不能按形状判,八键一个都不能丢。
  test("#1899 用户导出的整组八键本机代理(与出网代理形状逐字相同)缓存读写与净化都原样保留", () => {
    const proxy = {
      HTTP_PROXY: "http://127.0.0.1:7890",
      HTTPS_PROXY: "http://127.0.0.1:7890",
      ALL_PROXY: "http://127.0.0.1:7890",
      http_proxy: "http://127.0.0.1:7890",
      https_proxy: "http://127.0.0.1:7890",
      all_proxy: "http://127.0.0.1:7890",
      NO_PROXY: "127.0.0.1,localhost,::1",
      no_proxy: "127.0.0.1,localhost,::1",
    }
    expect(proxy).toEqual(sidecarEgressProxyEnv(7890))
    const user = { PATH: "/usr/bin", ...proxy }
    expect(sanitizeCachedShellEnv(user, tmp)).toEqual({ env: user, stripped: [] })
    writeShellEnvCache(tmp, "/bin/zsh", user)
    expect(readShellEnvCache(tmp, "/bin/zsh")).toEqual(user)
  })
})
