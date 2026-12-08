// #2000 (owner 2026-12-08): installing software onto this Mac asks once in 自动, on the ordinary approval card; 「始终允许」
// saves the command grant and later installs run without asking. Counted: anything installed globally — brew install
// (formula or cask), npm / pnpm / bun with -g, yarn global add, pipx install, uv tool install, go / cargo / gem install,
// MacPorts / App Store installs, pip install --user, and download-and-run installers (`curl … | sh`, `bash -c "$(curl …)"`,
// `bash <(curl …)`, `curl -o f … && sh f`). Not counted: project-local installs (npm install, pip install into the project's
// venv, bun add) and one-off runs
// (npx, uvx, bunx, pipx run, uv tool run).
//
// Input is the shell request's resources as the engine scanned them (`core/src/shell/parse.ts`): one simple command each,
// with a pipeline's stages and a substitution's inner command as separate resources.
import { ShellScan } from "../../../core/src/shell/scan"

const WRAPPERS = new Set(["sudo", "env", "command", "nohup"])
const SHELLS = new Set(["sh", "bash", "zsh", "dash"])
const DOWNLOADERS = new Set(["curl", "wget"])
const DOWNLOAD = /(?:^|[\s(`;|&])(?:\S*\/)?(?:curl|wget)\s/

/** The command's words from the program on: wrappers (`sudo`, `env A=b`) and the program's directory dropped. */
function commandWords(resource: string): string[] {
  const scanned = ShellScan.scan(resource, "bash")
  const words = scanned.kind === "scanned" ? (scanned.commands[0]?.words ?? []) : []
  const program = (word: string | undefined) => word?.split("/").at(-1) ?? ""
  let index = 0
  while (index < words.length && WRAPPERS.has(program(words[index]))) {
    index += 1
    while (index < words.length && (words[index]!.startsWith("-") || /^[A-Za-z_]\w*=/.test(words[index]!))) index += 1
  }
  return index < words.length ? [program(words[index]), ...words.slice(index + 1)] : []
}

function globalPackageInstall([program, ...args]: string[]): boolean {
  const verb = args.find((arg) => !arg.startsWith("-"))
  const global = args.some((arg, index) => arg === "-g" || arg === "--global" || arg === "--location=global" || (arg === "--location" && args[index + 1] === "global"))
  switch (program) {
    case "brew":
      return verb === "install" || verb === "instal" || verb === "reinstall"
    case "npm":
      return (verb === "install" || verb === "i" || verb === "add") && global
    case "pnpm":
    case "bun":
      return (verb === "add" || verb === "install" || verb === "i") && global
    case "yarn":
      return verb === "global" && args[args.indexOf("global") + 1] === "add"
    case "uv":
      return verb === "tool" && args[args.indexOf("tool") + 1] === "install"
    case "pip":
    case "pip3":
      return verb === "install" && args.includes("--user")
    case "python":
    case "python3":
      return args[0] === "-m" && args[1] === "pip" && args[2] === "install" && args.includes("--user")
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

const fileName = (path: string) => path.split("/").at(-1) ?? ""

/** Files a curl / wget command saves: `-o f`, `--output=f`, `-O` (the URL's name); wget saves under the URL's name by default. */
function downloadedFiles([program, ...args]: string[]): string[] {
  const urls = args.filter((arg) => /^https?:\/\//.test(arg)).map((url) => fileName(URL.parse(url)?.pathname ?? ""))
  const named = args.flatMap((arg, index) => {
    const option = program === "curl" ? /^(?:-[A-Za-z]*o|--output)$/ : /^(?:-[A-Za-z]*O|--output-document)$/
    const inline = (program === "curl" ? /^(?:-[A-Za-z]*o|--output=)(.+)$/ : /^(?:-[A-Za-z]*O|--output-document=)(.+)$/).exec(arg)
    return option.test(arg) ? [args[index + 1] ?? ""] : inline ? [inline[1]!] : []
  })
  const remoteName = program === "curl" ? args.some((arg) => arg === "--remote-name" || /^-[A-Za-z]*O[A-Za-z]*$/.test(arg)) : !named.length
  return [...named.filter((name) => name !== "-"), ...(remoteName ? urls : [])].map(fileName).filter(Boolean)
}

/** How a shell command gets its script: stdin (a pipe), a `-c` string, or a script operand. */
function shellScript([program, ...args]: string[]): { stdin: true } | { text: string } | undefined {
  if (!SHELLS.has(program ?? "")) return
  for (const [index, arg] of args.entries()) {
    if (arg === "--" || arg === "-s") return { stdin: true }
    if (arg === "-c") return { text: args[index + 1] ?? "" }
    if (!arg.startsWith("-")) return { text: arg }
  }
  return { stdin: true }
}

/** True when this shell request installs software onto the Mac (see the header for the split). */
export function isSoftwareInstall(resources: readonly string[]): boolean {
  const commands = resources.map(commandWords)
  if (commands.some(globalPackageInstall)) return true
  const downloads = commands.filter(([program]) => DOWNLOADERS.has(program ?? ""))
  const fetched = new Set(downloads.flatMap(downloadedFiles))
  return commands.some((words) => {
    // A downloaded file run directly (`./install.sh`; the program's directory is already dropped).
    if (fetched.has(words[0] ?? "")) return true
    const script = shellScript(words)
    if (!script) return false
    return "stdin" in script ? downloads.length > 0 : DOWNLOAD.test(script.text) || fetched.has(fileName(script.text))
  })
}
