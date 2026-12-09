// #2000 (owner 2026-12-08): installing software onto this Mac asks once in 自动, on the ordinary approval card; 「始终允许」
// saves the command grant and later installs run without asking. Counted: anything installed globally — brew install
// (formula or cask), npm / pnpm / bun with -g, yarn global add, pipx install, uv tool install, go / cargo / gem install,
// MacPorts / App Store installs, pip install --user, and download-and-run installers (`curl … | sh`, `bash -c "$(curl …)"`,
// `bash <(curl …)`, `curl -o f … && sh f`, `curl … > f && sh f`). Not counted: project-local installs (npm install, pip
// install into the project's venv, bun add) and one-off runs (npx, uvx, bunx, pipx run, uv tool run).
//
// Input is the shell request's resources as the engine scanned them (`core/src/shell/parse.ts`): one simple command each,
// with a pipeline's stages and a substitution's inner command as separate resources. A script handed to a shell as text
// (`bash -c "…"`, `eval "…"`) is scanned the same way and judged by the same rules.
import { ShellScan } from "../../../core/src/shell/scan"
import { addonCommandText } from "../../../ui-mac/src/shared/extension-runtime-snapshot"

type Command = { resource: string; words: string[] }

const WRAPPERS = new Set(["sudo", "env", "command", "nohup"])
const SHELLS = new Set(["sh", "bash", "zsh", "dash"])
const DOWNLOADERS = new Set(["curl", "wget"])
const NPM_INSTALL = new Set(["install", "i", "in", "ins", "inst", "insta", "instal", "isnt", "isnta", "isntal", "isntall", "add"])
/**
 * Each manager's single-letter flags. A single-dash word expands into flags only when every letter is one of them (npm's own
 * rule): `-gD` is `-g -D`, while `-loglevel`, `-progress` and `-registry` are long options.
 */
const SHORT_FLAGS: Record<string, string> = { npm: "adqsncfgLlmpCSBDEOPHhvwy", pnpm: "gDPOErwsCFhvy", bun: "gdDEyfphc" }
/** Options that take the next word as their value, so that word is not the subcommand (`npm --location global install`). */
const VALUE_OPTIONS: Record<string, ReadonlySet<string>> = {
  npm: new Set(["--location", "-L", "--prefix", "-C", "--registry", "-reg", "--cache", "--userconfig", "--globalconfig", "--workspace", "-w", "--loglevel", "--tag", "--omit", "--include", "--install-strategy"]),
  pnpm: new Set(["--dir", "-C", "--filter", "-F", "--registry", "--store-dir", "--config-dir", "--loglevel", "--reporter"]),
  bun: new Set(["--cwd", "--registry", "--cache-dir", "--config", "-c", "--backend"]),
  yarn: new Set(["--cwd", "--registry", "--cache-folder", "--modules-folder", "--global-folder", "--prefix"]),
  uv: new Set(["--directory", "--project", "--cache-dir", "--python", "-p", "--config-file", "--color"]),
  pip: new Set(["--proxy", "--cert", "--client-cert", "--cache-dir", "--log", "--timeout", "--retries", "--exists-action", "--python"]),
}

