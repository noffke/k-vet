import { render, screen } from '@testing-library/react'
import { beforeAll, describe, expect, it } from 'vitest'
import { InvoiceStateBadge } from '@/components/RecordBadges'
import i18n from '@/lib/i18n'

beforeAll(async () => {
  await i18n.changeLanguage('de')
})

// Where a visit's invoice stands (2026-12-15): released and not out yet, or done.
describe('InvoiceStateBadge', () => {
  it('says nothing before the invoice is released', () => {
    const { container } = render(
      <>
        <InvoiceStateBadge status={undefined} stale={false} />
        <InvoiceStateBadge status={null} stale={false} />
        <InvoiceStateBadge status="created" stale={false} />
        <InvoiceStateBadge status="cancelled" stale={false} />
      </>,
    )
    expect(container).toBeEmptyDOMElement()
  })

  it('marks a released invoice that has not gone out yet, outlined', () => {
    render(<InvoiceStateBadge status="accepted" stale={false} />)
    const chip = screen.getByText('Freigegeben')
    expect(chip).toHaveAttribute('title', 'Rechnung freigegeben – noch nicht versendet')
    expect(chip).toHaveClass('border')
  })

  it('marks the visit done once the invoice went out, solid', () => {
    const { unmount } = render(<InvoiceStateBadge status="sent" stale={false} />)
    expect(screen.getByText('Erledigt')).toHaveClass('bg-sage-deep')
    unmount()
    render(<InvoiceStateBadge status="submitted" stale={false} />)
    expect(screen.getByText('Erledigt')).toHaveAttribute('title', 'Rechnung versendet')
  })

  it('leaves an out-of-date PDF to its own chip', () => {
    const { container } = render(<InvoiceStateBadge status="sent" stale />)
    expect(container).toBeEmptyDOMElement()
  })
})
