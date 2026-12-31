// The part of G5 that keeps the desktop host narrow (design §6.10 ①, §6.14, HC-01).
// Owns `LOOKED_THROUGH` (enforced whole files), `REVIEWED_HINTS` (five triage answers beside `(file, method, touchDigest)`),
// syntax-tree reach analysis (`readBody`), git history move/change tracking (fails loudly), B1 report, and B4 scope diff.
import { execFileSync } from "node:child_process"
import { existsSync, readFileSync } from "node:fs"
import { join, resolve } from "node:path"
import { extractHostCore, type HostUseCase } from "./g5-host"
import type { DesignScopeRow, PlanTablesSnapshot } from "./plan-tables"
import { lexRust, readWorkspaceSources, type RustToken, stripCfgTestTokens } from "./rules"
import { type Expr, readArguments, readBody } from "./rust-expr"
import { implHeader, isTestOnlyFile, lineOf, parseItems, type RustItem } from "./rust-items"
import { below } from "./rust-walk"

export const DEFAULT_HINT_BASE = "29fbb46e5b"
export const LOOKED_THROUGH = [
  "account.rs", "account/menu.rs", "account/overview.rs", "account/renewal.rs", "account/wallet.rs", "activity.rs",
  "approval_desk.rs", "approvals.rs", "automation.rs", "automation/changes.rs", "automation/in_cloud.rs",
  "automation/login.rs", "automation/model.rs", "automation/page.rs", "automation/run_sheet.rs", "automation_host.rs",
  "automation_wakes.rs", "background.rs", "begin.rs", "cloud.rs", "cloud/runs.rs", "cloud/tasks.rs", "conversation.rs",
  "conversation/comments.rs", "conversation/looks.rs", "conversation/page.rs", "conversation/pictures.rs",
  "conversation/sending.rs", "customization.rs", "customization/project_trust.rs", "customization/sign_in.rs",
  "customization/sources.rs", "customization/starts.rs", "data_clear/host.rs", "data_clear/mod.rs", "data_clear/steps.rs",
  "engine_events.rs", "extensions_host.rs", "extensions_host/chat_installs.rs", "extensions_host/connectors.rs",
  "extensions_host/foreign_plugins.rs", "extensions_host/hub.rs", "extensions_host/plugin_code.rs",
  "extensions_host/preinstalled.rs", "extensions_host/project_plugins.rs", "extensions_host/project_trust.rs", "frame.rs",
  "input.rs", "kept.rs", "kernel.rs", "links.rs", "local_import.rs", "look_ups.rs", "memory_worker.rs", "mod.rs",
  "models.rs", "models/providers.rs", "notices.rs", "pages.rs", "palette.rs", "problems.rs", "receipts.rs", "runtimes.rs",
  "settings.rs", "settings/editors.rs", "settings/language.rs", "settings/rows.rs", "settings/shortcuts.rs",
  "settings/sounds.rs", "settings_writer.rs", "shell.rs", "sidebar.rs", "sidecar_answers.rs", "sites.rs", "startup.rs",
  "system/alerts.rs", "system/broken.rs", "system/chats.rs", "system/command_line.rs", "system/diagnosis.rs",
  "system/mod.rs", "system/news.rs", "system/papers.rs", "system/sleep.rs", "system/storage.rs", "system/updates.rs",
  "system/welcome.rs", "tool_rules.rs", "use_cases.rs", "web_views.rs", "window.rs", "workspace.rs", "workspace/answers.rs",
  "workspace/chat_reads.rs", "workspace/comments.rs", "workspace/connector_apps.rs", "workspace/pictures.rs",
  "workspace/produced.rs", "workspace/review.rs", "workspace/terminals.rs", "workspace/unsaved.rs",
  "workspace/user_files.rs",
]
/** Whether the hints of `rel` fail the gate: it is listed, or lies in the folder of a use case whose own module is. */
export function coversFile(lookedThrough: readonly string[], rel: string): boolean {
  return lookedThrough.includes(rel) || lookedThrough.some(file => !file.includes("/") && rel.startsWith(file.slice(0, -3) + "/"))
}
export const HINT_ANSWERS = [
  "violation", "coordination of several domains", "window", "pure helper", "not clear",
] as const
export type HintAnswer = (typeof HINT_ANSWERS)[number]
const EXEMPT_ANSWERS = new Set<HintAnswer>(["coordination of several domains", "window", "pure helper"])

