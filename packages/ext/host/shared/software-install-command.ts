// #2000: which simple commands install a package globally onto this Mac — one rule for the approval card in 自动 (ext
// policy/software-install.ts) and for main running an approved install outside the fence like brew (engine/package-manager-plan.ts,
// owner 2026-12-09: 「和 brew 一样，批准后在沙箱外装（推荐）」). Counted: brew install, npm / pnpm / bun with -g, yarn global add,
// uv tool install, pip install --user (also `python -m pip`), pipx / go / cargo / gem / port / mas install, and pipx ensurepath
// (#2004 item 14: it puts what pipx installs on PATH, and like the install it cannot run in the fence). Not counted:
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

/**
 * Words that run the command after them, read alike by the approval card (ext policy), main's planner and main's approval match:
 * the shell scanner's precommands (bash `builtin` `command` `time` `coproc` `!`, zsh `noglob` `nocorrect` `exec` `-`, core/src/shell/
 * scan.ts) plus `sudo`, `env A=b` and `nohup`, each with its options and `A=b` assignments, and any leading `A=b` prefix assignment.
 * Neutral ones leave the program, its privileges and its lifetime as they are.
 */
const PRECOMMANDS = new Set(["builtin", "command", "time", "coproc", "!", "noglob", "nocorrect", "exec", "-", "sudo", "env", "nohup"])
const NEUTRAL_PRECOMMANDS = new Set(["builtin", "command", "time", "coproc", "!", "noglob", "nocorrect", "exec", "-", "env"])
const ASSIGNMENT = /^[A-Za-z_][A-Za-z0-9_]*=/
const precommand = (word: string) => PRECOMMANDS.has(word.split("/").at(-1) ?? "")

/** The index of the program word in a simple command's words (past assignments, precommands and their options). */
export function programIndex(words: readonly string[]): number {
  let index = 0
  while (index < words.length && ASSIGNMENT.test(words[index]!)) index += 1
  while (index < words.length && precommand(words[index]!)) {
    index += 1
    while (index < words.length && (words[index]!.startsWith("-") || ASSIGNMENT.test(words[index]!))) index += 1
  }
  return index
}

/** An approved command (its static words as written) covers what main runs (program and arguments) only word for word, with neutral precommands in front. */
export function approvesCommand(approved: readonly string[], runs: readonly string[]): boolean {
  const at = programIndex(approved)
  if (approved.slice(0, at).some((word) => precommand(word) && !NEUTRAL_PRECOMMANDS.has(word.split("/").at(-1)!))) return false
  return approved.length - at === runs.length && runs.every((word, offset) => approved[at + offset] === word)
}

/**
 * Whether a planned command may leave the fence with what this call's approval covers (the card, or a saved 「始终允许」). A software
 * install — brew's included — and a declared add-on command need it word for word; with none — an unattended run (automations run in
 * 自动, where nobody answers a card), a tier that never asks — they keep the fence. brew's other package work asks no card.
 */
export function mayLeaveFence(plan: { kind: "homebrew" | "addon" | "install"; program: string; argv: readonly string[] }, approvedCommands: readonly (readonly string[])[]): boolean {
  return (plan.kind === "homebrew" && !isGlobalPackageInstall(["brew", ...plan.argv])) || approvedCommands.some((words) => approvesCommand(words, [plan.program, ...plan.argv]))
}

/** The manager a global install runs with (`pip` for pip, pip3 and `python -m pip`), or undefined when the words are not one. */
export function globalInstallManager([name = "", ...args]: readonly string[]): string | undefined {
  const manager = name === "pip3" ? "pip" : name
  const [verb, next] = positionals(manager, args)
  const global = globalMode(manager, args)
  switch (manager) {
    case "brew":
      return verb === "install" || verb === "instal" || verb === "reinstall" ? manager : undefined
    case "npm":
      return NPM_INSTALL.has(verb ?? "") && global ? manager : undefined
    case "pnpm":
    case "bun":
      return (verb === "add" || verb === "install" || verb === "i") && global ? manager : undefined
    case "yarn":
      return verb === "global" && next === "add" ? manager : undefined
    case "uv":
      return verb === "tool" && next === "install" ? manager : undefined
    case "pip":
      return verb === "install" && args.includes("--user") ? manager : undefined
    case "python":
    case "python3":
      return args[0] === "-m" && args[1] === "pip" ? globalInstallManager(["pip", ...args.slice(2)]) : undefined
    case "pipx":
      return verb === "install" || verb === "ensurepath" ? manager : undefined
    case "go":
    case "cargo":
    case "gem":
    case "port":
    case "mas":
      return verb === "install" ? manager : undefined
    default:
      return undefined
  }
}

