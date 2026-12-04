// Slice 2c(#1910,ADR-056 决定 2「terminal PTY host」):把 PTY 输出画成字符格的那一层(Ghostty WASM,services 层)。
//
// 承接冻结包 `components/terminal.tsx` 的仿真器粘合:共享一次 WASM 加载;每个 PTY 一个宿主元素 + 一个 Terminal;
// FitAddon 跟随元素尺寸(ResizeObserver、窗口 resize、字体就绪),尺寸变化 100ms 合并后回调;复制/粘贴、
// 按下即聚焦、⌘/Ctrl/Shift+点击打开链接、Ctrl+Shift+C 复制、切换终端的快捷键交还外层。
// 宿主元素可以在不同挂载点之间搬动(画布内容随元素走),所以页签切换与 `display: none` 隐藏都不用重放输出。
// 输出区恒深底(已批稿 SW §term;REQ-125 #576):调色板固定,镜像 `terminal-rail.css` 的 `--a-term-stage-*`。
import type { FitAddon, Ghostty, Terminal } from "ghostty-web"

/** 恒深底调色板。画布读不到 CSS 变量,只能内联字面量;与 `--a-term-stage-*` 同步。 */
export const TERMINAL_STAGE_PALETTE = {
  background: "#0a0b0d",
  foreground: "#d4d4d8",
  cursor: "#d4d4d8",
  selectionBackground: "#d4d4d840",
} as const

export const TERMINAL_FONT_FAMILY =
  '"JetBrainsMono Nerd Font Mono", ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, "Liberation Mono", "Courier New", monospace'

let shared: Promise<{ mod: typeof import("ghostty-web"); ghostty: Ghostty }> | undefined

function loadGhostty() {
  if (shared) return shared
  shared = import("ghostty-web")
    .then(async (mod) => ({ mod, ghostty: await mod.Ghostty.load() }))
    .catch((error) => {
      shared = undefined
      throw error
    })
  return shared
}

/** 合并写入:同一微任务内的多段输出拼成一次 `write`;`flush(done)` 在已入队的全部写完后回调。 */
export function terminalWriter(write: (data: string, done: () => void) => void, schedule: (run: () => void) => void = queueMicrotask) {
  let chunks: string[] = []
  let waits: (() => void)[] = []
  let scheduled = false
  let writing = false
  // 只在空闲时被调用(没排队、没在写、没剩块)。
  const settle = () => {
    for (const done of waits.splice(0)) done()
  }
  const run = () => {
    if (writing) return
    scheduled = false
    if (!chunks.length) return settle()
    const data = chunks.join("")
    chunks = []
    writing = true
    write(data, () => {
      writing = false
      if (chunks.length && !scheduled) {
        scheduled = true
        schedule(run)
        return
      }
      settle()
    })
  }
  return {
    push(data: string) {
      if (!data) return
      chunks.push(data)
      if (scheduled || writing) return
      scheduled = true
      schedule(run)
    },
    flush(done: () => void) {
      waits.push(done)
      if (!scheduled && !writing && !chunks.length) return settle()
      run()
    },
  }
}

export type TerminalViewOptions = {
  /** 用户在终端里敲的字节(交给 PTY)。 */
  onInput(data: string): void
  /** 尺寸变化(已合并);首个尺寸立即回调。 */
  onSize(cols: number, rows: number): void
  openLink(url: string): void
  /** 这些按键交还外层(返回 true = 终端不处理)。 */
  passthrough(event: KeyboardEvent): boolean
}

export type TerminalView = {
  /** 可在挂载点之间搬动的宿主元素。 */
  element: HTMLDivElement
  ready: Promise<void>
  write(data: string): void
  focus(): void
  fit(): void
  dispose(): void
}

const hoveredLink = (term: Terminal) => {
  const link = (term as unknown as { currentHoveredLink?: { text?: unknown } }).currentHoveredLink
  return typeof link?.text === "string" ? link.text : undefined
}

