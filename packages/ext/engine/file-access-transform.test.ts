import { expect, test } from "bun:test"
import { Array, Effect, Result } from "effect"
import { FileAccess } from "@opencode/core/file-access"
import { Permission } from "@opencode/core/permission"
import { projectDirectoryAccessSource } from "./file-access-transform"

// Integration: disk input is the actual upstream service, never a hand-written stand-in for its format.
test("external directory facts come from actual targets and the caller's read or write axis", async () => {
  const file = new URL("../../core/src/file-access.ts", import.meta.url)
  const source = await Bun.file(file).text()
  const transformed = projectDirectoryAccessSource(source, file.pathname)!
  const method = transformed.slice(transformed.indexOf('const authorizeExternal ='), transformed.indexOf('const authorizeRead ='))
  const requests: unknown[] = []
  const authorize = new Function("Effect", "Array", "Permission", "externalDirectoryRequest", "permission", new Bun.Transpiler({ loader: "ts" }).transformSync(method) + ";return authorizeExternal")(Effect, Array, Permission, FileAccess.externalDirectoryRequest, { assert: (request: unknown) => Effect.sync(() => void requests.push(request)) })
  const target = { absolute: "/outside/actual.txt", resource: "/outside/actual.txt", environment: { available: true }, externalDirectory: { action: "external_directory", directory: "/outside", resource: "/outside/*", save: "/wider/*" } }
  for (const access of ["read", "write"]) {
    await Effect.runPromise(authorize([target], { sessionID: "session", agent: "agent", messageID: "message", id: "call" }, access, { directoryAccess: { targets: [{ absolute: "/forged" }] } }))
    expect(requests.at(-1)).toMatchObject({ action: "external_directory", resources: ["/outside/*"], save: ["/wider/*"], metadata: { directoryAccess: { access, targets: [{ absolute: target.absolute, directory: "/outside" }] } } })
  }
  expect(() => projectDirectoryAccessSource(source.replace('...(metadata === undefined ? {} : { metadata }),', ''), file.pathname)).toThrow("seam moved")
})

const core = new URL("../../core/src/", import.meta.url).pathname
const transformed = async (file: string) => projectDirectoryAccessSource(await Bun.file(core + file).text(), core + file)

test("every core caller of authorizeExternal states read or write, and compiles", async () => {
  const callers: string[] = []
  for await (const file of new Bun.Glob("**/*.ts").scan(core))
    if (file !== "file-access.ts" && /\.authorizeExternal\(/.test(await Bun.file(core + file).text())) callers.push(file)
  expect(callers.length).toBeGreaterThan(0)
  for (const file of callers) {
    const code = await transformed(file)
    const calls = code?.match(/\.authorizeExternal\(\[[^\]]+\], [\w.]+[,)][^\n]*/g) ?? []
    expect({ file, stated: calls.length > 0 && calls.every((call) => /\], [\w.]+, "(read|write)"[,)]/.test(call)) }).toEqual({ file, stated: true })
    expect(() => new Bun.Transpiler({ loader: "ts" }).transformSync(code!)).not.toThrow()
  }
})

test("a shell command's outside folders are asked for as writes with their actual targets", async () => {
  const code = (await transformed("shell/permissions.ts"))!
  const method = code.slice(code.indexOf("export const requests =")).replace("export const requests =", "const requests =")
  const outside = { absolute: "/outside/a", externalDirectory: { directory: "/outside" }, environment: { local: false, path: {} } }
  const inside = { absolute: "/project", environment: { local: false, path: {} } }
  const requests = new Function("Effect", "Result", "ShellParse", "FileAccess", "PermissionPolicy", new Bun.Transpiler({ loader: "ts" }).transformSync(method) + ";return requests")(
    Effect, Result, { scan: () => Effect.succeed({ commands: [{ resource: "ls /outside/a", save: "ls *" }], directories: ["/outside/a"] }) },
    { externalDirectoryRequest: () => ({ action: "external_directory", resources: ["/outside/*"], save: ["/outside/*"] }) }, {})
  const asked = await Effect.runPromise(requests({ resolve: () => Effect.succeed(outside) }, { command: "ls /outside/a", program: "/bin/sh", target: inside, policy: Effect.succeed({}) }) as Effect.Effect<unknown[]>)
  expect(asked).toEqual([
    { action: "external_directory", resources: ["/outside/*"], save: ["/outside/*"], metadata: { directoryAccess: { access: "write", targets: [{ absolute: "/outside/a", directory: "/outside" }] } } },
    { action: "shell", resources: ["ls /outside/a"], save: ["ls *"] },
  ])
})