export function isGlobalPackageInstall(words: readonly string[]): boolean {
  return globalInstallManager(words) !== undefined
}

/**
 * Whether two commands are the same install, spelled another way: npm, pnpm and bun each have several names for the verb and for
 * "for the whole computer". Every other word counts, in its order.
 */
export function isSameInstall(one: readonly string[], other: readonly string[]): boolean {
  const spelled = (words: readonly string[]) => {
    const manager = globalInstallManager(words)
    if (manager === undefined || SHORT_FLAGS[manager] === undefined) return
    const args = words.slice(1)
    const verb = positionals(manager, args)[0]!
    const global = (word: string, index: number) =>
      word === "-g" || word === "--global" || word === "--global=true" || word === "--location=global" || (word === "--location" && args[index + 1] === "global") || (word === "global" && args[index - 1] === "--location")
    const rest = args.filter((word, index) => !global(word, index))
    rest.splice(rest.indexOf(verb), 1)
    return JSON.stringify([manager, ...rest])
  }
  const words = spelled(one)
  return words !== undefined && words === spelled(other)
}

/**
 * Global mode as the manager resolves it (npm's own reading): the last of `-g` (also in a flag cluster) / `--global[=true]` and
 * `--no-global` / `--global=false` wins, `--location global` (`-L`, `=`) also makes it global, and after `--` nothing is an option.
 */
function globalMode(manager: string, args: readonly string[]): boolean {
  const short = SHORT_FLAGS[manager] ?? "g"
  let global = false
  let location: string | undefined
  for (let index = 0; index < args.length; index++) {
    const arg = args[index]!
    if (arg === "--") break
    if (arg === "--global" || arg === "--global=true") global = true
    else if (arg === "--no-global" || arg === "--global=false") global = false
    else if (/^-[A-Za-z]+$/.test(arg) && arg.includes("g") && [...arg.slice(1)].every((letter) => short.includes(letter))) global = true
    else if (arg.startsWith("--location=")) location = arg.slice("--location=".length)
    else if (arg === "--location" || arg === "-L") location = args[++index]
    else if (VALUE_OPTIONS[manager]?.has(arg)) index += 1
  }
  return global || location === "global"
}

/**
 * A shell word's value when the shell would pass it unchanged — no expansion, substitution, glob, brace or tilde — or undefined.
 * Plain characters, `\`-escapes, single quotes, and double quotes without `$` or a backquote (inside them `\` escapes only
 * `$`, a backquote, `"` and `\`, as bash reads them). One decoder for the approval card's matching (ext policy) and for main's
 * planner, so the command approved and the command run outside the fence are read the same way.
 */
export function staticWord(raw: string): string | undefined {
  let value = ""
  let index = 0
  while (index < raw.length) {
    const char = raw[index]!
    if (char === "'") {
      const end = raw.indexOf("'", index + 1)
      if (end < 0) return undefined
      value += raw.slice(index + 1, end)
      index = end + 1
    } else if (char === '"') {
      index += 1
      for (;;) {
        const inner = raw[index]
        if (inner === undefined || inner === "$" || inner === "`") return undefined
        index += 1
        if (inner === '"') break
        if (inner !== "\\") { value += inner; continue }
        const escaped = raw[index]
        if (escaped === undefined || escaped === "\n") return undefined
        if ("$`\"\\".includes(escaped)) { value += escaped; index += 1 } else value += "\\"
      }
    } else if (char === "\\") {
      const escaped = raw[index + 1]
      if (escaped === undefined || escaped === "\n") return undefined
      value += escaped
      index += 2
    } else if (/[\w@%+=:,./-]/.test(char)) {
      value += char
      index += 1
    } else return undefined
  }
  return value
}
