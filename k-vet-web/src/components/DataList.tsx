import {
  type ColumnDef,
  coreFeatures,
  createCoreRowModel,
  flexRender,
  type RowData,
  useTable,
} from '@tanstack/react-table'

import type { KeyboardEvent, MouseEvent, ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import { cn } from '@/lib/utils'

/**
 * v9 makes the table's capabilities explicit: only the features registered here exist on the
 * instance, and the set is part of the type. This list renders rows and a flat header — no
 * sorting, filtering, paging or selection — so the core set plus the row model is all of it.
 * Paging happens around it: `usePagedList` reads the rows page by page, and `LoadMore` under
 * the list asks for the next one.
 */
const TABLE_FEATURES = {
  ...coreFeatures,
  rowModels: { coreRowModel: createCoreRowModel() },
} as const
type TableFeatures = typeof TABLE_FEATURES

export interface DataListColumn<T> {
  id: string
  header: string
  cell: (row: T) => ReactNode
  /** Right-aligned, tabular figures — for money and quantities. */
  numeric?: boolean
  /** The identifying column; on phones it becomes the card's headline. */
  primary?: boolean
  /** Dropped from the phone layout to keep cards scannable. */
  desktopOnly?: boolean
  /**
   * Width for the desktop column, as a utility class (`w-2/3`). Each table otherwise sizes
   * its columns to its own content, so two lists on one page — Hersteller and Lieferanten —
   * end up with their columns in different places. Give both the same widths to line up.
   */
  width?: string
}

export interface DataListProps<T extends RowData> {
  data: T[]
  columns: DataListColumn<T>[]
  getRowId: (row: T) => string
  onRowClick?: ((row: T) => void) | undefined
  /** Rendered under the headline on phones and in a leading cell on desktop. */
  rowBadge?: ((row: T) => ReactNode) | undefined
  /**
   * Per-row buttons and links. They sit in a trailing column on desktop and in a footer
   * strip on phones — never inside the card button, which may not nest interactive
   * elements. Return `null` for a row without any: its card then has no footer strip.
   */
  rowActions?: ((row: T) => ReactNode) | undefined
  /**
   * A quieter second line under the row, spanning the full width — an address that would be
   * squeezed into a column otherwise. Return `null` to leave a row without one.
   */
  rowSubline?: ((row: T) => ReactNode) | undefined
  /**
   * Puts consecutive rows under a heading — the day of an appointment. Rows arrive already in
   * order; a heading is written wherever the key changes. A full-width row on desktop, a heading
   * between the cards on a phone.
   */
  groupBy?: ((row: T) => { key: string; label: ReactNode }) | undefined
  isLoading?: boolean | undefined
  error?: string | null | undefined
  emptyMessage?: string | undefined
  className?: string | undefined
}

/**
 * One list component for every screen: a real table on laptop and desktop, stacked cards
 * on a phone (Constitution III — both are first-class targets). The headless table keeps
 * a single column definition driving both layouts.
 */
export function DataList<T extends RowData>({
  data,
  columns,
  getRowId,
  onRowClick,
  rowBadge,
  rowActions,
  rowSubline,
  groupBy,
  isLoading,
  error,
  emptyMessage,
  className,
}: DataListProps<T>) {
  const { t } = useTranslation()

  const tableColumns: ColumnDef<TableFeatures, T, unknown>[] = columns.map((column) => ({
    id: column.id,
    header: column.header,
    cell: (context) => column.cell(context.row.original),
  }))

  const table = useTable({
    features: TABLE_FEATURES,
    data,
    columns: tableColumns,
    getRowId,
  })

  // The caller's spacing holds for these too: without it, an empty list sat right under the
  // search box, while the same page with rows had its gap (2026-12-01).
  if (isLoading) {
    return <p className={cn('px-1 py-6 text-sm text-ink-faint', className)}>{t('list.loading')}</p>
  }
  // With rows on screen a failure is about the next page, or a refresh: they stay, and it is
  // said under them.
  if (error && data.length === 0) {
    return (
      <p className={cn('px-1 py-6 text-sm text-danger', className)} role="alert">
        {error}
      </p>
    )
  }
  if (data.length === 0) {
    return (
      <p
        className={cn(
          'rounded-card border border-dashed border-line-strong px-4 py-8 text-center text-sm text-ink-faint',
          className,
        )}
      >
        {emptyMessage ?? t('list.empty')}
      </p>
    )
  }

  /** A click on a row action is about that action, not about opening the row. */
  const handleRowClick = (row: T) => (event: MouseEvent<HTMLTableRowElement>) => {
    const target = event.target
    if (target instanceof Element && target.closest('a, button, input, select, label')) return
    onRowClick?.(row)
  }

  /**
   * Enter on the focused row opens it. A card on a phone is a button and does that by itself; the
   * row stays a table row, or a screen reader would no longer read it as columns.
   */
  const handleRowKey = (row: T) => (event: KeyboardEvent<HTMLTableRowElement>) => {
    if (event.key !== 'Enter' || event.target !== event.currentTarget) return
    event.preventDefault()
    onRowClick?.(row)
  }

  /** The heading a row starts, if it is the first of its group. */
  const headingBefore = (index: number): ReactNode => {
    if (!groupBy) return null
    const row = data[index]
    if (row === undefined) return null
    const group = groupBy(row)
    const previous = index > 0 ? data[index - 1] : undefined
    if (previous !== undefined && groupBy(previous).key === group.key) return null
    return group.label
  }

  const primary = columns.find((column) => column.primary) ?? columns[0]
  const mobileColumns = columns.filter((column) => !column.desktopOnly && column.id !== primary?.id)

  return (
    <div className={className}>
      {/* Desktop: table */}
      <table className="hidden w-full border-separate border-spacing-0 sm:table">
        <thead>
          {table.getHeaderGroups().map((headerGroup) => (
            <tr key={headerGroup.id}>
              {headerGroup.headers.map((header, index) => {
                const column = columns[index]
                return (
                  <th
                    key={header.id}
                    scope="col"
                    className={cn(
                      'eyebrow border-b border-line bg-sunken px-3 py-2 text-left',
                      column?.numeric && 'text-right',
                      column?.width,
                    )}
                  >
                    {flexRender(header.column.columnDef.header, header.getContext())}
                  </th>
                )
              })}
              {rowActions ? (
                <th scope="col" className="border-b border-line bg-sunken px-3 py-2">
                  <span className="sr-only">{t('action.open')}</span>
                </th>
              ) : null}
            </tr>
          ))}
        </thead>
        {/*
          One `<tbody>` per row rather than one for the whole table: a sub-line needs its own
          `<tr>` to escape the columns, and grouping the two rows is what lets them share a
          hover state and carry the bottom rule under the entry as a whole. Several `<tbody>`
          elements in one table are valid HTML.
        */}
        {table.getRowModel().rows.map((row, index) => {
          const subline = rowSubline?.(row.original) ?? null
          const cellBorder = subline ? '' : 'border-b border-line'
          const heading = headingBefore(index)
          return (
            <tbody key={row.id} className="group">
              {heading ? (
                <tr>
                  <th
                    scope="colgroup"
                    colSpan={columns.length + (rowActions ? 1 : 0)}
                    className="border-b border-line bg-cream-soft px-3 pt-4 pb-1.5 text-left text-sm font-semibold text-ink"
                  >
                    {heading}
                  </th>
                </tr>
              ) : null}
              <tr
                onClick={onRowClick ? handleRowClick(row.original) : undefined}
                onKeyDown={onRowClick ? handleRowKey(row.original) : undefined}
                tabIndex={onRowClick ? 0 : undefined}
                className={cn(
                  'bg-surface',
                  onRowClick &&
                    'cursor-pointer outline-offset-[-2px] outline-rust group-hover:bg-cream-soft focus-visible:outline-2',
                )}
              >
                {row.getAllCells().map((cell, index) => {
                  const column = columns[index]
                  return (
                    <td
                      key={cell.id}
                      className={cn(
                        'px-3 pt-2 align-top',
                        subline ? 'pb-0.5' : 'pb-2',
                        cellBorder,
                        column?.numeric && 'numeric text-right',
                        column?.primary && 'font-medium',
                      )}
                    >
                      {flexRender(cell.column.columnDef.cell, cell.getContext())}
                      {column?.primary && rowBadge ? (
                        <span className="ml-2">{rowBadge(row.original)}</span>
                      ) : null}
                    </td>
                  )
                })}
                {rowActions ? (
                  <td
                    className={cn(
                      'px-3 pt-2 align-top text-right',
                      subline ? 'pb-0.5' : 'pb-2',
                      cellBorder,
                    )}
                  >
                    <span className="inline-flex flex-wrap justify-end gap-1">
                      {rowActions(row.original)}
                    </span>
                  </td>
                ) : null}
              </tr>
              {subline ? (
                <tr
                  onClick={onRowClick ? handleRowClick(row.original) : undefined}
                  className={cn(
                    'bg-surface',
                    onRowClick && 'cursor-pointer group-hover:bg-cream-soft',
                  )}
                >
                  <td
                    colSpan={columns.length + (rowActions ? 1 : 0)}
                    className="border-b border-line px-3 pb-2 text-xs text-ink-faint"
                  >
                    {subline}
                  </td>
                </tr>
              ) : null}
            </tbody>
          )
        })}
      </table>

      {/* Phone: cards */}
      <ul className="flex flex-col gap-2 sm:hidden">
        {data.map((row, index) => {
          const subline = rowSubline?.(row) ?? null
          // A row with nothing to offer gets no footer strip under its card.
          const actions = rowActions?.(row) ?? null
          const heading = headingBefore(index)
          return (
            <li key={getRowId(row)}>
              {heading ? (
                <h3 className="mt-3 mb-1.5 px-1 text-sm font-semibold text-ink">{heading}</h3>
              ) : null}
              <button
                type="button"
                onClick={onRowClick ? () => onRowClick(row) : undefined}
                disabled={!onRowClick}
                className={cn(
                  'w-full rounded-card border border-line bg-surface px-3 py-3 text-left',
                  onRowClick && 'active:bg-cream-soft',
                  actions && 'rounded-b-none border-b-0',
                )}
              >
                <span className="flex items-center justify-between gap-2">
                  <span className="font-medium text-ink">{primary?.cell(row)}</span>
                  {/* Badges wrap as whole pills, never inside one, beside a long name. */}
                  {rowBadge ? (
                    <span className="flex shrink-0 flex-wrap justify-end gap-1">
                      {rowBadge(row)}
                    </span>
                  ) : null}
                </span>
                <dl className="mt-1.5 grid grid-cols-[auto_1fr] gap-x-3 gap-y-0.5">
                  {mobileColumns.map((column) => (
                    <div key={column.id} className="col-span-2 flex justify-between gap-3">
                      <dt className="eyebrow self-center">{column.header}</dt>
                      <dd
                        className={cn(
                          'text-sm text-ink-soft',
                          column.numeric && 'numeric text-right',
                        )}
                      >
                        {column.cell(row)}
                      </dd>
                    </div>
                  ))}
                </dl>
                {subline ? (
                  <span className="mt-1.5 block text-xs text-ink-faint">{subline}</span>
                ) : null}
              </button>
              {actions ? (
                <div className="flex flex-wrap gap-1 rounded-b-card border border-line bg-surface px-3 py-2">
                  {actions}
                </div>
              ) : null}
            </li>
          )
        })}
      </ul>

      {error ? (
        <p className="px-1 pt-3 text-sm text-danger" role="alert">
          {error}
        </p>
      ) : null}
    </div>
  )
}
