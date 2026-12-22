import { RefreshCw } from 'lucide-react'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { Button } from '@/components/ui/button'
import { reloadSaved } from '@/lib/reload'

/**
 * In place of a page that could not be shown: its script did not load — no network, or a new
 * release has replaced it — or it broke. The navigation around it stays.
 */
export function PageError() {
  const { t } = useTranslation()
  const [reloading, setReloading] = useState(false)
  return (
    <div className="flex flex-col items-start gap-3 py-6" role="alert">
      <p className="text-sm text-danger">{t('error.page')}</p>
      <Button
        disabled={reloading}
        onClick={() => {
          setReloading(true)
          void reloadSaved()
        }}
      >
        <RefreshCw className="size-4" aria-hidden />
        {reloading ? t('update.saving') : t('update.reload')}
      </Button>
    </div>
  )
}