export function createTerminalView(options: TerminalViewOptions): TerminalView {
  const element = document.createElement("div")
  element.dataset.component = "terminal"
  element.dir = "ltr"
  element.tabIndex = -1
  element.className = "a-term-output"
  const cleanups: (() => void)[] = []
  const queued: string[] = []
  let disposed = false
  let term: Terminal | undefined
  let fitAddon: FitAddon | undefined
  let output: ReturnType<typeof terminalWriter> | undefined
  let fitFrame: number | undefined
  let sizeTimer: ReturnType<typeof setTimeout> | undefined
  let last: { cols: number; rows: number } | undefined
  let pending: { cols: number; rows: number } | undefined

  const listen = <K extends keyof HTMLElementEventMap>(type: K, fn: (event: HTMLElementEventMap[K]) => void, capture = false) => {
    element.addEventListener(type, fn, capture)
    cleanups.push(() => element.removeEventListener(type, fn, capture))
  }

  const pushSize = (cols: number, rows: number) => {
    if (last?.cols === cols && last.rows === rows) {
      pending = undefined
      if (sizeTimer !== undefined) clearTimeout(sizeTimer)
      sizeTimer = undefined
      return
    }
    pending = { cols, rows }
    if (!last) {
      last = pending
      return options.onSize(cols, rows)
    }
    if (sizeTimer !== undefined) return
    sizeTimer = setTimeout(() => {
      sizeTimer = undefined
      const next = pending
      if (disposed || !next || (last?.cols === next.cols && last.rows === next.rows)) return
      last = next
      options.onSize(next.cols, next.rows)
    }, 100)
  }

  const fit = () => {
    if (disposed || !fitAddon || fitFrame !== undefined) return
    fitFrame = requestAnimationFrame(() => {
      fitFrame = undefined
      // 隐藏(display: none)时量不出尺寸,保持原样;再显示时 ResizeObserver 会再来一次。
      if (!disposed && fitAddon?.proposeDimensions()) fitAddon.fit()
    })
  }

  const focus = () => {
    term?.focus()
    term?.textarea?.focus()
  }

  const ready = loadGhostty().then(({ mod, ghostty }) => {
    if (disposed) return
    const t = new mod.Terminal({
      cursorBlink: true,
      cursorStyle: "bar",
      fontSize: 14,
      fontFamily: TERMINAL_FONT_FAMILY,
      allowTransparency: false,
      convertEol: false,
      theme: { ...TERMINAL_STAGE_PALETTE },
      scrollback: 10_000,
      ghostty,
    })
    term = t
    cleanups.push(() => t.dispose())
    output = terminalWriter((data, done) => t.write(data, done))
    t.attachCustomKeyEventHandler((event) => {
      if (event.ctrlKey && event.shiftKey && !event.metaKey && event.key.toLowerCase() === "c") {
        document.execCommand("copy")
        return true
      }
      return options.passthrough(event)
    })
    const addon = new mod.FitAddon()
    t.loadAddon(addon)
    fitAddon = addon
    t.open(element)
    listen(
      "copy",
      (event) => {
        const selection = t.getSelection()
        if (!selection || !event.clipboardData) return
        event.preventDefault()
        event.clipboardData.setData("text/plain", selection)
      },
      true,
    )
    listen(
      "paste",
      (event) => {
        const text = event.clipboardData?.getData("text/plain") ?? ""
        if (!text) return
        event.preventDefault()
        event.stopPropagation()
        t.paste(text)
      },
      true,
    )
    listen("pointerdown", focus)
    listen(
      "click",
      (event) => {
        if ((!event.shiftKey && !event.ctrlKey && !event.metaKey) || event.altKey || event.button !== 0) return
        const link = hoveredLink(t)
        if (!link) return
        event.preventDefault()
        event.stopImmediatePropagation()
        options.openLink(link)
      },
      true,
    )
    const onResize = t.onResize((size) => pushSize(size.cols, size.rows))
    const onData = t.onData((data) => options.onInput(data))
    cleanups.push(() => onResize.dispose(), () => onData.dispose())
    addon.observeResize()
    window.addEventListener("resize", fit)
    cleanups.push(() => window.removeEventListener("resize", fit))
    void document.fonts?.ready.then(fit)
    if (addon.proposeDimensions()) addon.fit()
    pushSize(t.cols, t.rows)
    for (const data of queued.splice(0)) output.push(data)
  })

  return {
    element,
    ready,
    write(data) {
      if (output) output.push(data)
      else queued.push(data)
    },
    focus,
    fit,
    dispose() {
      if (disposed) return
      disposed = true
      if (fitFrame !== undefined) cancelAnimationFrame(fitFrame)
      if (sizeTimer !== undefined) clearTimeout(sizeTimer)
      const finish = () => {
        for (const fn of cleanups.splice(0).reverse()) fn()
        element.remove()
      }
      if (output) output.flush(finish)
      else finish()
    },
  }
}
