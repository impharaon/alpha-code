// Reads the files of an application or of a part of it, as they lie on the disk.
import { readFileSync, readdirSync, readlinkSync } from "node:fs"
import { join, posix } from "node:path"
import { linkProblems, processors, type BundleFile } from "./candidate"

/** The files below `folder`, by path. What is a link is left out. */
export function filesBelow(folder: string): BundleFile[] {
  return [...new Bun.Glob("**/*").scanSync({ cwd: folder, dot: true, onlyFiles: true, followSymlinks: false })]
    .sort()
    .map((path) => ({ path, bytes: readFileSync(join(folder, path)) }))
}

/** The files of a bundle, by path, and the links from one of them to another. It holds nothing else: what a link leads to outside is in no digest. */
export function bundleFiles(bundle: string): BundleFile[] {
  const links: BundleFile[] = []
  const problems: string[] = []
  // Folder by folder: a list of everything below would go through a link to a folder too.
  const walk = (folder: string) => {
    for (const entry of readdirSync(join(bundle, folder), { withFileTypes: true })) {
      const path = posix.join(folder, entry.name)
      if (entry.isDirectory()) walk(path)
      else if (entry.isSymbolicLink()) {
        const link = readlinkSync(join(bundle, path))
        links.push({ path, bytes: Buffer.from(link), link })
      } else if (!entry.isFile()) problems.push(`${path}: is neither a file nor a link`)
    }
  }
  walk("")
  const files = [...filesBelow(bundle), ...links].sort((a, b) => (a.path < b.path ? -1 : 1))
  problems.push(...linkProblems(files))
  if (problems.length > 0) throw new Error(problems.sort().join("\n"))
  return files
}

/** The programs among `files`: everything macOS has to believe the signature of. */
export const programsOf = (files: readonly BundleFile[]) => files.filter((file) => file.link === undefined && processors(file.bytes).length > 0)
