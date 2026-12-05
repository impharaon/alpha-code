// Icon / BrandIcon:lucide 线性图标(1.75 描边)与真实品牌标记。尺寸与描边写在 svg 自身属性上,
// 同时带尺寸类(s12/s14/s18/s20),在 .ui-root 里与样式表的尺寸规则一致;没有 label 时对读屏隐藏。
import { BRAND_PATHS, ICON_PATHS, type BrandName, type IconName } from "./icon-paths"
import { PROVIDER_MARKS, type ProviderMarkName } from "./provider-marks"

export type { BrandName, IconName, ProviderMarkName }
export type IconSize = 12 | 14 | 16 | 18 | 20

const STROKE: Record<IconSize, number> = { 12: 2.2, 14: 2, 16: 1.75, 18: 1.6, 20: 1.5 }

export function Icon(props: { name: IconName; size?: IconSize; class?: string; label?: string }) {
  const size = () => props.size ?? 16
  return (
    <svg
      class={["ic", size() === 16 ? "" : `s${size()}`, props.class].filter(Boolean).join(" ")}
      viewBox="0 0 24 24"
      width={size()}
      height={size()}
      fill="none"
      stroke="currentColor"
      stroke-width={STROKE[size()]}
      stroke-linecap="round"
      stroke-linejoin="round"
      role={props.label ? "img" : undefined}
      aria-label={props.label}
      aria-hidden={props.label ? undefined : "true"}
      innerHTML={ICON_PATHS[props.name]}
    />
  )
}

export function BrandIcon(props: { name: BrandName; size?: 14 | 16 | 20 | 24 | 32; class?: string; label?: string }) {
  const size = () => props.size ?? 20
  return (
    <svg
      class={["brand", size() === 20 ? "" : `s${size()}`, props.class].filter(Boolean).join(" ")}
      viewBox="0 0 24 24"
      width={size()}
      height={size()}
      role={props.label ? "img" : undefined}
      aria-label={props.label}
      aria-hidden={props.label ? undefined : "true"}
      innerHTML={BRAND_PATHS[props.name]}
    />
  )
}

/** 模型供应商的单色品牌图形(随 currentColor,尺寸由外层样式定);表外 id 用通用图形。装饰性,读屏不读。 */
export function ProviderMark(props: { id: string }) {
  const mark = () => PROVIDER_MARKS[(props.id in PROVIDER_MARKS ? props.id : "synthetic") as ProviderMarkName]
  return <svg data-provider-mark={props.id} viewBox={mark().viewBox} aria-hidden="true" innerHTML={mark().body} />
}