export type ReviewedHint = { file: string; method: string; touchDigest: string; answer: HintAnswer; reason: string }
export const REVIEWED_HINTS: readonly ReviewedHint[] = [
  { file: "cloud/tasks.rs", method: "shown_tasks", touchDigest: "c9ee5de2f8d89f76", answer: "coordination of several domains", reason: "Joins what a window shows of the abilities with their catalog entries, and has codepuppy-cloud read each as its form (TaskForm::catalog_entry)." },
  { file: "cloud/tasks.rs", method: "task_field", touchDigest: "0f23316d9b907741", answer: "coordination of several domains", reason: "Finds the page's nth field among the forms of shown_tasks, which joins the abilities page with codepuppy-cloud." },
  { file: "customization.rs", method: "is_checking_catalog", touchDigest: "c9ee5de2f8d89f76", answer: "window", reason: "Joins the one ask of the state nobody pressed for with the press for it that any open window waits for; a page is drawn by it through &self, which Own cannot give." },
  { file: "customization.rs", method: "ledger_scope", touchDigest: "f5f728cb0c7c6b89", answer: "coordination of several domains", reason: "Joins the project that is open in the chat of a window (workspace) with where a package is installed (extensions), so that a project scope is never another project than that one." },
  { file: "runtimes.rs", method: "runtimes_effect", touchDigest: "70f71d9e158c6855", answer: "coordination of several domains", reason: "Required empty HostEffect::Runtimes dispatch stub generated by use_cases! (use_cases.rs:237)." },
  { file: "workspace/answers.rs", method: "save_answer_table", touchDigest: "07befc3c1503681a", answer: "window", reason: "Hands the table that markdown_table finds in the answer to SystemAsk::SaveText of the window that was pressed; no use case is touched." },
  { file: "workspace/terminals.rs", method: "terminal_drawn", touchDigest: "89a89104bbe946ed", answer: "window", reason: "Goes through self.windows and draws those again whose rail shows the terminal; WorkspaceScope::shown_terminal says which one that is." },
  { file: "workspace/terminals.rs", method: "typed_terminal", touchDigest: "89a89104bbe946ed", answer: "window", reason: "Looks up in self.windows what the window is on. WorkspaceScope::focused_terminal and TerminalInstance::accepts_typing say which terminal takes the keys." },
  { file: "engine_events.rs", method: "chats_unlisted", touchDigest: "47f2de0cc9cedbdc", answer: "window", reason: "Tells every window that searches the chats that they could not be read; that they were not is ServerScope::leaves_chats_unread." },
  { file: "engine_events.rs", method: "read_for", touchDigest: "47f2de0cc9cedbdc", answer: "window", reason: "Takes back what a window shows of the read before; that it waits for the next one is ServerScope::is_awaited_by." },
  { file: "engine_events.rs", method: "open_folders", touchDigest: "07befc3c1503681a", answer: "window", reason: "Read-only query on self.windows: the folders of the chats the open windows show." },
  { file: "workspace/user_files.rs", method: "file_in", touchDigest: "7398f354e92d4e5f", answer: "window", reason: "Puts the folder of the chat a window is in (chat_of) before the path of a file there; no use case is touched." },
  { file: "workspace/user_files.rs", method: "go_to", touchDigest: "07befc3c1503681a", answer: "window", reason: "Hands an address to SystemAsk::OpenLink of the window that was pressed. Where a link leads is LinkTarget of codepuppy-workspace." },
  { file: "account/overview.rs", method: "shows_account", touchDigest: "07befc3c1503681a", answer: "window", reason: "Read-only query on self.windows checking whether any open window shows Surface::Account." },
  { file: "system/mod.rs", method: "quit", touchDigest: "07befc3c1503681a", answer: "window", reason: "Forwards SystemAsk::Quit to the last open window via self.windows without touching any use case." },
  { file: "system/papers.rs", method: "open_uninstall_help", touchDigest: "07befc3c1503681a", answer: "window", reason: "Forwards SystemAsk::OpenLink for the uninstall help URL via self.windows without touching any use case." },
  { file: "mod.rs", method: "draft_key", touchDigest: "07befc3c1503681a", answer: "window", reason: "Read-only query on self.windows for the draft of the chat a window is in (ChatSlot::draft)." },
  { file: "mod.rs", method: "chat_session", touchDigest: "07befc3c1503681a", answer: "window", reason: "Read-only query on self.windows for the session of the chat a window is in." },
  { file: "mod.rs", method: "chat_project", touchDigest: "878b3b82938ba23d", answer: "coordination of several domains", reason: "Joins the chat a window is in with the project codepuppy-workspace has open for its folder." },
  { file: "conversation/composer.rs", method: "chat_folder", touchDigest: "07befc3c1503681a", answer: "window", reason: "Read-only query on self.windows for the folder of the chat a window is in." },
  { file: "conversation/inspect.rs", method: "chat_shown", touchDigest: "07befc3c1503681a", answer: "window", reason: "Read-only query on self.windows for the chat a window is in once it has begun, with its folder." },
  { file: "pages.rs", method: "pressed_by", touchDigest: "ebaec88365e27030", answer: "window", reason: "Whose the page was that the window drew, and before it drew one whoever is signed in; AccountScope::signed_in says who that is." },
  { file: "pages.rs", method: "unsent", touchDigest: "e0e6f1b37715abe6", answer: "coordination of several domains", reason: "Joins what became of the last send of the chat (ConversationScope::unsent) with whether the models of the window still stop it (stopped_send) and which key is missing." },
  { file: "workspace/comments.rs", method: "act_on_comments", touchDigest: "6833412290ea7d47", answer: "coordination of several domains", reason: "The line comes from the changes of the workspace (TurnReview::commented), what is written about it is of the conversation, and the keyboard goes back in the window." },
  { file: "workspace/comments.rs", method: "back_to_line", touchDigest: "2267ca21e0c70f9b", answer: "coordination of several domains", reason: "Finds the row a comment of the conversation stands under among those the window shows of the changes (line_row), and has the window go there." },
  { file: "workspace/comments.rs", method: "line_notes", touchDigest: "b6b6235116ec730c", answer: "coordination of several domains", reason: "Puts the comments of the conversation under the lines of the changes they are about; that a line is still there TurnReview says (still_has)." },
  { file: "workspace/review.rs", method: "rows_in", touchDigest: "ebdfd18e5105f983", answer: "coordination of several domains", reason: "The rows of the changes as the window has them open, with the places of the comments of the conversation between them (line_notes)." },
  { file: "workspace.rs", method: "written_outside", touchDigest: "878b3b82938ba23d", answer: "coordination of several domains", reason: "Joins the folder of the chat a window is in with the edit codepuppy-workspace has of a file there; whether somebody else wrote into it the edit says (outside)." },
  { file: "models.rs", method: "chat_choice", touchDigest: "df2284fae26756f4", answer: "coordination of several domains", reason: "Brings what codepuppy-session keeps of the chat (the pick, the model of its next message) and the default of the settings to ChatChoice::for_chat of codepuppy-models, which decides." },
  { file: "models.rs", method: "stopped_send", touchDigest: "86b759accfc5c380", answer: "coordination of several domains", reason: "Joins what became of the last send of the chat (ConversationScope::unsent) with whether the models of the window still stop it (send_block of codepuppy-models)." },
  { file: "workspace.rs", method: "file_shown_in", touchDigest: "878b3b82938ba23d", answer: "window", reason: "Read-only query on self.windows for the chat a window is in; which file stands beside it WorkspaceScope::shown_file says." },
  { file: "workspace.rs", method: "rail_page", touchDigest: "878b3b82938ba23d", answer: "window", reason: "Read-only: hands what the window is in, what it chose and whether its preview has something to RailState of feature-workspace, which says which page that is." },
  { file: "workspace.rs", method: "file_as_pressed", touchDigest: "07befc3c1503681a", answer: "window", reason: "Read-only query on self.windows for the place the pressed file has in the frame that was drawn since; no use case is touched." },
  { file: "workspace.rs", method: "chat_of", touchDigest: "07befc3c1503681a", answer: "window", reason: "Read-only query on self.windows for the chat a window is in, or that it is in none." },
  { file: "workspace.rs", method: "is_looked_for", touchDigest: "89a89104bbe946ed", answer: "window", reason: "Joins the page of the rail a window is on (rail_page) with what was looked at in its workspace (facts)." },
  { file: "workspace.rs", method: "look_at_changes", touchDigest: "232f1ae39132ab73", answer: "window", reason: "Gathers the changes that the windows in the workspace chose (views_of) for one look; the look itself is LookAt's." },
  { file: "workspace.rs", method: "views_of", touchDigest: "07befc3c1503681a", answer: "window", reason: "Read-only query on self.windows for what those in one workspace show of it; no use case is touched." },
  { file: "workspace.rs", method: "is_edited_beside", touchDigest: "fd78496f7d7c9857", answer: "coordination of several domains", reason: "Joins what the window shows beside its chat (rail_page, file_shown_in) with the edit the workspace has of that file; whether it is edited WorkspaceScope::is_edited says." },
  { file: "automation/page.rs", method: "automation_text", touchDigest: "571a8a85a1347180", answer: "window", reason: "Read-only query for what a field holds while the window shows the automations; kept_automation_text has the text." },
  { file: "automation/page.rs", method: "kept_automation_text", touchDigest: "71f2aa7b7254377d", answer: "window", reason: "Read-only query on self.windows for what a field of the page it keeps holds; AutomationWindow::text says what that is." },
  { file: "automation/page.rs", method: "shown_automation", touchDigest: "71f2aa7b7254377d", answer: "window", reason: "Read-only query on self.windows for the automation its page shows; AutomationWindow::shown says which one that is." },
  { file: "automation/page.rs", method: "pressed_automation", touchDigest: "7795f00d72dfdb0f", answer: "window", reason: "Which automation the page was drawn with that the window was pressed on; before it drew one shown_automation says it." },
  { file: "window.rs", method: "close_notice", touchDigest: "a7442b719ae27de0", answer: "coordination of several domains", reason: "Closes whichever of two notices the last frame drew: the window's own (job_error) or that of its chat (ConversationScope::unsent)." },
  { file: "shell.rs", method: "chat_becomes", touchDigest: "70524ecb9eda6a01", answer: "window", reason: "Writes which chat a window is in (ChatSlot), which a use case only sees (Own::chat); its trail takes in where it was before that and stays there after it." },
  { file: "system/alerts.rs", method: "is_seen", touchDigest: "c493b94554642ccb", answer: "window", reason: "Read-only query on self.windows: whether one that has what the notice is about is in front, or any at all when none has it; what is shown and heard of it then AlertKind::told says." },
  { file: "system/alerts.rs", method: "windows_with", touchDigest: "2fe07dcd8bd54644", answer: "window", reason: "Read-only query on self.windows for those that show a chat, or else those that had it (SystemWindow::chats); a click on its notice leads to the last of them." },
]

