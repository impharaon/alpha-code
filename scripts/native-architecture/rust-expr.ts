// Expression-level reading of Rust function bodies for G6 and G7: `let`, blocks, calls, methods, struct literals,
// closures, `match` and `if` become a small syntax tree. Operators, macros and loops are kept as opaque nodes over
// their operands. What it cannot read throws, and callers treat that as "not proven", never as "fine".
import { expandUseBindings, type RustToken, type UseBinding } from "./rules"

export type Expr = { offset: number } & (
  | { kind: "path"; segments: string[] }
  | { kind: "call"; callee: Expr; args: Expr[] }
  | { kind: "method"; receiver: Expr; name: string; args: Expr[] }
  | { kind: "field"; receiver: Expr; name: string }
  | { kind: "struct"; segments: string[]; fields: Array<{ name: string; value: Expr }>; base?: Expr }
  /** `types` are the token ranges of the written parameter types. */
  | { kind: "closure"; params: Pattern[]; body: Expr; types?: Array<[number, number] | undefined> }
  | { kind: "block"; statements: Statement[]; tail?: Expr }
  | { kind: "match"; scrutinee: Expr; arms: Array<{ pattern: Pattern; guard?: Expr; body: Expr }> }
  | { kind: "if"; condition: Expr; then: Expr; otherwise?: Expr }
  /** `let P = value` inside a condition, or `matches!(value, P)`. */
  | { kind: "test"; pattern: Pattern; value: Expr }
  /** `pattern` is what a `for` binds. */
  | { kind: "loop"; parts: Expr[]; body: Expr; pattern?: Pattern }
  | { kind: "tuple"; items: Expr[] }
  | { kind: "try"; value: Expr }
  | { kind: "lend"; value: Expr }
  | { kind: "return"; value?: Expr }
  | { kind: "assign"; target: Expr; value: Expr }
  | { kind: "array"; items: Expr[] }
  | { kind: "text"; value: string }
  /** `operators` stand between the parts, as written: precedence is not read. `inside` is the token range between the
   *  brackets of a macro, `digits` a number as written. */
  | { kind: "opaque"; parts: Expr[]; text: string; operators?: string[]; inside?: [number, number]; digits?: string }
)
export type Pattern =
  | { kind: "bind"; name: string; inner?: Pattern }
  | { kind: "path"; segments: string[] }
  | { kind: "literal"; text: string }
  | { kind: "variant"; segments: string[]; items: Pattern[] }
  | { kind: "struct"; segments: string[]; fields: Array<{ name: string; pattern: Pattern }> }
  | { kind: "tuple"; items: Pattern[] }
  | { kind: "or"; items: Pattern[] }
  | { kind: "any" }
export type Statement =
  /** `type` is the token range of the written type. */
  | { kind: "let"; pattern: Pattern; value?: Expr; otherwise?: Expr; type?: [number, number] }
  | { kind: "use"; bindings: UseBinding[] }
  | { kind: "expr"; value: Expr }

const ASSIGNS = new Set(["=", "+=", "-=", "*=", "/=", "%=", "^=", "&=", "|=", "<<=", ">>="])
const OPERATORS = [...ASSIGNS, "=>", "==", "!=", "<=", ">=", "&&", "||", "<<", ">>", "..=", "..", "+", "-", "*", "/", "%", "^", "&", "|", "<", ">"]
  .sort((a, b) => b.length - a.length)
const ITEM_WORDS = new Set(["fn", "struct", "enum", "trait", "impl", "mod", "macro_rules"])
const CLOSE: Record<string, string> = { "(": ")", "[": "]", "{": "}" }

export class RustReader {
  constructor(private readonly tokens: RustToken[], public idx: number, private readonly end: number) {}

  private peek(ahead = 0) {
    return this.idx + ahead < this.end ? this.tokens[this.idx + ahead] : undefined
  }
  private is(value: string, ahead = 0) {
    const tok = this.peek(ahead)
    return tok?.kind === "punct" && tok.value === value
  }
  private word(value?: string, ahead = 0) {
    const tok = this.peek(ahead)
    return tok?.kind === "ident" && (value === undefined || tok.value === value)
  }
  private get offset() {
    return this.peek()?.offset ?? this.tokens[this.end - 1]?.offset ?? 0
  }
  private eat(value: string) {
    if (!this.is(value)) return false
    this.idx += 1
    return true
  }
  private expect(value: string) {
    if (!this.eat(value)) this.fail("expected " + value)
  }
  private ident() {
    const tok = this.peek()
    if (tok?.kind !== "ident") return this.fail("expected a name")
    this.idx += 1
    return tok.value
  }
  private fail(why: string): never {
    throw new Error(why + " at " + (this.peek()?.value ?? "the end"))
  }
  /** Two single-character tokens written together, such as `=>` or `||`. */
  private pair(first: string, second: string) {
    return this.is(first) && this.is(second, 1) && this.peek(1)!.offset === this.peek()!.offset! + 1
  }
  private done() {
    return this.idx >= this.end
  }

