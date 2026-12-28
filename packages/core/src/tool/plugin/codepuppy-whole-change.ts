// A change that is given whole instead of compared (alpha-work#366; ADR-047, the row of tool/plugin/file-diff.ts).
//
// Comparing two texts costs about the square of the lines that differ, and the engine's only thread does nothing else
// meanwhile: no other chat goes on, nothing can be stopped, and the desktop hears nothing from the engine. Writing 1 MB
// with every line changed held it for 54 s, 5 MB for longer than anybody waited. The change itself is never refused.

import type { FileDiff } from "@opencode/schema/file-diff"

/**
 * How many lines a comparison may find taken away and added, together, before the change is given whole; a changed line
 * counts twice. A number of lines and not a time, so that the same change always has the same patch. The longest
 * comparison it lets through took 0.4 to 0.8 s on the packaged Node, with 40 processes waiting for the machine.
 */
export const MAX_COMPARED = 3_000

/** Every line of `before` taken away, every line of `after` added, in one hunk: as a comparison writes two texts that have nothing in common. */
export function wholeChange(
  file: string,
  before: string,
  after: string,
  status: typeof FileDiff.Info.Type.status,
): typeof FileDiff.Info.Type {
  const away = side("-", before)
  const added = side("+", after)
  return {
    file,
    patch: `Index: ${file}\n${"=".repeat(67)}\n--- ${file}\n+++ ${file}\n@@ -1,${away.count} +1,${added.count} @@\n${away.lines}${added.lines}`,
    status,
    additions: added.count,
    deletions: away.count,
  }
}

function side(sign: "-" | "+", text: string) {
  const ended = text.endsWith("\n")
  const body = ended ? text.slice(0, -1) : text
  let count = 1
  for (let index = body.indexOf("\n"); index !== -1; index = body.indexOf("\n", index + 1)) count++
  return { count, lines: `${sign}${body.replaceAll("\n", "\n" + sign)}\n${ended ? "" : "\\ No newline at end of file\n"}` }
}