const EVERYTHING = "everything"
const OWN = ["own", "with_own"]
export type HostMethod = { file: string; tokens: RustToken[]; item: RustItem; trait?: string }
type Reach = { touches: Set<string>; calls: Set<string> }
const is = (tok: RustToken | undefined, value: string) => !!tok && tok.kind !== "string" && tok.value === value

export function touchDigestOf(directTouches: Iterable<string>, directCalls: Iterable<string>, reachedTouches: Iterable<string>): string {
  const payload = JSON.stringify({
    direct: [...new Set(directTouches)].sort(),
    calls: [...new Set(directCalls)].sort(),
    touches: [...new Set(reachedTouches)].sort(),
  })
  return new Bun.CryptoHasher("sha256").update(payload).digest("hex").slice(0, 16)
}

/** Syntax-tree reach of a `HostCore` method: unwraps parens/borrows/derefs (`(self).x`, `(&mut *self).x`) and fails loudly on unread syntax. */
function namedIn({ file, tokens, item }: HostMethod, fields: Set<string>, states: Map<string, string>): Reach {
  const reach: Reach = { touches: new Set(), calls: new Set() }
  if (!item.body) return reach
  let body: Expr
  try { body = readBody(tokens, ...item.body) }
  catch (err) { throw new Error(`g5-methods: failed to parse ${file}::${item.name ?? "<fn>"}: ${(err as Error).message}`) }
  const selfLocals = new Set<string>()
  const consumedSelf = new Set<number>()
  const isSelfExpr = (e: Expr): boolean =>
    (e.kind === "path" && e.segments.length === 1 && (e.segments[0] === "self" || selfLocals.has(e.segments[0]!))) ||
    (e.kind === "lend" && isSelfExpr(e.value))
  const markConsumed = (e: Expr) => {
    if (e.kind === "path" && e.segments.length === 1 && e.segments[0] === "self") consumedSelf.add(e.offset)
    else if (e.kind === "lend") markConsumed(e.value)
  }
  const visit = (root: Expr) => {
    for (const node of below(root)) {
      if (node.kind === "block") {
        for (const st of node.statements) {
          if (st.kind === "let" && st.pattern.kind === "bind" && st.value && isSelfExpr(st.value)) {
            selfLocals.add(st.pattern.name)
            markConsumed(st.value)
          }
        }
      }
      if (node.kind === "field" && isSelfExpr(node.receiver)) {
        markConsumed(node.receiver)
        reach.touches.add(fields.has(node.name) ? node.name : EVERYTHING)
      } else if (node.kind === "method" && isSelfExpr(node.receiver)) {
        markConsumed(node.receiver)
        if (!OWN.includes(node.name)) reach.calls.add(node.name)
        else {
          const idx = tokens.findIndex(t => t.offset === node.offset && t.value === node.name)
          const state = idx !== -1 && is(tokens[idx + 1], "::") && is(tokens[idx + 2], "<") ? states.get(tokens[idx + 3]?.value ?? "") : undefined
          reach.touches.add(state ?? EVERYTHING)
        }
      } else if (node.kind === "opaque" && node.inside && tokens.slice(node.inside[0], node.inside[1]).some(t => is(t, "self"))) {
        for (const arg of readArguments(tokens, node.inside)) visit(arg)
      }
    }
    for (const node of below(root)) {
      if (node.kind === "path" && node.segments.length === 1 && node.segments[0] === "self" && !consumedSelf.has(node.offset)) {
        reach.touches.add(EVERYTHING)
      }
    }
  }
  visit(body)
  return reach
}

