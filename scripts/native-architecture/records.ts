// The verification records, by what each says of itself in the front matter of its README.md: whose it is (`scope`) and whether it
// still stands (`status`). Its date and the name of its folder say neither, so no gate names one: a record of tomorrow is looked at
// as this one is, and takes the place of the one it replaced.
import assert from "node:assert/strict"
import { existsSync, readFileSync } from "node:fs"
import { join, resolve } from "node:path"

export const RECORDS = "docs/verification"
const ROOT = resolve(import.meta.dir, "../..")

/** The field `key` in the front matter of `page`, or "". */
export const fieldOf = (page: string, key: string) =>
  page.match(/^---\n([\s\S]*?)\n---\n/)?.[1]!.match(new RegExp(`^${key}: *(\\S+) *$`, "m"))?.[1] ?? ""
export const isNative = (page: string) => ["native", "shared"].includes(fieldOf(page, "scope"))
/** Another record took its place. It keeps what it said on its day, and is no authority for anything after it. */
export const isReplaced = (page: string) => fieldOf(page, "status") === "superseded"

/** Which of the records that keep a receipt `name` speaks for it now. `records` are their README.md files, by the folder. */
export function holderOf(name: string, records: ReadonlyMap<string, string>): string {
  const standing = [...records].filter(([, page]) => !isReplaced(page))
  for (const [folder, page] of standing)
    assert(isNative(page), `${folder} keeps ${name} and does not say that it is native: write \`scope: native\` in the front matter of its README.md`)
  const folders = standing.map(([folder]) => folder)
  assert(folders.length > 0, `no native record in force keeps ${name}`)
  assert(folders.length === 1, `${folders.join(" and ")} both keep ${name} as records in force: the one that was replaced says \`status: superseded\``)
  return folders[0]!
}

/** What speaks for the record `at`: its README.md, or itself where it is one Markdown file. */
const pageOf = (at: string) => {
  const file = join(ROOT, at.endsWith(".md") ? at : `${at}/README.md`)
  return existsSync(file) ? readFileSync(file, "utf8") : ""
}

/** The repository path of the receipt `name` that stands now. */
export function receiptOf(name: string): string {
  const kept = [...new Bun.Glob(`${RECORDS}/*/${name}`).scanSync({ cwd: ROOT })].toSorted().map((file) => file.replaceAll("\\", "/").slice(0, -name.length - 1))
  return `${holderOf(name, new Map(kept.map((folder) => [folder, pageOf(folder)])))}/${name}`
}

/** Whether the repository path `file` lies in a record that another one replaced. */
export function isOfReplaced(file: string): boolean {
  return file.startsWith(`${RECORDS}/`) && isReplaced(pageOf(file.split("/").slice(0, 3).join("/")))
}
