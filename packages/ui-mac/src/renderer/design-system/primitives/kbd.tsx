// Kbd / ShortcutRecorder / DropZone。
import { createSignal, For, Show, type JSX } from "solid-js"
import { Icon } from "../icons"
import { comboFromEvent, findConflict, isMacPlatform, shortcutKeys } from "../shortcut"

const MAC = typeof navigator !== "undefined" && isMacPlatform(navigator.platform)

export function Kbd(props: { children: JSX.Element }) {
  return <kbd class="ui-kbd">{props.children}</kbd>
}

export function KbdCombo(props: { combo: string; mac?: boolean }) {
  return (
    <span class="ui-kbds" aria-label={props.combo}>
      <For each={shortcutKeys(props.combo, props.mac ?? MAC)}>{(key) => <Kbd>{key}</Kbd>}</For>
    </span>
  )
}

/**
 * 录制快捷键:点一下开始录,按下组合即提交,Esc 取消。与已有绑定冲突时提示冲突项、不提交,
 * 由用户换一个组合或 Esc 退出(冲突判断用调用方传入的绑定表)。
 */
export function ShortcutRecorder(props: {
  value: string | undefined
  label: string
  bindings?: ReadonlyArray<{ combo: string; label: string }>
  onChange: (combo: string | undefined) => void
  mac?: boolean
}) {
  const [recording, setRecording] = createSignal(false)
  const [conflict, setConflict] = createSignal<string>()
  const mac = () => props.mac ?? MAC
  const stop = () => {
    setRecording(false)
    setConflict(undefined)
  }
  const onKeyDown = (event: KeyboardEvent) => {
    if (!recording()) {
      if (event.key === "Enter" || event.key === " ") {
        event.preventDefault()
        setRecording(true)
      }
      return
    }
    event.preventDefault()
    if (event.key === "Escape") return stop()
    const combo = comboFromEvent(event, mac())
    if (!combo) return
    const clash = findConflict(combo, (props.bindings ?? []).filter((b) => b.combo !== props.value))
    if (clash) return setConflict(clash)
    props.onChange(combo)
    stop()
  }
  return (
    <span
      class={["ui-shortcut", recording() ? "is-recording" : "", conflict() ? "is-conflict" : ""].filter(Boolean).join(" ")}
      role="button"
      aria-pressed={recording()}
      tabIndex={0}
      aria-label={`${props.label}:${props.value ?? "未设置"}`}
      aria-live="polite"
      onClick={() => setRecording(true)}
      onKeyDown={onKeyDown}
      onBlur={stop}
    >
      <Show
        when={recording()}
        fallback={<Show when={props.value} fallback={<span class="faint">未设置</span>}>{(combo) => <KbdCombo combo={combo()} mac={mac()} />}</Show>}
      >
        <span class="rec">
          <span class="rec-dot" />
          {conflict() ? `已被「${conflict()}」使用` : "按下新的组合"}
        </span>
      </Show>
    </span>
  )
}

/** 拖放上传区:拖入高亮,放下即交给 onFiles;同时可点选文件。大小与类型由业务侧既有规则判断,这里不设上限。 */
export function DropZone(props: { onFiles: (files: File[]) => void; accept?: string; multiple?: boolean; title: string; hint?: string }) {
  const [over, setOver] = createSignal(false)
  let input: HTMLInputElement | undefined
  const take = (list: FileList | null | undefined) => {
    const files = list ? Array.from(list) : []
    if (files.length) props.onFiles(files)
  }
  return (
    <div
      class={["ui-dropzone", over() ? "is-over" : ""].filter(Boolean).join(" ")}
      role="button"
      tabIndex={0}
      aria-label={props.title}
      onDragOver={(event) => {
        event.preventDefault()
        setOver(true)
      }}
      onDragLeave={() => setOver(false)}
      onDrop={(event) => {
        event.preventDefault()
        setOver(false)
        take(event.dataTransfer?.files)
      }}
      onClick={() => input?.click()}
      onKeyDown={(event) => {
        if (event.key !== "Enter" && event.key !== " ") return
        event.preventDefault()
        input?.click()
      }}
    >
      <Icon name="upload" size={20} />
      <span>{props.title}</span>
      <Show when={props.hint}>
        <span class="ui-hint">{props.hint}</span>
      </Show>
      <input ref={input} type="file" hidden accept={props.accept} multiple={props.multiple} onChange={(event) => take(event.currentTarget.files)} />
    </div>
  )
}
