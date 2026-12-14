// DataTable:可排序列、数字右对齐等宽、可选行展开、CSV 导出。行数大时由调用方分页或换 VirtualList。
import { createMemo, createSignal, For, Show, type JSX } from "solid-js"
import { Icon } from "../icons"
import { IconButton } from "../primitives/button"
import { csvFileContent, nextSort, sortRows, type Cell, type Row, type SortState } from "./table"

export type DataColumn<R extends Row> = {
  key: string
  label: string
  align?: "left" | "right" | "center"
  sortable?: boolean
  /** 自定义单元格;不给则显示原值。排序始终用原值。 */
  render?: (row: R) => JSX.Element
  /** 导出 CSV 时这一列写什么;不给写原值(原值是给机器排序的数,导出要给人看时用它)。 */
  csv?: (row: R) => Cell
  dim?: boolean
}

export function DataTable<R extends Row>(props: {
  label: string
  columns: ReadonlyArray<DataColumn<R>>
  rows: ReadonlyArray<R>
  rowKey: (row: R, index: number) => string
  rowClass?: (row: R) => string | undefined
  title?: JSX.Element
  actions?: JSX.Element
  /** 给出则表头出现「导出 CSV」,参数是导出文件内容(带 BOM)与建议文件名。 */
  onExportCsv?: (content: string, fileName: string) => void
  exportName?: string
  /** 给出则每行可展开,展开区显示返回内容。 */
  expand?: (row: R) => JSX.Element
  dense?: boolean
  footer?: JSX.Element
}) {
  const [sort, setSort] = createSignal<SortState>()
  const [expanded, setExpanded] = createSignal<ReadonlySet<string>>(new Set())
  const rows = createMemo(() => sortRows(props.rows, sort()))
  const toggle = (key: string) =>
    setExpanded((prev) => {
      const next = new Set(prev)
      if (next.has(key)) next.delete(key)
      else next.add(key)
      return next
    })
  const exportCsv = (handler: (content: string, fileName: string) => void) =>
    handler(csvFileContent(props.columns, rows()), `${props.exportName ?? props.label}.csv`)
  const ariaSort = (key: string) => (sort()?.key === key ? (sort()!.dir === "asc" ? "ascending" : "descending") : "none")
  const cellClass = (column: DataColumn<R>) => [column.align === "right" ? "n" : "", column.dim ? "dim" : ""].filter(Boolean).join(" ") || undefined

  return (
    <div class="ui-table-wrap">
      <Show when={props.title || props.actions || props.onExportCsv}>
        <div class="ui-table-bar">
          <span class="grow">{props.title}</span>
          <span class="acts">
            {props.actions}
            <Show when={props.onExportCsv}>{(handler) => <IconButton icon="download" label="导出 CSV" size="sm" onClick={() => exportCsv(handler())} />}</Show>
          </span>
        </div>
      </Show>
      <div class="ui-table-scroll">
        <table class={["ui-table", props.dense ? "dense" : ""].filter(Boolean).join(" ")} aria-label={props.label}>
          <thead>
            <tr>
              <Show when={props.expand}>
                <th class="row-act">
                  <span class="ui-sr">展开</span>
                </th>
              </Show>
              <For each={props.columns}>
                {(column) => (
                  <th
                    scope="col"
                    class={[column.align === "right" ? "n" : "", column.sortable ? "sort" : "", sort()?.key === column.key ? "is-sorted" : ""].filter(Boolean).join(" ") || undefined}
                    aria-sort={column.sortable ? ariaSort(column.key) : undefined}
                  >
                    <Show when={column.sortable} fallback={column.label}>
                      <button type="button" class="ui-th-btn" onClick={() => setSort((current) => nextSort(current, column.key))}>
                        {column.label}
                        <span class="si" aria-hidden="true">
                          <Icon name={sort()?.key === column.key ? (sort()!.dir === "asc" ? "chevron-up" : "chevron-down") : "chevrons-up-down"} size={12} />
                        </span>
                      </button>
                    </Show>
                  </th>
                )}
              </For>
            </tr>
          </thead>
          <tbody>
            <For each={rows()}>
              {(row, index) => {
                const key = () => props.rowKey(row, index())
                return (
                  <>
                    <tr class={props.rowClass?.(row)}>
                      <Show when={props.expand}>
                        <td class="row-act">
                          <IconButton
                            icon={expanded().has(key()) ? "chevron-down" : "chevron-right"}
                            label={expanded().has(key()) ? "收起" : "展开"}
                            size="xs"
                            aria-expanded={expanded().has(key())}
                            onClick={() => toggle(key())}
                          />
                        </td>
                      </Show>
                      <For each={props.columns}>{(column) => <td class={cellClass(column)}>{column.render ? column.render(row) : display(row[column.key])}</td>}</For>
                    </tr>
                    <Show when={props.expand && expanded().has(key())}>
                      <tr class="ui-table-detail">
                        <td colSpan={props.columns.length + 1}>{props.expand!(row)}</td>
                      </tr>
                    </Show>
                  </>
                )
              }}
            </For>
          </tbody>
        </table>
      </div>
      <Show when={props.footer}>
        <div class="ui-table-foot">{props.footer}</div>
      </Show>
    </div>
  )
}

function display(value: Cell): string {
  if (value === null || value === undefined) return ""
  if (typeof value === "boolean") return value ? "是" : "否"
  if (typeof value === "number") return value.toLocaleString("zh-CN")
  return value
}