export function reachDetailOf(methods: HostMethod[], fields: string[], states: Map<string, string>) {
  const named = new Map(methods.map(method => [method, namedIn(method, new Set(fields), states)]))
  const byName = Map.groupBy(methods, method => method.item.name ?? "")
  return methods.map(method => {
    const direct = named.get(method)!
    const touches = new Set<string>()
    const seen = new Set([method])
    for (const one of seen) {
      const { touches: dt, calls } = named.get(one)!
      dt.forEach(field => touches.add(field))
      for (const call of calls) {
        if (!byName.has(call)) touches.add(EVERYTHING)
        byName.get(call)?.forEach(called => seen.add(called))
      }
    }
    return { method, touches, directTouches: direct.touches, directCalls: direct.calls, touchDigest: touchDigestOf(direct.touches, direct.calls, touches) }
  })
}

export function reachOf(methods: HostMethod[], fields: string[], states: Map<string, string>) {
  return reachDetailOf(methods, fields, states).map(({ method, touches }) => ({ method, touches }))
}

export function misplaced(touches: Set<string>) {
  const others = [...touches].filter(field => field !== "windows")
  if (others.includes(EVERYTHING) || others.length > 1 || (touches.has("kernel") && touches.has("windows"))) return undefined
  return others.length ? "touches " + others[0] + " alone and belongs there" : "touches no use case and belongs to no host"
}

export function evaluateHintAnswer(
  file: string,
  method: string,
  touchDigest: string,
  reviewed: readonly ReviewedHint[] = REVIEWED_HINTS,
): { status: "answered" | "void" | "unanswered"; entry?: ReviewedHint; exempt: boolean } {
  const entry = reviewed.find(r => r.file === file && r.method === method)
  if (!entry) return { status: "unanswered", exempt: false }
  if (entry.touchDigest !== touchDigest) return { status: "void", entry, exempt: false }
  return { status: "answered", entry, exempt: EXEMPT_ANSWERS.has(entry.answer) }
}

export function enforcedScopesOf(appFiles: readonly string[], cases: readonly HostUseCase[], lookedThrough: readonly string[] = LOOKED_THROUGH): Set<string> {
  const enforced = new Set<string>()
  const lookedSet = new Set(lookedThrough)
  for (const one of cases) {
    if (!one.module) continue
    const ownFiles = appFiles.filter(f => f === one.module + ".rs" || f.startsWith(one.module + "/"))
    if (ownFiles.length > 0 && ownFiles.every(f => lookedSet.has(f))) enforced.add(one.field)
  }
  return enforced
}

export function enforcedMethodIndex(files: Map<string, string>, app: { name: string; dir: string }, lookedThrough: readonly string[] = LOOKED_THROUGH): Map<string, string> {
  const within = app.dir + "/src/application/"
  const out = new Map<string, string>()
  for (const [file, raw] of files) {
    const rel = file.slice(within.length)
    if (!file.startsWith(within) || isTestOnlyFile(file) || !coversFile(lookedThrough, rel)) continue
    const tokens = stripCfgTestTokens(lexRust(raw, file), file)
    const visit = (items: RustItem[], owner?: string, trait?: string) => {
      for (const item of items) {
        if (item.kind === "fn" && owner === "HostCore" && !trait && item.name) out.set(item.name, rel)
        if (!item.body) continue
        if (item.kind === "mod") visit(parseItems(tokens, file, item.body[0] + 1, item.body[1]))
        if (item.kind === "impl") {
          const header = implHeader(tokens, item)
          visit(parseItems(tokens, file, item.body[0] + 1, item.body[1]), header.selfType.at(-1), header.trait?.at(-1))
        }
      }
    }
    visit(parseItems(tokens, file))
  }
  return out
}

