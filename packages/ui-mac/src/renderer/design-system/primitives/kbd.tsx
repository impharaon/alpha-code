// Kbd / ShortcutRecorder / DropZone。
import { createSignal, For, Show, type JSX } from "solid-js"
import { Icon } from "../icons"
import { comboFromEvent, findConflict, heldModifiers, isMacPlatform, isUsableShortcutKey, shortcutKeys, shortcutMainKey } from "../shortcut"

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
 * #2000 UX-16:按住修饰键时先把它们显示出来(在听);按到不能用的键(输入法组合、死键)说一声;冲突提示在离开后仍留着,
 * 直到下一次录制或改成功 —— 以前一失焦就消失,看不到为什么没改成。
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
  const [held, setHeld] = createSignal("")
  const [unusable, setUnusable] = createSignal(false)
  const mac = () => props.mac ?? MAC
  const start = () => {
    setRecording(true)
    setConflict(undefined)
    setUnusable(false)
    setHeld("")
  }
  // 离开录制:冲突提示留着(下一次录制才清)。
  const stop = () => {
    setRecording(false)
    setUnusable(false)
    setHeld("")
  }
  const onKeyDown = (event: KeyboardEvent) => {
    if (!recording()) {
      if (event.key === "Enter" || event.key === " ") {
        event.preventDefault()
        start()
      }
      return
    }
    event.preventDefault()
    if (event.key === "Escape") return (setConflict(undefined), stop())
    const combo = comboFromEvent(event, mac())
    if (!combo) return setHeld(heldModifiers(event, mac()))
    setHeld("")
    if (!isUsableShortcutKey(shortcutMainKey(event))) return (setConflict(undefined), setUnusable(true))
    setUnusable(false)
    const clash = findConflict(combo, (props.bindings ?? []).filter((b) => b.combo !== props.value))
    if (clash) return setConflict(clash)
    setConflict(undefined)
    props.onChange(combo)
    stop()
  }
  const onKeyUp = (event: KeyboardEvent) => {
    if (recording()) setHeld(heldModifiers(event, mac()))
  }
  return (
    <span
      class={["ui-shortcut", recording() ? "is-recording" : "", conflict() || unusable() ? "is-conflict" : ""].filter(Boolean).join(" ")}
      role="button"
      aria-pressed={recording()}
      tabIndex={0}
      aria-label={`${props.label}:${props.value ?? "未设置"}`}
      aria-live="polite"
      onClick={() => !recording() && start()}
      onKeyDown={onKeyDown}
      onKeyUp={onKeyUp}
      onBlur={stop}
    >
      <Show
        when={recording()}
        fallback={
          <>
            <Show when={props.value} fallback={<span class="faint">未设置</span>}>{(combo) => <KbdCombo combo={combo()} mac={mac()} />}</Show>
            <Show when={conflict()}>{(name) => <span class="note" data-shortcut-notice>{`没改:已被「${name()}」使用`}</span>}</Show>
          </>
        }
      >
        <span class="rec">
          <span class="rec-dot" />
          <Show
            when={held()}
            fallback={unusable() ? "这个键不能用,换一个" : conflict() ? `已被「${conflict()}」使用` : "按下新的组合"}
          >
            {(combo) => (
              <>
                <KbdCombo combo={`${combo()}+…`} mac={mac()} />
              </>
            )}
          </Show>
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
