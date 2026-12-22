import { render, screen } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { describe, expect, it, vi } from 'vitest'
import { DataList, type DataListColumn } from '@/components/DataList'

interface Row {
  id: number
  name: string
  amount: string
}

const rows: Row[] = [
  { id: 1, name: 'Bello', amount: '12.50' },
  { id: 2, name: 'Minka', amount: '3.00' },
]

const columns: DataListColumn<Row>[] = [
  { id: 'name', header: 'Name', cell: (row) => row.name, primary: true },
  { id: 'amount', header: 'Betrag', cell: (row) => row.amount, numeric: true },
]

describe('DataList', () => {
  it('renders a table for desktop and cards for phones from one column definition', () => {
    render(<DataList data={rows} columns={columns} getRowId={(row) => String(row.id)} />)

    // Desktop: a real table with column headers.
    expect(screen.getByRole('columnheader', { name: 'Name' })).toBeInTheDocument()
    expect(screen.getAllByRole('row')).toHaveLength(3)

    // Phone: the same rows as a list of cards (both layouts are rendered, CSS picks one).
    const cards = screen.getByRole('list')
    expect(cards).toBeInTheDocument()
    expect(screen.getAllByText('Bello')).toHaveLength(2)
  })

  it('puts a heading wherever the group changes, in both layouts', () => {
    const days = [
      { id: 1, name: 'Bello', amount: '1.00', day: 'Heute' },
      { id: 2, name: 'Minka', amount: '2.00', day: 'Heute' },
      { id: 3, name: 'Rex', amount: '3.00', day: 'Morgen' },
    ]
    render(
      <DataList
        data={days}
        columns={columns}
        getRowId={(row) => String(row.id)}
        groupBy={(row) => ({ key: row.day, label: row.day })}
      />,
    )
    // One heading per group and layout — not one per row.
    expect(screen.getAllByText('Heute')).toHaveLength(2)
    expect(screen.getAllByText('Morgen')).toHaveLength(2)
    expect(screen.getAllByRole('columnheader', { name: 'Heute' })).toHaveLength(1)
    expect(screen.getAllByRole('heading', { name: 'Morgen' })).toHaveLength(1)
  })

  it('keeps its spacing when it is empty or loading, as with rows', () => {
    const { rerender } = render(
      <DataList
        className="mt-4"
        data={[] as typeof rows}
        columns={columns}
        getRowId={(row) => String(row.id)}
        emptyMessage="Keine Termine"
      />,
    )
    expect(screen.getByText('Keine Termine')).toHaveClass('mt-4')
    rerender(
      <DataList
        className="mt-4"
        data={[] as typeof rows}
        columns={columns}
        getRowId={(row) => String(row.id)}
        isLoading
      />,
    )
    expect(screen.getByText(/lädt|Loading|Laden/i)).toHaveClass('mt-4')
  })

  it('calls back with the clicked row', async () => {
    const onRowClick = vi.fn()
    render(
      <DataList
        data={rows}
        columns={columns}
        getRowId={(row) => String(row.id)}
        onRowClick={onRowClick}
      />,
    )

    await userEvent.click(screen.getAllByText('Minka')[0] as HTMLElement)

    expect(onRowClick).toHaveBeenCalledWith(rows[1])
  })

  it('renders a sub-line under the row in both layouts', async () => {
    const onRowClick = vi.fn()
    render(
      <DataList
        data={rows}
        columns={columns}
        getRowId={(row) => String(row.id)}
        onRowClick={onRowClick}
        rowSubline={(row) => (row.id === 1 ? `Musterweg 5 · 12345 Musterstadt` : null)}
      />,
    )

    // Once in the table's own `<tr>`, once inside the phone card.
    expect(screen.getAllByText('Musterweg 5 · 12345 Musterstadt')).toHaveLength(2)
    // The sub-line spans every column rather than sitting inside one.
    const cell = screen.getAllByText('Musterweg 5 · 12345 Musterstadt')[0] as HTMLElement
    expect(cell.closest('td')).toHaveAttribute('colspan', '2')
    // Rows without one are unaffected.
    expect(screen.getAllByText('Minka')).toHaveLength(2)

    // Clicking the sub-line opens the row it belongs to, like the cells above it.
    await userEvent.click(cell)
    expect(onRowClick).toHaveBeenCalledWith(rows[0])
  })

  it('shows an empty state instead of an empty table', () => {
    render(
      <DataList
        data={[]}
        columns={columns}
        getRowId={(row) => String(row.id)}
        emptyMessage="Keine Einträge"
      />,
    )

    expect(screen.getByText('Keine Einträge')).toBeInTheDocument()
    expect(screen.queryByRole('table')).not.toBeInTheDocument()
  })

  it('reports a load error', () => {
    render(
      <DataList
        data={[]}
        columns={columns}
        getRowId={(row) => String(row.id)}
        error="Konnte nicht geladen werden"
      />,
    )

    expect(screen.getByRole('alert')).toHaveTextContent('Konnte nicht geladen werden')
  })

  it('opens a row with Enter, but not from a button inside it', async () => {
    const open = vi.fn()
    render(
      <DataList
        data={rows}
        columns={columns}
        getRowId={(row) => String(row.id)}
        onRowClick={open}
        rowActions={(row) => <button type="button">{`PDF ${row.name}`}</button>}
      />,
    )
    const row = screen.getAllByRole('row')[1] as HTMLElement
    row.focus()
    await userEvent.keyboard('{Enter}')
    expect(open).toHaveBeenCalledExactlyOnceWith(rows[0])

    await userEvent.tab()
    expect(screen.getAllByRole('button', { name: 'PDF Bello' })[0]).toHaveFocus()
    await userEvent.keyboard('{Enter}')
    expect(open).toHaveBeenCalledOnce()
  })

  it('keeps its rows when the next page fails', () => {
    render(
      <DataList data={rows} columns={columns} getRowId={(row) => String(row.id)} error="Fehler" />,
    )
    expect(screen.getAllByText('Bello')).toHaveLength(2)
    expect(screen.getByRole('alert')).toHaveTextContent('Fehler')
  })
})