  private closeOf(open: number) {
    const start = this.tokens[open]!.value
    let depth = 0
    for (let at = open; at < this.end; at += 1) {
      const tok = this.tokens[at]!
      if (tok.kind !== "punct") continue
      if (tok.value === start) depth += 1
      if (tok.value === CLOSE[start]) depth -= 1
      if (depth === 0) return at
    }
    return this.fail("unclosed " + start)
  }
  private attributes() {
    while (this.is("#") && this.is("[", 1)) this.idx = this.closeOf(this.idx + 1) + 1
  }
  /** Skips `<…>`; the `>` of `->` closes nothing. */
  private generics() {
    let depth = 0
    do {
      if (this.done()) this.fail("unclosed generics")
      if (this.is("(") || this.is("[") || this.is("{")) {
        this.idx = this.closeOf(this.idx) + 1
        continue
      }
      if (this.is("<")) depth += 1
      if (this.is(">") && !(this.tokens[this.idx - 1]?.value === "-")) depth -= 1
      this.idx += 1
    } while (depth > 0)
  }
  /** Skips a type, stopping where an expression or pattern goes on, and says which tokens it took. */
  private type(): [number, number] {
    const from = this.idx
    for (;;) {
      if (this.is("&") || this.is("*") || this.is("!") || this.is("+") || this.is("::")) this.idx += 1
      else if (this.is("(") || this.is("[")) this.idx = this.closeOf(this.idx) + 1
      else if (this.is("<")) this.generics()
      else if (this.pair("-", ">")) this.idx += 2
      else if (this.word() && !this.word("else")) this.idx += 1
      else return [from, this.idx]
    }
  }

  private pathSegments() {
    const segments: string[] = []
    // `<T as Trait>::name` and `<T>::name` read as the names after the bracket, over the type inside it.
    if (this.is("<")) {
      const from = this.idx + 1
      this.generics()
      for (let at = from; at < this.idx - 1 && this.tokens[at]!.value !== "as"; at += 1) {
        if (this.tokens[at]!.kind === "ident" && !["dyn", "mut"].includes(this.tokens[at]!.value)) segments.push(this.tokens[at]!.value)
      }
      this.expect("::")
    }
    this.eat("::")
    segments.push(this.ident())
    while (this.is("::")) {
      this.idx += 1
      if (this.is("<")) this.generics()
      else segments.push(this.ident())
    }
    return segments
  }