function readGitBlobs(repoRoot: string, specs: string[]): Map<string, string> {
  const out = new Map<string, string>()
  if (!specs.length) return out
  const unique = [...new Set(specs)]
  const batch = execFileSync("git", ["cat-file", "--batch"], { cwd: repoRoot, input: unique.join("\n") + "\n", maxBuffer: 512 << 20 })
  let pos = 0
  for (const spec of unique) {
    const nl = batch.indexOf(10, pos)
    if (nl === -1) throw new Error(`g5-methods: truncated git cat-file output at ${spec}`)
    const header = batch.subarray(pos, nl).toString("utf8").split(" ")
    if (header[1] === "missing") { pos = nl + 1; continue }
    const size = Number(header[2])
    out.set(spec, batch.subarray(nl + 1, nl + 1 + size).toString("utf8"))
    pos = nl + 1 + size + 1
  }
  return out
}

const priorEnforcedCache = new Map<string, Map<string, string>>()

/** Reads the methods of the files `LOOKED_THROUGH` covers at `since`, at every commit in `since..HEAD` touching one, and at `HEAD`. Fails loudly if git history cannot be read. */
export function readPriorEnforcedMethods(
  repoRoot: string,
  workspaceRel = "codepuppy-desktop",
  since = DEFAULT_HINT_BASE,
  lookedThrough: readonly string[] = LOOKED_THROUGH,
): Map<string, string> {
  const key = `${repoRoot}|${workspaceRel}|${since}|${lookedThrough.join(",")}`
  const cached = priorEnforcedCache.get(key)
  if (cached) return cached
  for (const ref of [since, "HEAD"]) {
    try { execFileSync("git", ["cat-file", "-e", `${ref}^{commit}`], { cwd: repoRoot, stdio: "pipe" }) }
    catch (err) { throw new Error(`g5-methods: cannot read git revision ${ref} in ${repoRoot}: ${(err as Error).message}`) }
  }
  const appDir = "apps/desktop/src/application"
  const prefix = `${workspaceRel}/${appDir}/`
  // A file covers those below it: `account.rs` all of `account/`.
  const covered = lookedThrough.flatMap(rel => [prefix + rel, ...(rel.includes("/") ? [] : [prefix + rel.slice(0, -3) + "/"])])
  const git = (...args: string[]) => execFileSync("git", [...args, "--", ...covered], { cwd: repoRoot, encoding: "utf8", maxBuffer: 32 << 20 })
  const isProduction = (rel: string) => rel.endsWith(".rs") && !isTestOnlyFile(rel)
  const log = git("log", "--format=C %H", "--name-only", `${since}..HEAD`)
  const entries: Array<{ rel: string; spec: string }> = []
  let sha = ""
  for (const line of log.split("\n")) {
    if (line.startsWith("C ")) { sha = line.slice(2).trim(); continue }
    if (sha && line.startsWith(prefix) && isProduction(line)) entries.push({ rel: line.slice(prefix.length), spec: `${sha}:${line}` })
  }
  for (const ref of [since, "HEAD"]) {
    for (const file of git("ls-tree", "-r", "--full-tree", "--name-only", ref).split("\n").filter(isProduction)) entries.push({ rel: file.slice(prefix.length), spec: `${ref}:${file}` })
  }
  const blobs = readGitBlobs(repoRoot, entries.map(e => e.spec))
  const out = new Map<string, string>()
  for (const { rel, spec } of entries) {
    const raw = blobs.get(spec)
    if (!raw) continue
    for (const [m, f] of enforcedMethodIndex(new Map([[`${appDir}/${rel}`, raw]]), { name: "codepuppy-desktop", dir: "apps/desktop" }, [rel])) {
      if (!out.has(m)) out.set(m, f)
    }
  }
  priorEnforcedCache.set(key, out)
  return out
}

/** Exact line span `[startLine, endLine]` of every `fn` in `raw` (leading `///`/`//`/`#[...]` comments included, never crossing blank lines or prior `fn`). */
export function methodLineSpans(raw: string, file: string): Array<{ name: string; startLine: number; endLine: number }> {
  const tokens = stripCfgTestTokens(lexRust(raw, file), file)
  const lines = raw.split("\n")
  const spans: Array<{ name: string; headLine: number; endLine: number }> = []
  const visit = (items: RustItem[]) => {
    for (const item of items) {
      if (item.kind === "fn" && item.name) {
        const headLine = lineOf(raw, tokens[item.head]?.offset)
        const endLine = lineOf(raw, tokens[Math.max(item.head, item.end - 1)]?.offset)
        spans.push({ name: item.name, headLine, endLine })
      }
      if (item.body && (item.kind === "impl" || item.kind === "mod")) visit(parseItems(tokens, file, item.body[0] + 1, item.body[1]))
    }
  }
  visit(parseItems(tokens, file))
  spans.sort((a, b) => a.headLine - b.headLine)
  let prevEnd = 0
  return spans.map(({ name, headLine, endLine }) => {
    let startLine = headLine
    while (startLine - 1 > prevEnd) {
      const prev = (lines[startLine - 2] ?? "").trim()
      if (!prev || !(prev.startsWith("///") || prev.startsWith("//") || prev.startsWith("#["))) break
      startLine -= 1
    }
    prevEnd = Math.max(prevEnd, endLine)
    return { name, startLine, endLine }
  })
}

