import { render, screen } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { describe, expect, it, vi } from 'vitest'
import { ApiError } from '@/api/fetcher'
import { RecordState } from '@/components/RecordState'
import '@/lib/i18n'

describe('RecordState', () => {
  const state = (error: unknown, isPending = false) => ({ isPending, error, refetch: vi.fn() })

  it('says a record is not there only when the server says so', () => {
    render(<RecordState query={state(new ApiError(404, 'not found', []))} />)
    expect(screen.getByText('Nicht gefunden.')).toBeInTheDocument()
    expect(screen.queryByRole('button')).toBeNull()
  })

  it('offers another try when it could not be loaded', async () => {
    const query = state(new TypeError('Failed to fetch'))
    render(<RecordState query={query} />)
    expect(screen.queryByText('Nicht gefunden.')).toBeNull()
    await userEvent.click(screen.getByRole('button', { name: 'Erneut versuchen' }))
    expect(query.refetch).toHaveBeenCalledOnce()
  })
})