  pattern(): Pattern {
    this.eat("|")
    const items = [this.onePattern()]
    while (this.is("|")) {
      this.idx += 1
      items.push(this.onePattern())
    }
    return items.length === 1 ? items[0]! : { kind: "or", items }
  }
  private patterns(close: string) {
    const items: Pattern[] = []
    while (!this.eat(close)) {
      items.push(this.pattern())
      if (!this.is(close)) this.expect(",")
    }
    return items
  }
  /** One pattern, or a range from or to it: `0..KB`, `KB..=MB`, `..=KB`, `MB..`. */
  private onePattern(): Pattern {
    const first = this.pair(".", ".") ? undefined : this.boundPattern()
    if (!this.pair(".", ".")) return first!
    this.idx += 2
    const isClosed = this.is("=") && this.peek()!.offset === this.tokens[this.idx - 1]!.offset! + 1
    if (isClosed) this.idx += 1
    const isLast = this.done() || this.word("if") || ["=", "|", ",", ")", "]", "}"].some(next => this.is(next))
    if (!isLast) this.boundPattern()
    // `..` by itself stands for the rest of a tuple or a slice; a range takes some values and leaves others.
    return !first && isLast && !isClosed ? { kind: "any" } : { kind: "literal", text: "range" }
  }
  private boundPattern(): Pattern {
    while (this.is("&") || this.word("mut") || this.word("ref") || this.word("box")) this.idx += 1
    if (this.eat("(")) return { kind: "tuple", items: this.patterns(")") }
    if (this.eat("[")) return { kind: "tuple", items: this.patterns("]") }
    const tok = this.peek()
    if (!tok || this.pair(".", ".") || ["=", "|", ",", ")", "]"].some(next => this.is(next)) || this.word("if")) return { kind: "literal", text: "char" }
    if (tok.kind === "string") {
      this.idx += 1
      return { kind: "literal", text: JSON.stringify(tok.value) }
    }
    if (this.is("-") || /^\d/.test(tok.value)) {
      let text = ""
      while (this.peek() && !this.pair(".", ".") && !this.is(",") && !this.is(")") && !this.is("|") && !this.is("=") && !this.is("}") && !this.is("]") && !this.word("if")) {
        text += this.peek()!.value
        this.idx += 1
      }
      return { kind: "literal", text }
    }
    if (this.word("_")) {
      this.idx += 1
      return { kind: "any" }
    }
    if (this.word("true") || this.word("false")) return { kind: "literal", text: this.ident() }
    const segments = this.pathSegments()
    if (this.eat("(")) return { kind: "variant", segments, items: this.patterns(")") }
    if (this.eat("{")) {
      const fields: Array<{ name: string; pattern: Pattern }> = []
      while (!this.eat("}")) {
        this.attributes()
        if (this.is(".") && this.is(".", 1)) {
          this.idx += 2
          continue
        }
        while (this.word("ref") || this.word("mut")) this.idx += 1
        const name = this.ident()
        fields.push({ name, pattern: this.eat(":") ? this.pattern() : { kind: "bind", name } })
        if (!this.is("}")) this.expect(",")
      }
      return { kind: "struct", segments, fields }
    }
    if (this.eat("@")) return { kind: "bind", name: segments[0]!, inner: this.onePattern() }
    // A lone lower-case name binds; anything else names a constant or a variant.
    if (segments.length === 1 && /^[a-z_]/.test(segments[0]!)) return { kind: "bind", name: segments[0]! }
    return { kind: "path", segments }
  }

  /** The body between the braces of a function: the reader starts behind `{` and ends before `}`. */
  body(): Expr {
    const offset = this.offset
    const statements: Statement[] = []
    let tail: Expr | undefined
    while (!this.done() && !this.is("}")) {
      this.attributes()
      if (this.eat(";")) continue
      if (tail) {
        statements.push({ kind: "expr", value: tail })
        tail = undefined
      }
      if (this.word("let")) {
        this.idx += 1
        const pattern = this.pattern()
        const type = this.eat(":") ? this.type() : undefined
        const value = this.eat("=") ? this.expr() : undefined
        const otherwise = value && this.word("else") ? (this.idx += 1, this.block()) : undefined
        this.expect(";")
        statements.push({ kind: "let", pattern, value, otherwise, type })
        continue
      }
      if (this.word("use")) {
        const from = this.idx
        while (!this.is(";")) this.idx += 1
        this.idx += 1
        statements.push({ kind: "use", bindings: expandUseBindings(this.tokens.slice(from, this.idx), "a function") })
        continue
      }
      if (this.word("static") || (this.word("const") && !this.is("{", 1) && !this.word("fn", 1))) {
        // `[(&str, u8); 6]` has a `;` of its own.
        while (!this.is(";")) this.idx = ["{", "[", "("].some(open => this.is(open)) ? this.closeOf(this.idx) + 1 : this.idx + 1
        continue
      }
      const word = this.word("const") ? this.peek(1)?.value : this.peek()?.value
      if (this.word() && ITEM_WORDS.has(word ?? "")) {
        while (!this.is("{") && !this.is(";")) this.idx += 1
        this.idx = this.is("{") ? this.closeOf(this.idx) + 1 : this.idx + 1
        continue
      }
      const from = this.idx
      const value = this.statementExpr()
      if (this.idx === from) this.fail("unread statement")
      if (this.eat(";")) statements.push({ kind: "expr", value })
      else tail = value
    }
    return { kind: "block", offset, statements, tail }
  }
  private block(): Expr {
    this.expect("{")
    const body = this.body()
    this.expect("}")
    return body
  }
  /** A block-like expression ends its statement without `;`, unless a method or `?` continues it. */
  private statementExpr(): Expr {
    if (this.is("{") || this.word("if") || this.word("match") || this.word("for") || this.word("while") || this.word("loop")) {
      const value = this.primary(false)
      return this.is(".") || this.is("?") ? this.binary(this.postfix(value, false), false) : value
    }
    return this.expr()
  }

