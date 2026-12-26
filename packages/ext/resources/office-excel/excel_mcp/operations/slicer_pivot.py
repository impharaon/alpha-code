# Adapted for Code Puppy, 2026-11-26, from excel-mcp-server 2.3.2 (MIT).
"""What a slicer or timeline does to the PivotTables it is connected to.

A slicer names the items of a field to show. Excel keeps them in the field's item list
(``h`` marks the hidden ones), which needs the field's items in the pivot cache. The figures in
the cells follow, so a PivotTable that hides items is made again, see `pivot_rebuild`.
"""
import datetime as dt
from dataclasses import dataclass
from openpyxl.pivot.cache import CacheDefinition, CacheField
from openpyxl.pivot.table import FieldItem, TableDefinition
from openpyxl.workbook import Workbook
from openpyxl.worksheet.worksheet import Worksheet
from excel_mcp.config import Limits
from excel_mcp.errors import InvalidArgumentError
from excel_mcp.operations.pivot_cache import cache_item, cache_value
from excel_mcp.operations.pivot_definition import date_filter
from excel_mcp.operations.pivot_fields import distinct, item_text, sort_key
from excel_mcp.operations.pivot_index import sheet_pivots
from excel_mcp.operations.pivot_options import DatePeriod
from excel_mcp.operations.pivot_rebuild import can_rebuild, field_labels, rebuild
from excel_mcp.operations.pivot_records import PivotRecords, SharedIndex
from excel_mcp.operations.pivot_source import Results, Value, read_source
from excel_mcp.operations.slicer_index import caches
from excel_mcp.operations.slicer_xml import with_pivot_items
from excel_mcp.package import state_of
from excel_mcp.package.lazy_records import LazyRecords
from excel_mcp.text import quoted
from excel_mcp.workspace import worksheets

@dataclass(frozen=True)
class Connected:
    """A PivotTable and the sheet it is on."""
    sheet: Worksheet
    pivot: TableDefinition

def source_field(cache: CacheDefinition, name: str) -> int:
    """The position among the cache's fields of a field a slicer can be for: a source column,
    or a group made from one such as 'Months (Date)'."""
    columns = [(p, f.name) for p, f in enumerate(cache.cacheFields) if f.formula is None]
    for position, column in columns:
        if column.strip().casefold() == name.strip().casefold():
            return position
    raise InvalidArgumentError(f'Field {name!r} not found. Fields: {quoted((column for _, column in columns))}.')

def values_of(cache: CacheDefinition, position: int) -> list[Value]:
    return field_labels(cache.cacheFields[position])

def ensure_items(cache: CacheDefinition, position: int) -> None:
    """Give the cache the field's items, as Excel does when a slicer needs them.

    The records are those read from the file (LazyRecords) or those a PivotTable made again just
    wrote (PivotRecords); the items come in the order the records first hold them, as a cache made
    with the field shared lists them."""
    field = cache.cacheFields[position]
    if field.sharedItems is None:
        return
    if field.sharedItems._fields or cache.records is None:
        return
    records = cache.records
    if isinstance(records, PivotRecords):
        shared = distinct([row[position] for row in records.rows])
        field.sharedItems._fields = [cache_item(value) for value in shared.values]
        records.rows = [(*row[:position], SharedIndex(index), *row[position + 1:]) for row, index in zip(records.rows, shared.index, strict=True)]
        return
    if not isinstance(records, LazyRecords):
        raise InvalidArgumentError(f'The pivot cache records of field {field.name!r} cannot be shared here.')
    inline = records.column(position)
    shared = distinct([cache_value(item) for item in inline])
    first_seen = {}
    for item, index in zip(inline, shared.index, strict=True):
        first_seen.setdefault(index, item)
    field.sharedItems._fields = [first_seen[i] for i in range(len(first_seen))]
    records.share(position, shared.index)

def item_order(cache: CacheDefinition, position: int) -> list[int]:
    """The field's items from the first to show to the last, as positions among its items.

    The items of a group keep their order."""
    values = values_of(cache, position)
    if _has_group_items(cache.cacheFields[position]):
        return list(range(len(values)))
    return distinct(values).order if values else []

