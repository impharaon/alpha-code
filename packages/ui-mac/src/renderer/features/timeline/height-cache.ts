// 富块高度缓存(ADR-058 决定 4):按 (内容 hash, 布局键) 记下渲染后的高度。
// 消息被重新挂载(往上翻、回到会话、流式重绘)时,岛先按记下的高度占位再渲染,读者正在看的那一行不跳。
// 布局键由调用方给出,包含实际宽度、主题与字体等会改变尺寸的输入;缓存只存数字,不是第二份消息存储。

export type HeightKey = { contentHash: string; layoutKey: string }

export function createHeightCache() {
  const heights = new Map<string, number>()
  const key = (k: HeightKey) => `${k.contentHash}|${k.layoutKey}`
  return {
    get: (k: HeightKey) => heights.get(key(k)),
    /** 只记正数;0 高度说明还没布局(或元素不可见),不覆盖已知值。 */
    set(k: HeightKey, height: number) {
      if (Number.isFinite(height) && height > 0) heights.set(key(k), Math.round(height))
    },
    get size() {
      return heights.size
    },
  }
}

export type HeightCache = ReturnType<typeof createHeightCache>

/** 窗口内共享的一份:同一块在同一布局下,不管被哪条消息视图挂载,高度都一样。 */
export const richBlockHeights = createHeightCache()