  expr(noStruct = false): Expr {
    return this.binary(this.unary(noStruct), noStruct)
  }
  /** The operator written here, longest first; its characters stand next to each other. */
  private operator() {
    const at = this.peek()?.offset ?? 0
    return OPERATORS.find(text => [...text].every((ch, step) => this.is(ch, step) && this.peek(step)!.offset === at + step))
  }
  private binary(first: Expr, noStruct: boolean): Expr {
    const parts = [first]
    const operators: string[] = []
    let text = ""
    for (;;) {
      if (this.word("as")) {
        this.idx += 1
        this.type()
        continue
      }
      const operator = this.operator()
      if (!operator || operator === "=>") break
      this.idx += operator.length
      if (ASSIGNS.has(operator)) {
        const value = this.expr(noStruct)
        // `a += b` leaves something unread in the target; a plain `=` replaces it.
        const written: Expr = operator === "=" ? value : { kind: "opaque", offset: first.offset, parts: [value], text: operator }
        return { kind: "assign", offset: first.offset, target: first, value: written }
      }
      text = operator
      operators.push(operator)
      if (operator.startsWith("..") && (this.done() || [")", "]", "}", ",", ";"].some(end => this.is(end)) || (noStruct && this.is("{")))) break
      parts.push(this.unary(noStruct))
    }
    return text ? { kind: "opaque", offset: first.offset, parts, text, operators } : first
  }
  private unary(noStruct: boolean): Expr {
    const offset = this.offset
    if (this.word("let")) {
      this.idx += 1
      const pattern = this.pattern()
      this.expect("=")
      return { kind: "test", offset, pattern, value: this.unary(noStruct) }
    }
    if (this.is("&")) {
      while (this.eat("&")) {}
      if (this.word("mut")) {
        this.idx += 1
        return { kind: "lend", offset, value: this.unary(noStruct) }
      }
      return this.unary(noStruct)
    }
    if (this.eat("*")) return this.unary(noStruct)
    if (this.is("!") || this.is("-")) {
      const text = this.peek()!.value
      this.idx += 1
      return { kind: "opaque", offset, parts: [this.unary(noStruct)], text }
    }
    return this.postfix(this.primary(noStruct), noStruct)
  }
  private args(close = ")"): Expr[] {
    const items: Expr[] = []
    while (!this.eat(close)) {
      this.attributes()
      items.push(this.expr())
      if (!this.is(close)) this.expect(",")
    }
    return items
  }
  /** Values up to the end, `name = value` read as the value: what `format!` and `vec!` take. */
  list(): Expr[] {
    const items: Expr[] = []
    while (!this.done()) {
      const value = this.expr()
      items.push(value.kind === "assign" ? value.value : value)
      if (!this.done() && !this.eat(",") && !this.eat(";")) this.fail("unread argument")
    }
    return items
  }
  private postfix(first: Expr, noStruct: boolean): Expr {
    let value = first
    for (;;) {
      const offset = this.offset
      if (this.eat("(")) value = { kind: "call", offset: value.offset, callee: value, args: this.args() }
      else if (this.eat("[")) value = { kind: "opaque", offset: value.offset, parts: [value, ...this.args("]")], text: "[]" }
      else if (this.eat("?")) value = { kind: "try", offset, value }
      else if (this.is(".") && !this.is(".", 1)) {
        this.idx += 1
        const at = this.offset
        // The lexer splits a tuple index into digits, one token each.
        if (/^\d/.test(this.peek()?.value ?? "")) {
          let name = ""
          while (this.peek()?.kind === "punct" && /^\d/.test(this.peek()!.value)) {
            name += this.peek()!.value
            this.idx += 1
          }
          value = { kind: "field", offset: at, receiver: value, name }
          continue
        }
        const name = this.ident()
        if (this.is("::")) {
          this.idx += 1
          this.generics()
        }
        value = this.eat("(") ? { kind: "method", offset: at, receiver: value, name, args: this.args() } : { kind: "field", offset: at, receiver: value, name }
      } else return value
    }
  }