def slicer_order(cache: CacheDefinition, position: int, descending: bool) -> list[int]:
    """The items in the order a slicer lists them: those outside a group's range come last, and
    number ranges and days are sorted as text."""
    order = item_order(cache, position)
    field = cache.cacheFields[position]
    if not _has_ends(field):
        return order[::-1] if descending else order
    inner, ends = (order[1:-1], [order[0], order[-1]])
    if field.fieldGroup.rangePr.groupBy in ('range', 'days'):
        labels = values_of(cache, position)
        inner.sort(key=lambda item: str(labels[item]))
    return [*inner[::-1], *ends[::-1]] if descending else [*inner, *ends]

def empty_items(cache: CacheDefinition, position: int) -> set[int]:
    """The items outside a group's range that no record falls in, as Excel marks them."""
    field = cache.cacheFields[position]
    if not _has_ends(field):
        return set()
    group = field.fieldGroup
    assert group is not None and group.rangePr is not None
    data = cache.cacheFields[group.base if group.base is not None else position].sharedItems
    ranges = group.rangePr
    if ranges.groupBy == 'range':
        lowest, highest, start, end = (data.minValue, data.maxValue, ranges.startNum, ranges.endNum)
    else:
        lowest, highest, start, end = (data.minDate, data.maxDate, ranges.startDate, ranges.endDate)
    empty = set()
    if lowest is not None and start is not None and (start <= lowest):
        empty.add(0)
    if highest is not None and end is not None and (end >= highest):
        empty.add(len(values_of(cache, position)) - 1)
    return empty

def _has_group_items(field: CacheField) -> bool:
    return field.fieldGroup is not None and field.fieldGroup.groupItems is not None

def _has_ends(field: CacheField) -> bool:
    """Whether the field groups by range, so its first and last items hold what lies outside."""
    return _has_group_items(field) and field.fieldGroup.rangePr is not None

def ensure_pivot_items(pivot: TableDefinition, position: int) -> None:
    field = pivot.pivotFields[position]
    if not field.items:
        order = item_order(pivot.cache, position)
        field.items = [FieldItem(x=x) for x in order] + [FieldItem(t='default')]

def shown_items(pivot: TableDefinition, position: int) -> list[int] | None:
    """The items of a field the PivotTable shows, or None when it has none listed."""
    items = pivot.pivotFields[position].items
    return [i.x for i in items if i.t != 'default' and (not i.h)] if items else None

def choose_items(cache: CacheDefinition, position: int, names: list[str]) -> set[int]:
    """The items (positions among the cache's) whose text is in ``names``."""
    texts = {item_text(value).casefold(): index for index, value in enumerate(values_of(cache, position))}
    missing = [name for name in names if name.strip().casefold() not in texts]
    if missing:
        values = values_of(cache, position)
        listed = [item_text(values[x]) for x in item_order(cache, position)][:20]
        raise InvalidArgumentError(f'Field {cache.cacheFields[position].name!r} has no item {missing[0]!r}. Items: {listed}.')
    return {texts[name.strip().casefold()] for name in names}

def prepare(group: list[Connected], position: int) -> None:
    """Make the items of a field, and of every field these PivotTables list, available."""
    cache = group[0].pivot.cache
    listed = {position}
    for connected in group:
        listed |= {p for p, f in enumerate(connected.pivot.pivotFields) if f.items}
    for field in sorted(listed):
        ensure_items(cache, field)
        for connected in group:
            ensure_pivot_items(connected.pivot, field)

def show_only(workbook: Workbook, group: list[Connected], position: int, chosen: set[int], limits: Limits, results: Results) -> bool:
    """Limit the field to the chosen items in every PivotTable of the group.

    Returns whether the figures in the cells were recalculated; see `_apply`."""
    prepare(group, position)
    changed = False
    for connected in group:
        for item in connected.pivot.pivotFields[position].items:
            if item.t != 'default':
                hide = item.x not in chosen
                changed |= bool(item.h) != hide
                item.h = True if hide else None
    return changed and _apply(workbook, group, lambda request: request, limits, results)

def limit_dates(workbook: Workbook, group: list[Connected], position: int, period: tuple[dt.datetime, dt.datetime] | None, limits: Limits, results: Results) -> bool:
    """Keep the records dated within the period in every PivotTable of the group.

    Returns whether the figures in the cells were recalculated; see `_apply`."""
    prepare(group, position)
    name = group[0].pivot.cache.cacheFields[position].name
    if not all((can_rebuild(c.pivot) for c in group)):
        _set_period(group, position, name, period)
        return _apply(workbook, group, lambda request: request, limits, results)

    def change(request):
        others = [p for p in request.periods if p.field != name]
        kept = [DatePeriod(name, *period)] if period else []
        return type(request)(**{**vars(request), 'periods': [*others, *kept]})
    return _apply(workbook, group, change, limits, results)