export type ScopeComparison = {
  registered: Array<{ name: string; state: string; field: string; where: string }>
  design: Array<{ group: string; aliases: string[]; where: string }>
  missingOwnerRow: Array<{ name: string; state: string; field: string; where: string }>
  missingScope: Array<{ group: string; where: string }>
}

const normScope = (raw: string) => raw.toLowerCase().replace(/[^a-z0-9]/g, "")

export function compareHostScopes(cases: readonly HostUseCase[], designScopes: readonly DesignScopeRow[], useCasesFile = "apps/desktop/src/application/use_cases.rs"): ScopeComparison {
  const registered = cases.map(c => ({ name: c.name, state: c.state, field: c.field, where: `${useCasesFile}:${c.line}` }))
  const design = designScopes.map(d => ({ group: d.group, aliases: d.aliases, where: `design.md:${d.line}` }))
  const keysOfCase = (c: HostUseCase) => new Set([normScope(c.name), normScope(c.field), normScope(c.state.replace(/(?:Scope|Host)$/, ""))])
  const keysOfDesign = (d: DesignScopeRow) => new Set(d.aliases.map(normScope))
  const missingOwnerRow = cases.filter(c => { const ck = keysOfCase(c); return !designScopes.some(d => [...keysOfDesign(d)].some(k => ck.has(k))) }).map(c => ({ name: c.name, state: c.state, field: c.field, where: `${useCasesFile}:${c.line}` }))
  const missingScope = designScopes.filter(d => { const dk = keysOfDesign(d); return !cases.some(c => [...keysOfCase(c)].some(k => dk.has(k))) }).map(d => ({ group: d.group, where: `design.md:${d.line}` }))
  return { registered, design, missingOwnerRow, missingScope }
}

export type HostMethodHint = {
  file: string; line: number; method: string; useCase: string; touches: string[]; reason: string; enforced: boolean; touchDigest: string
  answer: HintAnswer | null; answerStatus: "answered" | "void" | "unanswered"; answerReason?: string
  age: "new" | "old" | "unknown"; changes: number | null; fileChanges: number | null; movedFromEnforced?: string
}

export type HostMethodsReport = {
  kind: "report"; revision: string; since: string; historyAvailable: boolean
  counts: {
    totalFiles: number; listedFiles: number; enforcedFiles: number; filesWithHints: number; totalHostMethods: number; totalHints: number
    newHints: number; oldHints: number; enforcedViolations: number; movedFromEnforced: number
    byAnswer: Record<string, number>; voidAnswers: number; byUseCase: Record<string, number>
  }
  enforcedFiles: string[]
  movedFromEnforced: Array<{ method: string; from: string; to: string; line: number }>
  voidAnswers: Array<{ file: string; method: string; answer: HintAnswer; expectedDigest: string; actualDigest: string }>
  scopes?: ScopeComparison
  hints: HostMethodHint[]
}

function readGitAppSources(repoRoot: string, ref: string, workspaceRel: string): Map<string, string> {
  try { execFileSync("git", ["cat-file", "-e", `${ref}^{commit}`], { cwd: repoRoot, stdio: "pipe" }) }
  catch (err) { throw new Error(`g5-methods: cannot read git revision ${ref} in ${repoRoot}: ${(err as Error).message}`) }
  const appPrefix = `${workspaceRel}/apps/desktop/src/`
  const listing = execFileSync("git", ["ls-tree", "-r", "-z", "--name-only", ref, "--", appPrefix], { cwd: repoRoot, encoding: "utf8", maxBuffer: 32 << 20 })
  const paths = listing.split("\0").filter(p => p.endsWith(".rs"))
  const blobs = readGitBlobs(repoRoot, paths.map(p => `${ref}:${p}`))
  const files = new Map<string, string>()
  for (const p of paths) { const raw = blobs.get(`${ref}:${p}`); if (raw !== undefined) files.set(p.slice(workspaceRel.length + 1), raw) }
  return files
}

/** Counts commits touching each file and each method span in `since..HEAD` (own leading comments included, next method's excluded). Fails loudly on git error. */
export function readGitChangeCounts(repoRoot: string, since: string, workspaceRel: string) {
  const prefix = `${workspaceRel}/apps/desktop/src/application/`
  const fileCommits = new Map<string, Set<string>>()
  const methodCommits = new Map<string, Set<string>>()
  const raw = execFileSync("git", ["log", "--no-merges", "--format=COMMIT %H", "-U0", "-p", `${since}..HEAD`, "--", prefix], { cwd: repoRoot, encoding: "utf8", maxBuffer: 64 << 20 })
  type Hunk = { sha: string; file: string; full: string; oldStart: number; oldCount: number; newStart: number; newCount: number }
  const hunks: Hunk[] = []
  const specs: string[] = []
  let sha = ""
  let file = ""
  let full = ""
  for (const line of raw.split("\n")) {
    if (line.startsWith("COMMIT ")) { sha = line.slice(7).trim(); file = ""; full = ""; continue }
    if (line.startsWith("+++ b/")) {
      full = line.slice(6).trim()
      file = full.startsWith(prefix) ? full.slice(prefix.length) : ""
      if (file) fileCommits.set(file, (fileCommits.get(file) ?? new Set()).add(sha))
      continue
    }
    if (!file || !line.startsWith("@@ ")) continue
    const m = /^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@/.exec(line)
    if (!m) continue
    const h: Hunk = { sha, file, full, oldStart: Number(m[1]), oldCount: m[2] ? Number(m[2]) : 1, newStart: Number(m[3]), newCount: m[4] ? Number(m[4]) : 1 }
    hunks.push(h)
    specs.push(h.newCount > 0 ? `${sha}:${full}` : `${sha}^:${full}`)
  }
  const blobs = readGitBlobs(repoRoot, specs)
  const spanCache = new Map<string, ReturnType<typeof methodLineSpans>>()
  const spansOf = (spec: string, f: string) => {
    let s = spanCache.get(spec)
    if (!s) { const blob = blobs.get(spec); s = blob ? methodLineSpans(blob, f) : []; spanCache.set(spec, s) }
    return s
  }
  for (const h of hunks) {
    const [spec, lo, hi] = h.newCount > 0
      ? [`${h.sha}:${h.full}`, h.newStart, h.newStart + h.newCount - 1]
      : [`${h.sha}^:${h.full}`, h.oldStart, h.oldStart + Math.max(h.oldCount, 1) - 1]
    for (const sp of spansOf(spec, h.file)) {
      if (sp.endLine >= lo && sp.startLine <= hi) {
        const k = `${h.file}::${sp.name}`
        methodCommits.set(k, (methodCommits.get(k) ?? new Set()).add(h.sha))
      }
    }
  }
  return { available: true, fileCommits, methodCommits }
}