  private closure(offset: number): Expr {
    const params: Pattern[] = []
    const types: Array<[number, number] | undefined> = []
    this.expect("|")
    while (!this.eat("|")) {
      params.push(this.onePattern())
      types.push(this.eat(":") ? this.type() : undefined)
      if (!this.is("|")) this.expect(",")
    }
    if (this.pair("-", ">")) {
      this.idx += 2
      this.type()
      return { kind: "closure", offset, params, types, body: this.block() }
    }
    return { kind: "closure", offset, params, types, body: this.expr() }
  }

  private primary(noStruct: boolean): Expr {
    const offset = this.offset
    const tok = this.peek()
    if (!tok) return this.fail("expected an expression")
    if (tok.kind === "string") {
      this.idx += 1
      return { kind: "text", offset, value: tok.value }
    }
    if (tok.kind === "punct") {
      if (/^\d/.test(tok.value)) {
        // A number literal: digits, then a suffix or hex digits the lexer read as a name.
        const from = this.idx
        while (this.peek() && /^\d/.test(this.peek()!.value)) this.idx += 1
        const last = this.tokens[this.idx - 1]!
        if (this.word() && this.peek()!.offset === last.offset! + 1 && !this.word("as")) this.idx += 1
        if (this.is(".") && /^\d/.test(this.peek(1)?.value ?? "")) {
          this.idx += 1
          while (this.peek() && /^\d/.test(this.peek()!.value)) this.idx += 1
        }
        return { kind: "opaque", offset, parts: [], text: "number", digits: this.tokens.slice(from, this.idx).map(tok => tok.value).join("") }
      }
      if (this.eat("(")) {
        const items: Expr[] = []
        let tuple = this.is(")")
        while (!this.eat(")")) {
          const from = this.idx
          items.push(this.expr())
          if (this.eat(",")) tuple = true
          else if (this.idx === from) this.fail("unread item")
        }
        return tuple ? { kind: "tuple", offset, items } : items[0]!
      }
      if (this.is("[")) {
        const close = this.closeOf(this.idx)
        this.idx += 1
        const items: Expr[] = []
        while (this.idx < close) {
          const from = this.idx
          items.push(this.expr())
          if (!this.eat(",") && !this.eat(";") && this.idx === from) this.fail("unread item")
        }
        this.expect("]")
        return { kind: "array", offset, items }
      }
      if (this.is("{")) return this.block()
      if (this.is("|")) return this.closure(offset)
      if (this.is(".") && this.is(".", 1)) {
        this.idx += 2
        this.eat("=")
        if (this.done() || this.is(")") || this.is("]") || this.is("}") || this.is(",")) return { kind: "opaque", offset, parts: [], text: ".." }
        return { kind: "opaque", offset, parts: [this.unary(noStruct)], text: ".." }
      }
      // The lexer leaves character literals out: where a value must stand and none does, there was one.
      if ([")", "]", "}", ",", ";", "=", "."].some(next => this.is(next))) return { kind: "opaque", offset, parts: [], text: "char" }
      if (!this.is("<") && !this.is("::")) return this.fail("expected an expression")
    }
    if (this.word("move")) {
      this.idx += 1
      return this.closure(offset)
    }
    if ((this.word("unsafe") || this.word("const")) && this.is("{", 1)) {
      this.idx += 1
      return this.block()
    }
    if (this.word("return") || this.word("break")) {
      const isReturn = this.word("return")
      this.idx += 1
      const ends = this.done() || this.is(";") || this.is("}") || this.is(",") || this.is(")")
      const value = ends ? undefined : this.expr(noStruct)
      return isReturn ? { kind: "return", offset, value } : { kind: "opaque", offset, parts: value ? [value] : [], text: "break" }
    }
    if (this.word("continue")) {
      this.idx += 1
      return { kind: "opaque", offset, parts: [], text: "continue" }
    }
    if (this.word("if")) return this.ifExpr(offset)
    if (this.word("match")) {
      this.idx += 1
      const scrutinee = this.expr(true)
      this.expect("{")
      const arms: Array<{ pattern: Pattern; guard?: Expr; body: Expr }> = []
      while (!this.eat("}")) {
        this.attributes()
        const pattern = this.pattern()
        const guard = this.word("if") ? (this.idx += 1, this.expr()) : undefined
        if (!this.pair("=", ">")) this.fail("expected =>")
        this.idx += 2
        arms.push({ pattern, guard, body: this.is("{") ? this.statementExpr() : this.expr() })
        if (!this.is("}")) this.eat(",")
      }
      return { kind: "match", offset, scrutinee, arms }
    }
    if (this.word("loop")) {
      this.idx += 1
      return { kind: "loop", offset, parts: [], body: this.block() }
    }
    if (this.word("while") || this.word("for")) {
      const loops = this.word("while")
      this.idx += 1
      const pattern = loops ? undefined : this.pattern()
      if (!loops && this.ident() !== "in") this.fail("expected in")
      const over = this.expr(true)
      return { kind: "loop", offset, parts: [over], body: this.block(), pattern }
    }
    const segments = this.pathSegments()
    if (this.is("!") && (this.is("(", 1) || this.is("[", 1) || this.is("{", 1))) {
      const close = this.closeOf(this.idx + 1)
      if (segments.join("::") === "matches") {
        this.idx += 2
        const value = this.expr()
        this.expect(",")
        const pattern = this.pattern()
        const guarded = this.word("if")
        this.idx = close + 1
        // A guard is not weighed: the answer then stays open.
        return guarded ? { kind: "opaque", offset, parts: [value], text: "matches!" } : { kind: "test", offset, pattern, value }
      }
      const inside: [number, number] = [this.idx + 2, close]
      this.idx = close + 1
      return { kind: "opaque", offset, parts: [], text: segments.join("::") + "!", inside }
    }
    if (this.is("{") && !noStruct && /^(?:Self|[A-Z])/.test(segments.at(-1)!)) {
      this.idx += 1
      const fields: Array<{ name: string; value: Expr }> = []
      let base: Expr | undefined
      while (!this.eat("}")) {
        this.attributes()
        if (this.is(".") && this.is(".", 1)) {
          this.idx += 2
          base = this.expr()
          continue
        }
        const at = this.offset
        const name = this.ident()
        fields.push({ name, value: this.eat(":") ? this.expr() : { kind: "path", offset: at, segments: [name] } })
        if (!this.is("}")) this.expect(",")
      }
      return { kind: "struct", offset, segments, fields, base }
    }
    return { kind: "path", offset, segments }
  }
  private ifExpr(offset: number): Expr {
    this.idx += 1
    const condition = this.expr(true)
    const then = this.block()
    if (!this.word("else")) return { kind: "if", offset, condition, then }
    this.idx += 1
    const otherwise = this.word("if") ? this.ifExpr(this.offset) : this.block()
    return { kind: "if", offset, condition, then, otherwise }
  }
}