def _set_period(group: list[Connected], position: int, name: str, period: tuple[dt.datetime, dt.datetime] | None) -> None:
    """Put the date filter on PivotTables that cannot be made again, as Excel stores it."""
    for connected in group:
        pivot = connected.pivot
        pivot.filters = [f for f in pivot.filters if not (f.fld == position and f.type == 'dateBetween')]
        if period:
            number = max((f.id or 0 for f in pivot.filters), default=0) + 1
            pivot.filters.append(date_filter(position, DatePeriod(name, *period), number))

def cache_members(workbook: Workbook, cache_id: int) -> list[Connected]:
    """Every PivotTable of the workbook on the cache with ``cache_id``."""
    return [Connected(sheet, pivot) for sheet in worksheets(workbook) for pivot in sheet_pivots(sheet) if pivot.cacheId == cache_id]

def _apply(workbook, group, change, limits, results) -> bool:
    """Recalculate the cells of the PivotTables, or for PivotTables this server did not make,
    leave them and ask Excel to refresh when the file is opened. True when recalculated.

    Every PivotTable on the cache is made again, as they share one cache the file writes once;
    ``change`` applies to the group's PivotTables only."""
    everyone = cache_members(workbook, group[0].pivot.cacheId) or list(group)
    if not all((can_rebuild(c.pivot) for c in everyone)):
        group[0].pivot.cache.refreshOnLoad = True
        return False
    named = {(c.sheet.title, c.pivot.name) for c in group}
    rebuild_cache_group(workbook, everyone, change, limits, results, changed=named)
    group[:] = [c for c in everyone if (c.sheet.title, c.pivot.name) in named]
    return True

@dataclass(frozen=True)
class _Shown:
    """Which values of a field were shown (a slicer's selection), by value, as Excel compares them."""
    every: bool
    keys: frozenset
    texts: dict

def _shown(values: list[Value], items: list[tuple[int, bool]]) -> _Shown:
    on = [values[x] for x, shown in items if shown]
    return _Shown(len(on) == len(items), frozenset((sort_key(v) for v in on)), {sort_key(v): item_text(v) for v in on})

def _shows(shown: _Shown, present: set) -> tuple[set, list[str]]:
    """The values to show among ``present`` and the shown ones that are gone. A field that keeps
    none of its shown values shows none: the selection stays empty, it does not turn into all."""
    if shown.every:
        return (present, [])
    kept = shown.keys & present
    gone = [shown.texts[k] for k in shown.keys - present]
    return (kept, gone)