const SUBSTITUTION = /^(?:\$\(|`|<\()/
/** A program's name without its directory; a substitution word (`$(curl …/x)`) stays whole. */
const program = (word: string | undefined) => (SUBSTITUTION.test(word ?? "") ? word! : (word?.split("/").at(-1) ?? ""))
const fileName = (path: string) => path.split("/").at(-1) ?? ""

/** The words from the program on: wrappers (`sudo`, `env A=b`) and the program's directory dropped. */
function programWords(words: readonly string[]): string[] {
  let index = 0
  while (index < words.length && WRAPPERS.has(program(words[index]))) {
    index += 1
    while (index < words.length && (words[index]!.startsWith("-") || /^[A-Za-z_]\w*=/.test(words[index]!))) index += 1
  }
  return index < words.length ? [program(words[index]), ...words.slice(index + 1)] : []
}

/** A script's simple commands, scanned as the engine scans a request (empty when the scan cannot read it). */
function scriptCommands(script: string): Command[] {
  const scanned = ShellScan.scan(script, "bash")
  return scanned.kind === "scanned" ? scanned.commands.map((item) => ({ resource: item.resource, words: programWords(item.words) })) : []
}

function resourceCommand(resource: string): Command {
  return { resource, words: scriptCommands(resource)[0]?.words ?? [] }
}

/** The arguments that are not options or option values. */
function positionals(manager: string, args: readonly string[]): string[] {
  const values = VALUE_OPTIONS[manager]
  const out: string[] = []
  for (let index = 0; index < args.length; index++) {
    const arg = args[index]!
    if (arg === "--") return [...out, ...args.slice(index + 1)]
    if (arg.startsWith("-") || (manager === "cargo" && arg.startsWith("+"))) {
      if (values?.has(arg)) index += 1
      continue
    }
    out.push(arg)
  }
  return out
}

function globalPackageInstall([name = "", ...args]: string[]): boolean {
  const manager = name === "pip3" ? "pip" : name
  const [verb, next] = positionals(manager, args)
  // `-g`, also inside a cluster of the manager's single-letter flags (`-gD`); `--location global` in either spelling.
  const short = SHORT_FLAGS[manager] ?? "g"
  const global = args.some(
    (arg, index) =>
      arg === "--global" ||
      (/^-[A-Za-z]+$/.test(arg) && arg.includes("g") && [...arg.slice(1)].every((letter) => short.includes(letter))) ||
      arg === "--location=global" ||
      ((arg === "--location" || arg === "-L") && args[index + 1] === "global"),
  )
  switch (manager) {
    case "brew":
      return verb === "install" || verb === "instal" || verb === "reinstall"
    case "npm":
      return NPM_INSTALL.has(verb ?? "") && global
    case "pnpm":
    case "bun":
      return (verb === "add" || verb === "install" || verb === "i") && global
    case "yarn":
      return verb === "global" && next === "add"
    case "uv":
      return verb === "tool" && next === "install"
    case "pip":
      return verb === "install" && args.includes("--user")
    case "python":
    case "python3":
      return args[0] === "-m" && args[1] === "pip" && globalPackageInstall(["pip", ...args.slice(2)])
    case "pipx":
    case "go":
    case "cargo":
    case "gem":
    case "port":
    case "mas":
      return verb === "install"
    default:
      return false
  }
}

/** Files the command's standard output is redirected to (`> f`, `>> f`, `1> f`, `>| f`, `&> f`), quotes removed. */
function stdoutTargets(resource: string): string[] {
  const targets: string[] = []
  let quote: string | undefined
  for (let index = 0; index < resource.length; index++) {
    const char = resource[index]!
    if (quote) {
      if (char === quote) quote = undefined
      else if (char === "\\" && quote === '"') index += 1
      continue
    }
    if (char === "'" || char === '"') quote = char
    if (char === "\\") index += 1
    if (char !== ">") continue
    // A descriptor written right before `>` is its own word (`2>`); only 1 and none mean standard output.
    const descriptor = /(?:^|[\s;&|(])(\d+)$/.exec(resource.slice(0, index))?.[1]
    let at = index + 1
    if (resource[at] === ">" || resource[at] === "|") at += 1
    if (resource[at] === "&" || (descriptor !== undefined && descriptor !== "1")) {
      index = at
      continue
    }
    while (resource[at] === " " || resource[at] === "\t") at += 1
    const word = /^(?:"[^"]*"|'[^']*'|[^\s;&|<>()])+/.exec(resource.slice(at))?.[0] ?? ""
    if (word) targets.push(word.replace(/["']/g, ""))
    index = at + word.length - 1
  }
  return targets
}

/** Files a curl / wget command saves: `-o f`, `--output=f`, `-O` (the URL's name), its redirected output; wget saves under the URL's name by default. */
function downloadedFiles({ resource, words: [name, ...args] }: Command): string[] {
  const urls = args.filter((arg) => /^https?:\/\//.test(arg)).map((url) => fileName(URL.parse(url)?.pathname ?? ""))
  const named = args.flatMap((arg, index) => {
    const option = name === "curl" ? /^(?:-[A-Za-z]*o|--output)$/ : /^(?:-[A-Za-z]*O|--output-document)$/
    const inline = (name === "curl" ? /^(?:-[A-Za-z]*o|--output=)(.+)$/ : /^(?:-[A-Za-z]*O|--output-document=)(.+)$/).exec(arg)
    return option.test(arg) ? [args[index + 1] ?? ""] : inline ? [inline[1]!] : []
  })
  const remoteName = name === "curl" ? args.some((arg) => arg === "--remote-name" || /^-[A-Za-z]*O[A-Za-z]*$/.test(arg)) : !named.length
  return [...named.filter((file) => file !== "-"), ...stdoutTargets(resource), ...(remoteName ? urls : [])].map(fileName).filter(Boolean)
}

/** A command or process substitution (`$(…)`, `` `…` ``, `<(…)`) whose commands include a download: it stands in for downloaded text. */
function downloadedText(word: string | undefined): boolean {
  return SUBSTITUTION.test(word ?? "") && scriptCommands(word!).some(({ words }) => DOWNLOADERS.has(words[0] ?? ""))
}

/** How a shell (or `eval` / `source`) gets its script: stdin (a pipe), text (`-c`, `eval`), or a file operand. */
function shellScript([name = "", ...args]: string[]): { stdin: true } | { text: string } | { file: string } | undefined {
  if (name === "eval") return { text: args.join(" ") }
  if (name === "source" || name === ".") return args[0] === undefined ? undefined : { file: args[0] }
  if (!SHELLS.has(name)) return
  for (let index = 0; index < args.length; index++) {
    const arg = args[index]!
    if (arg === "--") return args[index + 1] === undefined ? { stdin: true } : { file: args[index + 1]! }
    if (arg === "--rcfile" || arg === "--init-file" || arg === "-o" || arg === "+o") index += 1
    else if (/^-[A-Za-z]*c[A-Za-z]*$/.test(arg)) return { text: args[index + 1] ?? "" }
    else if (/^-[A-Za-z]*s[A-Za-z]*$/.test(arg)) return { stdin: true }
    else if (!arg.startsWith("-") && !arg.startsWith("+")) return { file: arg }
  }
  return { stdin: true }
}

/**
 * `fetched` is the files the enclosing request downloaded before this script runs. A script's standard input is judged only by
 * its own downloads: an unrelated download outside `sh -c "…"` is never what a shell inside it reads.
 */
function installs(commands: readonly Command[], fetchedBefore: ReadonlySet<string>, depth: number): boolean {
  if (commands.some(({ words }) => globalPackageInstall(words))) return true
  const downloads = commands.filter(({ words }) => DOWNLOADERS.has(words[0] ?? ""))
  const scope = { downloads: downloads.length, fetched: new Set([...fetchedBefore, ...downloads.flatMap(downloadedFiles)]) }
  return commands.some(({ words }) => {
    // A downloaded file run directly (`./install.sh`; the program's directory is already dropped), or downloaded text run as the command.
    if (scope.fetched.has(words[0] ?? "") || downloadedText(words[0])) return true
    const script = shellScript(words)
    if (!script) return false
    if ("stdin" in script) return scope.downloads > 0
    if ("file" in script) return scope.fetched.has(fileName(script.file)) || downloadedText(script.file)
    return depth < 4 && installs(scriptCommands(script.text), scope.fetched, depth + 1)
  })
}

/** True when this shell request installs software onto the Mac (see the header for the split). */
export function isSoftwareInstall(resources: readonly string[]): boolean {
  return installs(resources.map(resourceCommand), new Set(), 0)
}

/** A word that is its own value: plain characters, or one single-quoted string (as main's planner reads it). */
const LITERAL_WORD = /^(?:[\w@%+=:,./-]+|'[^']*')$/

/**
 * #2000 U-53: the request's commands that are an installed connector's declared add-on install command (`declared`, each a literal
 * argument list), word for word as written, mapped to the command's text. Main runs exactly these outside the fence.
 */
export function declaredAddonResources(resources: readonly string[], declared: readonly (readonly string[])[]): Map<string, string> {
  const found = new Map<string, string>()
  if (!declared.length) return found
  for (const resource of resources) {
    const scanned = ShellScan.scan(resource, "bash")
    const command = scanned.kind === "scanned" && scanned.commands.length === 1 ? scanned.commands[0]! : undefined
    if (!command || !command.rawWords.every((word) => LITERAL_WORD.test(word))) continue
    const match = declared.find((words) => words.length === command.words.length && words.every((word, at) => word === command.words[at]))
    if (match) found.set(resource, addonCommandText(match))
  }
  return found
}