export type AnalyzeHostMethodsOptions = {
  repoRoot?: string; workspaceRel?: string; since?: string; revision?: string
  lookedThrough?: readonly string[]; reviewed?: readonly ReviewedHint[]
  priorFiles?: Map<string, string>; designScopes?: readonly DesignScopeRow[]
}

export function analyzeHostMethods(files: Map<string, string>, app = { name: "codepuppy-desktop", dir: "apps/desktop" }, options: AnalyzeHostMethodsOptions = {}): HostMethodsReport {
  if (!files.size) throw new Error("g5-methods: workspace has no Rust sources")
  const since = options.since ?? DEFAULT_HINT_BASE
  const lookedThrough = [...(options.lookedThrough ?? LOOKED_THROUGH)]
  const reviewed = options.reviewed ?? REVIEWED_HINTS
  const workspaceRel = options.workspaceRel ?? "codepuppy-desktop"
  const cur = extractHostCore(files, app)
  if (!cur.core || !cur.kept || !cur.list) {
    throw new Error(`g5-methods: cannot parse desktop host (${!cur.core ? "DesktopHost" : !cur.kept ? cur.core : "use_cases!"} missing)`)
  }
  const reached = reachDetailOf(cur.methods, cur.fields, new Map(cur.cases.map(c => [c.state, c.field])))
  const priorFiles = options.priorFiles ?? (options.repoRoot ? readGitAppSources(options.repoRoot, since, workspaceRel) : undefined)
  let prevHintKeys: Set<string> | undefined
  let priorEnforced = new Map<string, string>()
  if (priorFiles) {
    const prev = extractHostCore(priorFiles, app)
    const prevReached = reachDetailOf(prev.methods, prev.fields, new Map(prev.cases.map(c => [c.state, c.field])))
    prevHintKeys = new Set(prevReached.filter(({ method, touches }) => !method.trait && method.item.name && method.file.startsWith(prev.within + "/") && misplaced(touches)).map(({ method }) => `${method.file.slice(prev.within.length + 1)}::${method.item.name}`))
    priorEnforced = options.repoRoot ? readPriorEnforcedMethods(options.repoRoot, workspaceRel, since, lookedThrough) : enforcedMethodIndex(priorFiles, app, lookedThrough)
  }
  const history = options.repoRoot ? readGitChangeCounts(options.repoRoot, since, workspaceRel) : { available: false, fileCommits: new Map<string, Set<string>>(), methodCommits: new Map<string, Set<string>>() }
  const currentEnforcedNames = new Set(cur.methods.filter(m => !m.trait && m.item.name && m.file.startsWith(cur.within + "/") && coversFile(lookedThrough, m.file.slice(cur.within.length + 1))).map(m => m.item.name!))

  const hints: HostMethodHint[] = []
  const movedFromEnforced: HostMethodsReport["movedFromEnforced"] = []
  const voidAnswers: HostMethodsReport["voidAnswers"] = []
  let enforcedViolations = 0
  for (const { method, touches, touchDigest } of reached) {
    if (method.trait || !method.item.name || !method.file.startsWith(cur.within + "/")) continue
    const rel = method.file.slice(cur.within.length + 1)
    const line = lineOf(files.get(method.file) ?? "", method.tokens[method.item.head]?.offset)
    const enforced = coversFile(lookedThrough, rel)
    const movedFrom = !enforced ? priorEnforced.get(method.item.name) : undefined
    const isMoved = !!movedFrom && !currentEnforcedNames.has(method.item.name)
    if (isMoved) movedFromEnforced.push({ method: method.item.name, from: movedFrom!, to: rel, line })
    const why = misplaced(touches)
    if (!why) continue
    const nonWindow = [...touches].filter(f => f !== "windows").sort()
    const ev = evaluateHintAnswer(rel, method.item.name, touchDigest, reviewed)
    if (ev.status === "void" && ev.entry) voidAnswers.push({ file: rel, method: method.item.name, answer: ev.entry.answer, expectedDigest: ev.entry.touchDigest, actualDigest: touchDigest })
    if (enforced && !ev.exempt) enforcedViolations += 1
    const key = `${rel}::${method.item.name}`
    hints.push({
      file: rel, line, method: method.item.name, useCase: nonWindow[0] ?? "none", touches: nonWindow, reason: why, enforced, touchDigest,
      answer: ev.entry?.answer ?? null, answerStatus: ev.status, ...(ev.entry?.reason ? { answerReason: ev.entry.reason } : {}),
      age: prevHintKeys ? (prevHintKeys.has(key) ? "old" : "new") : "unknown",
      changes: history.available ? (history.methodCommits.get(key)?.size ?? 0) : null,
      fileChanges: history.available ? (history.fileCommits.get(rel)?.size ?? 0) : null,
      ...(isMoved ? { movedFromEnforced: movedFrom } : {}),
    })
  }
  const ageRank = (a: HostMethodHint["age"]) => (a === "new" ? 0 : a === "old" ? 1 : 2)
  hints.sort((a, b) => ageRank(a.age) - ageRank(b.age) || (b.changes ?? -1) - (a.changes ?? -1) || (b.fileChanges ?? -1) - (a.fileChanges ?? -1) || (a.file < b.file ? -1 : a.file > b.file ? 1 : a.line - b.line))
  const byAnswer: Record<string, number> = {}
  const byUseCase: Record<string, number> = {}
  for (const h of hints) {
    const aKey = h.answerStatus === "void" ? "void" : (h.answer ?? "unanswered")
    byAnswer[aKey] = (byAnswer[aKey] ?? 0) + 1
    byUseCase[h.useCase] = (byUseCase[h.useCase] ?? 0) + 1
  }
  const scopes = options.designScopes ? compareHostScopes(cur.cases, options.designScopes) : undefined
  const enforcedFiles = cur.appFiles.filter(file => coversFile(lookedThrough, file)).sort()
  return {
    kind: "report", revision: options.revision ?? "worktree", since, historyAvailable: !!prevHintKeys || history.available,
    counts: {
      totalFiles: cur.appFiles.length, listedFiles: lookedThrough.length, enforcedFiles: enforcedFiles.length, filesWithHints: new Set(hints.map(h => h.file)).size,
      totalHostMethods: cur.methods.filter(m => !m.trait && m.file.startsWith(cur.within + "/")).length,
      totalHints: hints.length, newHints: hints.filter(h => h.age === "new").length, oldHints: hints.filter(h => h.age === "old").length,
      enforcedViolations, movedFromEnforced: movedFromEnforced.length, byAnswer, voidAnswers: voidAnswers.length, byUseCase,
    },
    enforcedFiles, movedFromEnforced, voidAnswers, ...(scopes ? { scopes } : {}), hints,
  }
}

