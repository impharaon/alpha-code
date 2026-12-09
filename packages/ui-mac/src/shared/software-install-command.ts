// #2000: which simple commands install a package globally onto this Mac — one rule for the approval card in 自动 (ext
// policy/software-install.ts) and for main running an approved install outside the fence like brew (engine/package-manager-plan.ts,
// owner 2026-12-09: 「和 brew 一样，批准后在沙箱外装（推荐）」). Counted: brew install, npm / pnpm / bun with -g, yarn global add,
// uv tool install, pip install --user (also `python -m pip`), pipx / go / cargo / gem / port / mas install. Not counted:
// project-local installs and one-off runs (npx, uvx, bunx, pipx run, uv tool run).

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

export function isGlobalPackageInstall([name = "", ...args]: readonly string[]): boolean {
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
      return args[0] === "-m" && args[1] === "pip" && isGlobalPackageInstall(["pip", ...args.slice(2)])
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