/** Reads the body of a function whose braces are the tokens at `open` and `close`. */
export function readBody(tokens: RustToken[], open: number, close: number): Expr {
  const reader = new RustReader(tokens, open + 1, close)
  const body = reader.body()
  if (reader.idx !== close) throw new Error("unread code at " + (tokens[reader.idx]?.value ?? "the end"))
  return body
}

/** Reads the value of a `const` or `static` whose tokens are `[from, to)`. */
export function readValue(tokens: RustToken[], from: number, to: number): Expr {
  const reader = new RustReader(tokens, from, to)
  const value = reader.expr()
  if (reader.idx !== to) throw new Error("unread code at " + (tokens[reader.idx]?.value ?? "the end"))
  return value
}

/** Reads the names a parameter list binds; the first is `self` for a method. */
export function readParams(tokens: RustToken[], open: number, close: number): string[] {
  const names: string[] = []
  let depth = 0
  let start = open + 1
  const take = (from: number, to: number) => {
    const part = tokens.slice(from, to)
    if (!part.length) return
    const colon = part.findIndex(tok => tok.kind === "punct" && tok.value === ":")
    const names_ = (colon === -1 ? part : part.slice(0, colon)).filter(tok => tok.kind === "ident" && tok.value !== "mut")
    names.push(names_.length === 1 ? names_[0]!.value : "_")
  }
  for (let at = open + 1; at < close; at += 1) {
    const tok = tokens[at]!
    if (tok.kind !== "punct") continue
    if (["(", "[", "{", "<"].includes(tok.value)) depth += 1
    else if ([")", "]", "}"].includes(tok.value) || (tok.value === ">" && tokens[at - 1]?.value !== "-")) depth -= 1
    else if (tok.value === "," && depth === 0) {
      take(start, at)
      start = at + 1
    }
  }
  take(start, close)
  return names
}

/** The values between the brackets of a macro, when it takes them as a function would. */
export function readArguments(tokens: RustToken[], [from, to]: [number, number]): Expr[] {
  const reader = new RustReader(tokens, from, to)
  return reader.list()
}
