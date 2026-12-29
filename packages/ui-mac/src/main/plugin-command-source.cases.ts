import { afterAll, expect, test } from "bun:test"
import { mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs"
import { stat } from "node:fs/promises"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { configureCommandSourceFence, locateCommandSource } from "./plugin-command-source"

const sandbox = realpathSync.native(mkdtempSync(join(tmpdir(), "plugin-command-source-")))
afterAll(() => rmSync(sandbox, { recursive: true, force: true }))
const protectedConfig = join(sandbox, "protected-config")
const storedSecret = join(sandbox, "credentials", "store.json")
mkdirSync(protectedConfig, { recursive: true })
mkdirSync(join(sandbox, "credentials"), { recursive: true })
writeFileSync(storedSecret, "credential-canary")
// The same renderers and rule shapes the engine fence plan produces; only the paths are this test's.
configureCommandSourceFence({ egressProxyPort: 47123, configFence: [{ kind: "subpath", path: protectedConfig }], credentialStores: [{ kind: "literal", path: storedSecret }] })
const command = (text: string, timeoutSeconds = 60) => ({ kind: "command" as const, command: text, timeoutSeconds, mode: "link" as const })

// 由 subprocess-cases.test.ts 放在自己的进程里跑。和别的测试文件共用进程时,门禁里三次(2026-12-28 两次、12-29 一次)卡满 120 秒,最后一次
// 查明停在整个文件的第一条命令,一个断言都没到,而后面三条照常通过;单独跑 72 次没有出现过。每条命令最多 60 秒,到 100 秒还没回来就判红,
// 并写明停在哪条命令、本进程还有哪些子进程、文件操作还应不应:子进程还在 = 它没结束;没有 = 结束了却没人告诉这里。
const located = async (text: string, timeoutSeconds?: number) => {
  let late: ReturnType<typeof setTimeout> | undefined
  const stands = new Promise<never>((_, reject) => {
    late = setTimeout(async () => {
      const all = Bun.spawnSync(["/bin/ps", "-axo", "ppid=,pid=,pgid=,stat=,etime=,command="]).stdout.toString().split("\n")
      const children = all.filter((line) => line.trim().startsWith(`${process.pid} `)).map((line) => line.trim().slice(0, 160))
      const files = await Promise.race([stat("/tmp").then(() => "answer"), Bun.sleep(2000).then(() => "do not answer")])
      reject(new Error(`command source stands at ${JSON.stringify(text)}; files ${files}; children of ${process.pid}: ${children.join(" | ")}`))
    }, 100_000)
  })
  return await Promise.race([locateCommandSource(command(text, timeoutSeconds)), stands]).finally(() => clearTimeout(late))
}

test("command source protocol accepts one absolute directory line and names every other outcome", async () => {
  const printed = join(sandbox, "printed")
  mkdirSync(printed)
  expect(await located(`printf '%s\\n' '${printed}'`)).toBe(printed)
  expect(await located(`printf '%s' '${printed}'`)).toBe(printed)
  for (const [text, reason] of [
    [`printf '%s\\n%s\\n' '${printed}' '${printed}'`, "did not print exactly one line"],
    [`printf '%s\\n\\n' '${printed}'`, "did not print exactly one line"],
    ["printf 'relative/plugin\\n'", 'printed "relative/plugin", which is not an absolute path'],
    [`printf '%s\\n' '${storedSecret}'`, `printed "${storedSecret}", which is not a directory`],
    ["echo 'tool: not installed' >&2; exit 3", "exited with 3: tool: not installed"],
  ] as const)
    await expect(located(text)).rejects.toThrow(`Command "${text}" ${reason}`)
  await expect(located("sleep 5", 1)).rejects.toThrow('Command "sleep 5" did not finish within 1 seconds')
})

test("a declared timeout beyond the timer range still lets the command finish", async () => {
  const printed = join(sandbox, "slow")
  mkdirSync(printed)
  // An explicit positive whole number of seconds is taken as declared; 30 days exceeds setTimeout's 2^31-1 ms range.
  expect(await locateCommandSource(command(`sleep 0.3; printf '%s\\n' '${printed}'`, 30 * 24 * 3600))).toBe(printed)
})

test("the locator runs fenced with an environment built from nothing", async () => {
  const report = join(sandbox, "fence-report")
  const printed = join(sandbox, "fenced")
  mkdirSync(printed)
  process.env.CODEPUPPY_COMMAND_SOURCE_CANARY = "inherited-secret"
  // N1/N4: only the policy proxy's loopback port is reachable from the locator.
  const listen = () => Bun.listen({ hostname: "127.0.0.1", port: 0, socket: { data() {} } })
  const proxy = listen()
  const other = listen()
  configureCommandSourceFence({ egressProxyPort: proxy.port, configFence: [{ kind: "subpath", path: protectedConfig }], credentialStores: [{ kind: "literal", path: storedSecret }] })
  try {
    // Only facts and variable names are recorded, never values of the surrounding environment.
    const probe = (out: string) => `{ cat '${storedSecret}' >/dev/null 2>&1; echo "read=$?"; touch '${protectedConfig}/written' 2>/dev/null; echo "write=$?"; /usr/bin/nc -z -G 2 127.0.0.1 ${proxy.port} >/dev/null 2>&1; echo "proxy-port=$?"; /usr/bin/nc -z -G 2 127.0.0.1 ${other.port} >/dev/null 2>&1; echo "other-port=$?"; echo "canary=\${CODEPUPPY_COMMAND_SOURCE_CANARY:-absent}"; echo "proxy=$HTTPS_PROXY"; echo "names=$(env | cut -d= -f1 | sort | tr '\\n' ' ')"; } > '${out}'`
    expect(await locateCommandSource(command(`${probe(report)}; printf '%s\\n' '${printed}'`))).toBe(printed)
    const fenced = readFileSync(report, "utf8")
    expect(fenced.match(/^read=(\d+)/m)?.[1]).not.toBe("0")
    expect(fenced.match(/^write=(\d+)/m)?.[1]).not.toBe("0")
    expect(fenced).toContain("proxy-port=0")
    expect(fenced.match(/^other-port=(\d+)/m)?.[1]).not.toBe("0")
    expect(fenced).toContain("canary=absent")
    expect(fenced).toContain(`proxy=http://127.0.0.1:${proxy.port}`)
    const names = fenced.match(/^names=(.*)$/m)![1]!.trim().split(" ")
    expect(names.filter(name => !["PATH", "HOME", "LANG", "TMPDIR", "HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY", "http_proxy", "https_proxy", "all_proxy", "PWD", "SHLVL", "_"].includes(name))).toEqual([])
    // Control arm: the same probe unfenced, with the inherited environment, reads, writes and sees the variable.
    expect(Bun.spawnSync(["/bin/sh", "-c", probe(report + "-direct")], { env: { ...process.env } }).exitCode).toBe(0)
    const unfenced = readFileSync(report + "-direct", "utf8")
    expect(unfenced).toContain("read=0")
    expect(unfenced).toContain("write=0")
    expect(unfenced).toContain("other-port=0")
    expect(unfenced).toContain("canary=inherited-secret")
  } finally {
    delete process.env.CODEPUPPY_COMMAND_SOURCE_CANARY
    proxy.stop(true)
    other.stop(true)
  }
})

// INT-mcp-and-plugin-platform I-04: the locator only ever runs inside the macOS process fence (DESIGN-local-plugin-install §4.16, no
// unfenced fallback). Elsewhere there is no fence to wait for, so the failure says so instead of "not ready".
test("off macOS a source command fails by name: this platform has no process fence for it", async () => {
  const platform = Object.getOwnPropertyDescriptor(process, "platform")!
  try {
    for (const value of ["win32", "linux"] as const) {
      Object.defineProperty(process, "platform", { ...platform, value })
      await expect(locateCommandSource(command("xcrun --show-sdk-path"))).rejects.toThrow('Command "xcrun --show-sdk-path" could not run: source commands need the macOS process fence, which this platform does not have')
    }
  } finally {
    Object.defineProperty(process, "platform", platform)
  }
})