def rebuild_cache_group(workbook: Workbook, group: list[Connected], change, limits: Limits, results: Results, changed: set | None = None) -> list[tuple[str, str]]:
    """Make the PivotTables of one cache again, keeping what their fields and slicers show by
    value: the cache lists its items anew, in the order the source now gives them.

    What is shown is read once, the PivotTables are made once over one cache, and the items of
    every slicer of the cache and of its PivotTables' fields are set once, so slicers sharing
    the cache do not overwrite each other. Returns the (field, value) of shown values that the
    source no longer has; they are no longer shown. On failure nothing has been changed but
    the PivotTables' sheets, which the caller restores.

    ``change`` applies to the PivotTables named in ``changed`` as (sheet title, name), or to all.
    Items are matched by value (`sort_key`), so the number 1 and the text '1' stay apart."""
    state = state_of(workbook)
    tabs = {(state.sheet_ids.get(c.sheet), c.pivot.name) for c in group}
    cache = group[0].pivot.cache
    names = [f.name for f in cache.cacheFields]
    slicers = [(link, info, _shown(values_of(cache, names.index(info.field)), info.items)) for link, info in caches(workbook).values() if info.kind == 'pivot' and tabs & set(info.pivots)]
    fields = {info.field for _, info, _ in slicers}
    pivots = [{name: _shown(values_of(cache, names.index(name)), [(i.x, not i.h) for i in c.pivot.pivotFields[names.index(name)].items if i.t != 'default']) for name in fields if c.pivot.pivotFields[names.index(name)].items} for c in group]
    origin = cache.cacheSource.worksheetSource
    source = read_source(workbook[origin.sheet], origin.ref, limits.max_pivot_source_cells, results)
    present = {column.name.strip().casefold(): {sort_key(v) for v in column.values} for column in source.columns}
    texts = {column.name.strip().casefold(): {item_text(v).casefold() for v in column.values} for column in source.columns}

    def limited(field):
        name = field.field.strip().casefold()
        if name not in present:
            return field
        if field._show_keys is not None:
            if field._show_keys <= present[name]:
                return field
            copy = field.model_copy()
            copy._show_keys = field._show_keys & present[name]
            return copy
        items = [t for t in field.show_items if t.strip().casefold() in texts[name]]
        if items == field.show_items:
            return field
        copy = field.model_copy(update={'show_items': items})
        if not items:
            # None of the shown values is left: the field shows none, not all as no show_items does.
            copy._show_keys = frozenset()
        return copy

    def kept_for(connected: Connected):
        applies = changed is None or (connected.sheet.title, connected.pivot.name) in changed
        def kept(request):
            request = change(request) if applies else request
            return type(request)(**{**vars(request), 'fields': [limited(f) for f in request.fields], 'filtered': [limited(f) for f in request.filtered], 'keep_empty': True})
        return kept
    made = [rebuild(workbook, c.sheet, c.pivot, kept_for(c), limits, results) for c in group]
    shared = made[0].cache
    for pivot in made:
        pivot.cache = shared
    # Each PivotTable was made over its own new cache; they keep the first. Every field any of them
    # lists, and every slicer's field, needs its items in that one cache.
    used = sorted({p for pivot in made for p, f in enumerate(pivot.pivotFields) if f.axis is not None or f.items})
    for position in used:
        ensure_items(shared, position)
    positions = {name: [f.name for f in shared.cacheFields].index(name) for name in fields}
    for name, position in positions.items():
        ensure_items(shared, position)
        for pivot in made:
            ensure_pivot_items(pivot, position)
    keys = {name: [sort_key(v) for v in values_of(shared, position)] for name, position in positions.items()}
    gone: list[tuple[str, str]] = []
    for pivot, recorded in zip(made, pivots, strict=True):
        for name, shown in recorded.items():
            chosen, _ = _shows(shown, set(keys[name]))
            for item in pivot.pivotFields[positions[name]].items:
                if item.t != 'default':
                    item.h = None if keys[name][item.x] in chosen else True
    texts = []
    for link, info, shown in slicers:
        position = positions[info.field]
        chosen, lost = _shows(shown, set(keys[info.field]))
        gone += [(info.field, text) for text in lost if (info.field, text) not in gone]
        items = [(x, keys[info.field][x] in chosen) for x in slicer_order(shared, position, info.sort == 'descending')]
        texts.append((link, with_pivot_items(link.target.data.decode('utf-8'), items, empty_items(shared, position))))
    for connected in group:
        connected.pivot.cache = shared
    group[:] = [Connected(c.sheet, p) for c, p in zip(group, made, strict=True)]
    for link, text in texts:
        link.target.data = text.encode('utf-8')
    return gone

def _only_dates(field: CacheField) -> bool:
    """Whether the field holds dates and nothing else (blanks aside), as a timeline needs."""
    shared = field.sharedItems
    return shared is not None and bool(shared.containsDate) and (shared.containsNonDate is False) and (shared.minDate is not None) and (shared.maxDate is not None)

def data_dates(cache: CacheDefinition, position: int) -> tuple[dt.datetime, dt.datetime]:
    shared = cache.cacheFields[position].sharedItems
    if shared is None or not _only_dates(cache.cacheFields[position]):
        dates = [f.name for f in cache.cacheFields if _only_dates(f)]
        raise InvalidArgumentError(f"Field {cache.cacheFields[position].name!r} is not a date field, so it cannot have a timeline. Date fields: {(quoted(dates) if dates else 'none')}.")
    assert shared.minDate is not None and shared.maxDate is not None
    return (shared.minDate, shared.maxDate)

def share_caches(workbook: Workbook) -> None:
    """Make PivotTables with the same cache id use one cache object, as the file has one cache.

    openpyxl reads a cache again for each sheet."""
    first: dict[int, CacheDefinition] = {}
    for sheet in worksheets(workbook):
        for pivot in sheet_pivots(sheet):
            pivot.cache = first.setdefault(pivot.cacheId, pivot.cache)