export function compactHostMethods(report: HostMethodsReport, workspace?: string) {
  const byFile = new Map<string, number>()
  for (const h of report.hints) byFile.set(h.file, (byFile.get(h.file) ?? 0) + 1)
  const byFileTop = [...byFile.entries()].sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0])).slice(0, 12).map(([f, n]) => `${f}:${n}`)
  const formatHint = (h: HostMethodHint) => `${h.file}:${h.line} ${h.method} [${h.useCase},${h.age},${h.changes !== null ? `${h.changes}m/${h.fileChanges ?? 0}f` : "?"},${h.answerStatus === "void" ? "VOID" : (h.answer ?? "-")}]`
  const baseObj = {
    kind: report.kind, revision: report.revision, since: report.since, counts: report.counts,
    ...(report.scopes ? { scopes: { registered: report.scopes.registered.length, design: report.scopes.design.length, missingOwnerRow: report.scopes.missingOwnerRow.map(s => `${s.name}@${s.where.split("/").at(-1)}`), missingScope: report.scopes.missingScope.map(s => `${s.group}@${s.where}`) } } : {}),
    movedFromEnforced: report.movedFromEnforced, voidAnswers: report.voidAnswers, byFileTop, topHints: [] as string[], omitted: report.hints.length,
    fullQuery: ["bun", "scripts/native-architecture/g5-methods.ts", ...(workspace ? ["--workspace", workspace] : [])],
  }
  const budget = 5500
  const selected: string[] = []
  let size = JSON.stringify(baseObj).length
  for (const h of report.hints) {
    const line = formatHint(h)
    if (size + line.length + 4 > budget) break
    selected.push(line)
    size += line.length + 4
  }
  baseObj.topHints = selected
  baseObj.omitted = report.hints.length - selected.length
  return baseObj
}

if (import.meta.main) {
  try {
    const args = Bun.argv.slice(2)
    const arg = (flag: string) => { const idx = args.indexOf(flag); return idx === -1 ? undefined : args[idx + 1] }
    const repoRoot = resolve(import.meta.dir, "../..")
    const workspaceDir = resolve(arg("--workspace") ?? join(repoRoot, "codepuppy-desktop"))
    if (!existsSync(workspaceDir) || !existsSync(join(workspaceDir, "Cargo.toml"))) {
      throw new Error(`g5-methods: missing Cargo workspace at ${workspaceDir}`)
    }
    const since = arg("--since") ?? DEFAULT_HINT_BASE
    const compact = args.includes("--compact")
    const planTables = JSON.parse(readFileSync(join(import.meta.dir, "baseline/plan-tables.json"), "utf8")) as PlanTablesSnapshot
    const revision = execFileSync("git", ["rev-parse", "--short", "HEAD"], { cwd: repoRoot, encoding: "utf8" }).trim()
    const report = analyzeHostMethods(readWorkspaceSources(workspaceDir), { name: "codepuppy-desktop", dir: "apps/desktop" }, {
      repoRoot, since, revision, designScopes: planTables.tables.designScopes,
    })
    const output = compact ? compactHostMethods(report, arg("--workspace")) : report
    if (compact) console.log("{\n" + Object.entries(output).map(([k, v]) => `  ${JSON.stringify(k)}: ${JSON.stringify(v)}`).join(",\n") + "\n}")
    else console.log(JSON.stringify(output, null, 2))
  } catch (err) {
    console.error(JSON.stringify({ error: err instanceof Error ? err.message : String(err) }))
    process.exit(1)
  }
}
