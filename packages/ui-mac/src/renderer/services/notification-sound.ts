// 回合完成、待批准、出错的提示音(#1911 3A;spec 能力保留表「通知(助手/审批/错误)」)。
//
// 音频随 ui-mac 自己打包(`renderer/assets/audio/*.aac`,自冻结 ui 包原样拷来,ADR-056:冻结包删掉后照样在)。
// 选哪一段由用户设置 `CodePuppySettings.sounds` 决定(id = 文件名去掉扩展名);全部 45 段都在,
// 用户以前选过的任何一段都还认得。认不出的 id 静默不响 —— 提示音只是附加,不能因为它弹错误。
const cache = new Map<string, Promise<string | undefined>>()
let files: Record<string, () => Promise<string>> | undefined

/** 惰性取文件表:`import.meta.glob` 只在 Vite 构建里存在,模块加载时不碰它。 */
function loaders(): Record<string, () => Promise<string>> {
  files ??= Object.fromEntries(
    Object.entries(import.meta.glob("../assets/audio/*.aac", { import: "default" }) as Record<string, () => Promise<string>>).map(([path, load]) => [
      path.split("/").at(-1)!.replace(/\.aac$/, ""),
      load,
    ]),
  )
  return files
}

/** 一段提示音的地址;不认识的 id 返回 undefined。 */
export function notificationSoundUrl(id: string | undefined): Promise<string | undefined> {
  if (!id) return Promise.resolve(undefined)
  const load = loaders()[id]
  if (!load) return Promise.resolve(undefined)
  let hit = cache.get(id)
  if (!hit) {
    hit = load().catch(() => undefined)
    cache.set(id, hit)
  }
  return hit
}

/** 播放一段提示音;浏览器拒绝自动播放等失败一律吞掉。 */
export async function playNotificationSound(id: string | undefined, play: (src: string) => Promise<unknown> = (src) => new Audio(src).play()): Promise<void> {
  const src = await notificationSoundUrl(id)
  if (!src) return
  try {
    await play(src)
  } catch {
    // 没有音频设备、自动播放被拦:不响就是了。
  }
}
