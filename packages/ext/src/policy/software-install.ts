// #2000 (owner 2026-12-08): installing software onto this Mac asks once in 自动, on the ordinary approval card; 「始终允许」
// saves the command grant and later installs run without asking. Counted: anything installed globally — brew install
// (formula or cask), npm / pnpm / bun with -g, yarn global add, pipx install and pipx ensurepath, uv tool install,
// go / cargo / gem install, MacPorts / App Store installs, pip install --user, and download-and-run installers (`curl … | sh`,
// `bash -c "$(curl …)"`, `bash <(curl …)`, `curl -o f … && sh f`, `curl … > f && sh f`). Not counted: project-local installs
// (npm install, pip install into the project's venv, bun add) and one-off runs (npx, uvx, bunx, pipx run, uv tool run).
//
// Input is the shell request's resources as the engine scanned them (`core/src/shell/parse.ts`): one simple command each,
// with a pipeline's stages and a substitution's inner command as separate resources. A script handed to a shell as text
// (`bash -c "…"`, `eval "…"`) is scanned the same way and judged by the same rules.
import { ShellScan } from "../../../core/src/shell/scan"
import { addonCommandText } from "../../host/shared/extension-runtime-snapshot"
import { isGlobalPackageInstall, isSameInstall, programIndex, staticWord } from "../../host/shared/software-install-command"

type Command = { resource: string; words: string[] }

const SHELLS = new Set(["sh", "bash", "zsh", "dash"])
const DOWNLOADERS = new Set(["curl", "wget"])
const SUBSTITUTION = /^(?:\$\(|`|<\()/
/** A program's name without its directory; a substitution word (`$(curl …/x)`) stays whole. */
const program = (word: string | undefined) => (SUBSTITUTION.test(word ?? "") ? word! : (word?.split("/").at(-1) ?? ""))
const fileName = (path: string) => path.split("/").at(-1) ?? ""

/** The words from the program on: precommands (`sudo`, `env A=b`, `time` …; one decoder with main's planner) and the program's directory dropped. */
function programWords(words: readonly string[]): string[] {
  const index = programIndex(words)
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
  if (commands.some(({ words }) => isGlobalPackageInstall(words))) return true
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

/** The same of a whole command as the model wrote it. */
export function installsSoftware(command: string): boolean {
  return installs(scriptCommands(command), new Set(), 0)
}

/**
 * #2000 C1 review: the request's global installs and declared add-on commands (`addons`, from `declaredAddonResources`) as their
 * static words — what an approval of this request covers, and so what main may run outside the fence. A command whose words the
 * shell would still expand is not listed (main's planner does not run it outside the fence either).
 */
export function approvedInstallCommands(resources: readonly string[], addons: ReadonlyMap<string, string>): string[][] {
  return resources.flatMap((resource) => {
    if (!installsHere(resource, addons)) return []
    const words = staticWords(resource)
    return words ? [words] : []
  })
}

/** Whether this command by itself is what asks: a software install, or a connector's declared add-on command. */
export function installsHere(resource: string, addons: ReadonlyMap<string, string>): boolean {
  return addons.has(resource) || isSoftwareInstall([resource])
}

/** The words of a single command, when each means what it says. */
function staticWords(resource: string): string[] | undefined {
  const scanned = ShellScan.scan(resource, "bash")
  const words = scanned.kind === "scanned" && scanned.commands.length === 1 ? scanned.commands[0]!.rawWords.map(staticWord) : undefined
  return words?.length && words.every((word): word is string => word !== undefined) ? words : undefined
}

/** Whether `resource` is the install `allowed` names, in another spelling of it (`npm i -g x`, `npm install --global x`). */
export function sameInstall(allowed: string, resource: string): boolean {
  const [one, other] = [staticWords(allowed), staticWords(resource)]
  return one !== undefined && other !== undefined && isSameInstall(one, other)
}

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
    const words = command?.rawWords.map(staticWord)
    if (!words?.every((word) => word !== undefined)) continue
    const match = declared.find((declaredWords) => declaredWords.length === words.length && declaredWords.every((word, at) => word === words[at]))
    if (match) found.set(resource, addonCommandText(match))
  }
  return found
}
