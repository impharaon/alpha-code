import { expect, test } from "bun:test"
import { createPackageManagerEnvironmentRequester, parsePackageManagerEnvironmentRequest, refreshPackageManagerEnvironment, installPackageManagerEnvironment, packageManagerEnvironment, parsePackageManagerEnvironment, projectPackageManagerEnvironment } from "../../../ext/host/shared/package-manager-environment"

test("package manager spawn environment only replaces the host's projected keys", () => {
  const input = { npm_config_cache: "/app/cache/npm", GOCACHE: "/app/cache/go" }
  installPackageManagerEnvironment(input)
  try {
    input.GOCACHE = "/changed"
    const source = { npm_config_cache: "/home/cache", CARGO_HOME: "/home/cargo", GOCACHE: "/home/go", PATH: "/tools/bin", HTTPS_PROXY: "http://proxy", REMOVED: undefined }
    expect(projectPackageManagerEnvironment(source)).toEqual({ ...source, npm_config_cache: "/app/cache/npm", GOCACHE: "/app/cache/go" })
    expect(source.CARGO_HOME).toBe("/home/cargo")
    expect(Object.isFrozen(packageManagerEnvironment())).toBe(true)
    for (const value of [null, [], { cache: "relative" }, { cache: 1 }]) expect(() => parsePackageManagerEnvironment(value)).toThrow("invalid package manager environment")
  } finally {
    installPackageManagerEnvironment({})
  }
})


test("the programs of earlier installs are found behind those of the user", () => {
  installPackageManagerEnvironment({ PNPM_HOME: "/own/pnpm", CODEPUPPY_PROGRAM_FOLDERS: "/own/npm/bin:/tools/bin" })
  try {
    expect(projectPackageManagerEnvironment({ PATH: "/tools/bin:/usr/bin" })).toEqual({ PNPM_HOME: "/own/pnpm", PATH: "/tools/bin:/usr/bin:/own/pnpm:/own/pnpm/bin:/own/npm/bin" })
  } finally { installPackageManagerEnvironment({}) }
})

test("install home defaults fill in omitted variables without overriding an isolated connector target", () => {
  installPackageManagerEnvironment({
    UV_CACHE_DIR: "/app/cache/uv",
    UV_PYTHON_INSTALL_DIR: "/app/cache/uv/python",
    UV_TOOL_DIR: "/home/.local/share/uv/tools",
    UV_TOOL_BIN_DIR: "/home/.local/bin",
    BUN_INSTALL: "/home/.bun",
    PNPM_HOME: "/home/Library/pnpm",
    YARN_GLOBAL_FOLDER: "/app/package-managers/yarn/berry",
    MISE_DATA_DIR: "/home/.local/share/mise",
    PIPX_HOME: "/home/Library/Application Support/pipx",
    GOBIN: "/home/go/bin",
    GOPATH: "/app/cache/go/gopath",
  })
  try {
    expect(projectPackageManagerEnvironment({ PATH: "/usr/bin" })).toMatchObject({
      UV_CACHE_DIR: "/app/cache/uv",
      UV_TOOL_DIR: "/home/.local/share/uv/tools",
      UV_TOOL_BIN_DIR: "/home/.local/bin",
      BUN_INSTALL: "/home/.bun",
      PNPM_HOME: "/home/Library/pnpm",
      GOBIN: "/home/go/bin",
      YARN_GLOBAL_FOLDER: "/app/package-managers/yarn/berry",
    })
    expect(
      projectPackageManagerEnvironment({
        PATH: "/usr/bin:/bin",
        PNPM_HOME: "",
        GOBIN: "",
        YARN_GLOBAL_FOLDER: "/home/u/.yarn/berry",
      }),
    ).toMatchObject({
      PNPM_HOME: "/home/Library/pnpm",
      GOBIN: "/home/go/bin",
      GOPATH: "/app/cache/go/gopath",
      YARN_GLOBAL_FOLDER: "/app/package-managers/yarn/berry",
      PATH: "/usr/bin:/bin:/home/Library/pnpm:/home/Library/pnpm/bin",
    })
    expect(
      projectPackageManagerEnvironment({
        UV_CACHE_DIR: "/caller/cache",
        UV_PYTHON_INSTALL_DIR: "/caller/python",
        UV_TOOL_DIR: "/app/connector-runtime/prepared/1be5a0/uv/tools",
        UV_TOOL_BIN_DIR: "/app/connector-runtime/prepared/1be5a0/uv/bin",
        PATH: "/app/uv:/usr/bin",
      }),
    ).toMatchObject({
      UV_CACHE_DIR: "/app/cache/uv",
      UV_PYTHON_INSTALL_DIR: "/app/cache/uv/python",
      UV_TOOL_DIR: "/app/connector-runtime/prepared/1be5a0/uv/tools",
      UV_TOOL_BIN_DIR: "/app/connector-runtime/prepared/1be5a0/uv/bin",
    })
  } finally {
    installPackageManagerEnvironment({})
  }
  expect(projectPackageManagerEnvironment({ PATH: "/usr/bin:/bin", PNPM_HOME: "" })).toEqual({
    PATH: "/usr/bin:/bin",
    PNPM_HOME: "",
  })
})

test("Go environment retries unresolved queries before composition and retains a resolved projection", async () => {
  const initial = { GOCACHE: "/app/build" }
  const final = { ...initial, GOPATH: "/app/gopath", GOBIN: "/original/bin" }
  let calls = 0
  installPackageManagerEnvironment(initial, async () => ++calls === 1 ? initial : final)
  try {
    await refreshPackageManagerEnvironment()
    expect(projectPackageManagerEnvironment({})).toEqual(initial)
    await refreshPackageManagerEnvironment()
    expect(projectPackageManagerEnvironment({})).toEqual(final)
    await refreshPackageManagerEnvironment()
    expect(calls).toBe(2)
  } finally { installPackageManagerEnvironment({}) }
})

test("package manager query channel is read only, coalesces and closes with its generation", async () => {
  const sent: unknown[] = []
  const book = createPackageManagerEnvironmentRequester((message) => void sent.push(message), {})
  const first = book.pull()
  expect(book.pull()).toBe(first)
  expect(parsePackageManagerEnvironmentRequest(sent[0])).toEqual({ type: "package-manager-environment.request", id: 1 })
  expect(parsePackageManagerEnvironmentRequest({ ...sent[0] as object, directory: "/forged" })).toBeUndefined()
  expect(book.receive({ type: "package-manager-environment.result", id: 99, environment: { GOPATH: "/wrong" } })).toBe(true)
  book.receive({ type: "package-manager-environment.result", id: 1, environment: { GOPATH: "/app/gopath" } })
  expect(await first).toEqual({ GOPATH: "/app/gopath" })
  const second = book.pull()
  book.close()
  expect(await second).toEqual({})
  expect(await book.pull()).toEqual({})
  const broken = createPackageManagerEnvironmentRequester(() => { throw Error("closed port") }, {})
  expect(await broken.pull()).toEqual({})
})
