// The tests a TypeScript file registers, each with what it says: `test(…)`, `it(…)`, what hangs on them (`.each`, `.if`), what
// `testEffect(…)` gives, and the call of a function that registers one. A name that merely stands in a file, in a comment, a table or
// a message, is no test, and what one test says is nothing another one shows. A group (`describe`) stands for the tests in it.
import { existsSync, readFileSync } from "node:fs"
import { dirname, join } from "node:path"
import ts from "typescript"

export type RegisteredTest = { name: string; body: string }
/** What a name of the file stands for: the value of a constant, or a function. */
type Named = Map<string, ts.Expression | ts.FunctionDeclaration>

const TESTS = ["test", "it", "testEffect"]
const parse = (source: string, file: string) => ts.createSourceFile(file, source, ts.ScriptTarget.Latest, true)
const some = (node: ts.Node, wanted: (node: ts.Node) => boolean): boolean =>
  wanted(node) || !!ts.forEachChild(node, (child) => some(child, wanted))

/** The constants and functions of a file by their name, and those it takes from a file beside it, which is followed no further. */
function namesOf(tree: ts.SourceFile, follow = true): Named {
  const found: Named = new Map()
  const visit = (node: ts.Node) => {
    if (ts.isVariableDeclaration(node) && ts.isIdentifier(node.name) && node.initializer)
      found.set(node.name.text, node.initializer)
    if (ts.isFunctionDeclaration(node) && node.name) found.set(node.name.text, node)
    const names = follow && ts.isImportDeclaration(node) ? node.importClause?.namedBindings : undefined
    if (names && ts.isNamedImports(names)) {
      const from = (names.parent.parent.moduleSpecifier as ts.StringLiteral).text
      const path = `${join(dirname(tree.fileName), from).replace(/\.ts$/, "")}.ts`
      if (from.startsWith(".") && existsSync(path)) {
        const theirs = namesOf(parse(readFileSync(path, "utf8"), path), false)
        for (const { name, propertyName } of names.elements) {
          const given = theirs.get((propertyName ?? name).text)
          if (given) found.set(name.text, given)
        }
      }
    }
    ts.forEachChild(node, visit)
  }
  visit(tree)
  return found
}

/** What a call hangs on: `test` of `test.each(rows)`, `testEffect` of `const it = testEffect(layer)`; nothing when it is skipped. */
function root(callee: ts.Expression, names: Named, seen = new Set<string>()): string {
  if (ts.isPropertyAccessExpression(callee))
    return ["skip", "todo"].includes(callee.name.text) ? "" : root(callee.expression, names, seen)
  if (ts.isCallExpression(callee)) return root(callee.expression, names, seen)
  if (ts.isConditionalExpression(callee))
    return root(callee.whenTrue, names, seen) || root(callee.whenFalse, names, seen)
  if (!ts.isIdentifier(callee)) return "?"
  const given = names.get(callee.text)
  if (!given || seen.has(callee.text) || callee.text === "testEffect") return callee.text
  seen.add(callee.text)
  if (!ts.isFunctionLike(given)) {
    const from = root(given, names, seen)
    return from === "" || [...TESTS, "function"].includes(from) ? from : callee.text
  }
  const registers = (node: ts.Node) => ts.isCallExpression(node) && TESTS.includes(root(node.expression, names, seen))
  return !TESTS.includes(callee.text) && some(given, registers) ? "function" : callee.text
}

/**
 * Every test `source` registers and runs. `file` is where it is, for what it takes from beside it. A title made from a table stands for
 * the texts of its rows, one a function gives for the texts it was called with, and one put together from parts as it is written.
 */
export function registeredTests(source: string, file: string): RegisteredTest[] {
  const tree = parse(source, file)
  const names = namesOf(tree)
  /** The texts in `node`, and in the constants it names. */
  const texts = (node: ts.Node, follow = true): string[] => {
    if (ts.isStringLiteralLike(node)) return [node.text]
    if (!ts.isIdentifier(node)) return node.getChildren().flatMap((child) => texts(child, follow))
    const given = follow ? names.get(node.text) : undefined
    return given && !ts.isFunctionLike(given) ? texts(given, false) : []
  }
  /** The texts of the rows a title is made from: of the `.each` it hangs on, or of the loops around it. */
  const rows = (call: ts.CallExpression): string[] => {
    const tables: ts.Node[] = ts.isCallExpression(call.expression) ? [...call.expression.arguments] : []
    for (let around: ts.Node = call; around.parent; around = around.parent)
      if (ts.isForOfStatement(around.parent)) tables.push(around.parent.expression)
    return tables.flatMap((table) => texts(table))
  }

  const found: RegisteredTest[] = []
  const visit = (node: ts.Node): void => {
    const before = found.length
    ts.forEachChild(node, visit)
    if (!ts.isCallExpression(node)) return
    const by = root(node.expression, names)
    const [title, ...rest] = node.arguments
    if (
      !title ||
      !(by === "function" || (TESTS.includes(by) && rest.length) || (by === "describe" && found.length > before))
    )
      return
    const written = ts.isStringLiteralLike(title) ? title.text : title.getText(tree).replace(/^`|`$/g, "")
    const made = !ts.isStringLiteralLike(title) || /[%$]/.test(title.text)
    const called =
      by === "function" ? node.arguments.flatMap((part) => texts(part)) : [written, ...(made ? rows(node) : [])]
    const body = rest.map((part) => part.getText(tree)).join("\n")
    for (const name of new Set(called)) found.push({ name, body })
  }
  visit(tree)
  return found
}

/** `source` without its comments, every other character where it was. */
export function withoutScriptComments(source: string, file: string): string {
  const tree = parse(source, file)
  const parts: string[] = []
  let at = 0
  const visit = (node: ts.Node): void => {
    // The text of a page may look like a comment.
    if (ts.isJsxText(node)) return
    // What documents a node stands before its first word, like any other comment.
    const inside = node.getChildren(tree).filter((child) => !ts.isJSDoc(child))
    if (inside.length) return inside.forEach(visit)
    const from = node.getFullStart()
    for (const { pos, end } of [
      ...(ts.getTrailingCommentRanges(source, from) ?? []),
      ...(ts.getLeadingCommentRanges(source, from) ?? []),
    ]) {
      if (pos < at) continue
      parts.push(source.slice(at, pos), source.slice(pos, end).replace(/[^\n]/g, " "))
      at = end
    }
  }
  visit(tree)
  return parts.join("") + source.slice(at)
}

/** What the function `name` of `source` says. A program of the repository that runs as a whole says it there. */
export function functionBody(source: string, file: string, name: string): string {
  const given = namesOf(parse(source, file), false).get(name)
  return given && ts.isFunctionLike(given) ? given.getText() : ""
}
