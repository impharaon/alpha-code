// REQ-236 AC3(`#1562`)—— 平台模型请求的凭据在请求边界现读;读不到 ⇒ 抛 `@ai-sdk/provider` 的 `LoadAPIKeyError`
// (请求不发出),绝不回落。这里是纯判据 platformCredentialHeader;`#1665` 起它接在 OpenCode 2 的
// `session.hook["model.request"]` 上,真宿主里的判据(只对平台节点、每次现读、读不到即抛、不装 ext 不带)在 plugin-host.test.ts。
// 令牌用可识别哨兵串,任何错误消息里都不得出现它或文件路径。

import { afterEach, beforeEach, describe, expect, test } from "bun:test"
import { mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { LoadAPIKeyError } from "@ai-sdk/provider"
import { currentPlatformRequestCredentialHeader, platformCredentialHeader, platformRequestCredentialHeader } from "./platform-credential-header"
import { __resetCodePuppyCredentialsForTests, installCodePuppyCredentialSource, publishCodePuppyCredentials } from "../../util/src/codepuppy-credentials"

const GW = "https://gw.example/v1"
const SENTINEL = "SENTINEL-PLATFORM-CREDENTIAL-41b7"

let root = ""
let keyFile = ""
beforeEach(() => {
  root = realpathSync(mkdtempSync(join(tmpdir(), "codepuppy-ext-credhdr-")))
  keyFile = join(root, "codepuppy-secrets", "CODEPUPPY_API_KEY")
  mkdirSync(join(root, "codepuppy-secrets"), { recursive: true })
})
afterEach(() => {
  rmSync(root, { recursive: true, force: true })
  __resetCodePuppyCredentialsForTests()
})
/** SPEC-stored-credentials-fence:主进程把整表交给引擎进程(T1 / 续期推送 T2);缺省的读法只认这张表。 */
const handOver = (value: string | undefined) => publishCodePuppyCredentials(value === undefined ? {} : { [keyFile]: { value, use: { kind: "inline" } } })

// `#1698`:平台节点地址与凭据引用来自启动文档的 platform(此前是两个环境变量)。坏形状(缺引用、字面令牌)解析器本来就收不进文档,
// 这里直接构造对象,判这一层自己也不把它们当凭据。
const platformWith = (ref: string | undefined, base: string | null = GW) =>
  ({ credentialRef: ref, ...(base === null ? {} : { modelProxyBaseURL: base }) }) as never

/** 抛出的必须是 LoadAPIKeyError(按 SDK 自己的 isInstance 认),且消息不带令牌、不带路径。 */
function expectLoadApiKeyError(run: () => unknown) {
  let thrown: unknown
  try {
    run()
  } catch (error) {
    thrown = error
  }
  expect(LoadAPIKeyError.isInstance(thrown)).toBe(true)
  const message = (thrown as Error).message
  expect(message).not.toContain(SENTINEL)
  expect(message).not.toContain(root)
}

describe("platformCredentialHeader —— 判据", () => {
  test("平台节点 + 表里有 ⇒ 每次调用现读进程内凭据表,换表(续期推送)后立刻是新值;盘上同一路径的文件不读", () => {
    writeFileSync(keyFile, `${SENTINEL}-ON-DISK`)
    handOver(`${SENTINEL}-A\n`)
    const platform = platformWith(`{file:${keyFile}}`)
    expect(platformCredentialHeader({ providerBaseURL: GW, platform })).toBe(`Bearer ${SENTINEL}-A`)
    handOver(`${SENTINEL}-B`)
    expect(platformCredentialHeader({ providerBaseURL: GW, platform })).toBe(`Bearer ${SENTINEL}-B`)
  })

  test("表里没有 / 为空 ⇒ LoadAPIKeyError,不回落任何值(盘上有文件也一样)", () => {
    const platform = platformWith(`{file:${keyFile}}`)
    writeFileSync(keyFile, SENTINEL)
    expectLoadApiKeyError(() => platformCredentialHeader({ providerBaseURL: GW, platform }))
    handOver(undefined)
    expectLoadApiKeyError(() => platformCredentialHeader({ providerBaseURL: GW, platform }))
    handOver("  \n")
    expectLoadApiKeyError(() => platformCredentialHeader({ providerBaseURL: GW, platform }))
  })

  test("引用缺席 / 不是 {file:} 形状(哪怕是一个字面令牌)⇒ LoadAPIKeyError,字面值绝不当凭据发出", () => {
    handOver(SENTINEL)
    expectLoadApiKeyError(() => platformCredentialHeader({ providerBaseURL: GW, platform: platformWith(undefined) }))
    expectLoadApiKeyError(() => platformCredentialHeader({ providerBaseURL: GW, platform: platformWith(SENTINEL) }))
    expectLoadApiKeyError(() => platformCredentialHeader({ providerBaseURL: GW, platform: platformWith(`prefix {file:${keyFile}}`) }))
  })

  test("非平台节点(BYOK / 自定义 / 文档里没有平台节点地址)⇒ 不动请求头,也不读文件", () => {
    let reads = 0
    const readFile = () => {
      reads++
      return SENTINEL
    }
    const ref = `{file:${keyFile}}`
    expect(platformCredentialHeader({ providerBaseURL: "https://api.deepseek.com/v1", platform: platformWith(ref), readFile })).toBeUndefined()
    expect(platformCredentialHeader({ providerBaseURL: GW, platform: platformWith(ref, null), readFile })).toBeUndefined()
    expect(platformCredentialHeader({ providerBaseURL: undefined, platform: platformWith(ref), readFile })).toBeUndefined()
    expect(reads).toBe(0)
  })
})

describe("platformRequestCredentialHeader —— http.request 上按请求地址判平台节点", () => {
  test("地址在平台节点之下 ⇒ 与 platformCredentialHeader 同一结果;别的主机、只是前缀相同的路径段 ⇒ 不动", () => {
    const reads: string[] = []
    const platform = platformWith("{file:/token}")
    const readFile = (file: string) => (reads.push(file), "tok")
    expect(platformRequestCredentialHeader({ requestURL: `${GW}/chat/completions`, platform, readFile })).toBe("Bearer tok")
    expect(platformRequestCredentialHeader({ requestURL: "https://api.deepseek.com/v1/chat/completions", platform, readFile })).toBeUndefined()
    expect(platformRequestCredentialHeader({ requestURL: `${GW}evil/chat/completions`, platform, readFile })).toBeUndefined()
    expect(reads).toEqual(["/token"])
  })

  test("`#1662` r6:平台节点写成大写主机 / 显式默认端口 / 末尾斜杠 / 主机末尾一个点 ⇒ 规范化后的请求地址仍认;像而不是的主机与兄弟路径不认", () => {
    const readFile = () => "tok"
    const request = "https://gw.example/v1/chat/completions"
    for (const base of ["https://GW.example/v1", "https://gw.example:443/v1", "https://gw.example/v1/", "https://gw.example./v1"]) {
      const platform = platformWith("{file:/token}", base)
      expect([base, platformRequestCredentialHeader({ requestURL: new Request(base.replace(/\/?$/, "/chat/completions")).url, platform, readFile })]).toEqual([base, "Bearer tok"])
      expect([base, platformRequestCredentialHeader({ requestURL: request, platform, readFile })]).toEqual([base, "Bearer tok"])
    }
    const platform = platformWith("{file:/token}")
    for (const requestURL of [
      "https://gw.example.evil/v1/chat/completions",
      new Request("https://gw.example@evil/v1/chat/completions").url,
      "https://gw.example/v1x/chat/completions",
      "http://gw.example/v1/chat/completions",
      "https://gw.example:8443/v1/chat/completions",
      "not a url",
    ])
      expect([requestURL, platformRequestCredentialHeader({ requestURL, platform, readFile })]).toEqual([requestURL, undefined])
  })
})

describe("currentPlatformRequestCredentialHeader —— 每次请求向主进程要现在有效的那一枚", () => {
  const requestURL = `${GW}/chat/completions`
  const entry = (value: string) => ({ [keyFile]: { value, use: { kind: "inline" as const } } })
  const ask = (more: { signal?: AbortSignal; patienceMs?: number } = {}) =>
    currentPlatformRequestCredentialHeader({ requestURL, platform: platformWith(`{file:${keyFile}}`), ...more })

  test("手上那枚已过期 ⇒ 带主进程现在给的;主进程那里也过期了 ⇒ 等到续期推来的那一枚,不带旧的", async () => {
    let held = entry(`${SENTINEL}-NOW`)
    installCodePuppyCredentialSource(async () => held)
    handOver(`${SENTINEL}-ENDED`)
    expect(await ask()).toBe(`Bearer ${SENTINEL}-NOW`)
    held = entry("")
    const waiting = ask()
    expect(await Promise.race([waiting, new Promise((resolve) => setTimeout(() => resolve("waits"), 250))])).toBe("waits")
    handOver(`${SENTINEL}-RENEWED`)
    expect(await waiting).toBe(`Bearer ${SENTINEL}-RENEWED`)
  })

  test("没有这一项 ⇒ 立即以具名错误结束;一直没续上 / 这一轮被停止 ⇒ 也是;主进程答不出 ⇒ 用手上这张", async () => {
    const refused = async (run: Promise<unknown>) => {
      const thrown = await run.then(() => undefined, (error: unknown) => error)
      expect(LoadAPIKeyError.isInstance(thrown)).toBe(true)
    }
    await refused(ask())
    let held: Partial<ReturnType<typeof entry>> = {}
    installCodePuppyCredentialSource(async () => held as ReturnType<typeof entry>)
    handOver(SENTINEL)
    await refused(ask())
    held = entry("")
    await refused(ask({ patienceMs: 200 }))
    const stop = new AbortController()
    const stopped = refused(ask({ signal: stop.signal }))
    stop.abort()
    await stopped
    handOver(SENTINEL)
    installCodePuppyCredentialSource(() => Promise.reject(new Error("no reply")))
    expect(await ask()).toBe(`Bearer ${SENTINEL}`)
  })

  test("别的节点的请求不问主进程", async () => {
    let asked = 0
    installCodePuppyCredentialSource(async () => (asked++, {}))
    const platform = platformWith(`{file:${keyFile}}`)
    expect(await currentPlatformRequestCredentialHeader({ requestURL: "https://api.deepseek.com/v1/chat/completions", platform })).toBeUndefined()
    expect(asked).toBe(0)
  })
})
