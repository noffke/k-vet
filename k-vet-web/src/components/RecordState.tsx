import { useTranslation } from 'react-i18next'
import { ApiError } from '@/api/fetcher'
import { Button } from '@/components/ui/button'
import { cn } from '@/lib/utils'

/**
 * What a page shows instead of a record it does not have: still loading, no such record, or not
 * loaded — which is no reason to believe it is gone, so it can be tried again.
 */
export function RecordState({
  query,
  className,
}: {
  query: { isPending: boolean; error: unknown; refetch: () => unknown }
  className?: string
}) {
  const { t } = useTranslation()
  if (query.isPending) {
    return <p className={cn('text-sm text-ink-faint', className)}>{t('list.loading')}</p>
  }
  if (query.error instanceof ApiError && query.error.status === 404) {
    return <p className={cn('text-sm text-danger', className)}>{t('error.notFound')}</p>
  }
  return (
    <div className={cn('flex flex-col items-start gap-3', className)} role="alert">
      <p className="text-sm text-danger">{t('list.error')}</p>
      <Button onClick={() => void query.refetch()}>{t('save.retry')}</Button>
    </div>
  )
}
