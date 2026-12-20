import { Trash2 } from 'lucide-react'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { toast } from 'sonner'
import { useDeleteAttachment } from '@/api/generated/endpoints'
import { ConfirmDialog } from '@/components/ConfirmDialog'
import { Button } from '@/components/ui/button'

interface FileDeleteButtonProps {
  attachmentId: number
  /** The file's name, said on the button and in the question. */
  name: string
  /** It is to go with an invoice mail still waiting — the question says it then goes without. */
  waitingWithMail?: boolean | undefined
  /** Refreshes what listed the file. */
  onDeleted: () => Promise<unknown>
}

/**
 * Deletes a file attached to an animal or a visit (2026-12-20) — a scan uploaded twice, a lab
 * result on the wrong animal. It cannot be undone, so it asks first, naming the file.
 */
export function FileDeleteButton({
  attachmentId,
  name,
  waitingWithMail,
  onDeleted,
}: FileDeleteButtonProps) {
  const { t } = useTranslation()
  const [asking, setAsking] = useState(false)
  const remove = useDeleteAttachment({
    mutation: {
      onSuccess: async () => {
        setAsking(false)
        await onDeleted()
      },
      onError: () => toast.error(t('error.generic')),
    },
  })

  return (
    <>
      <Button
        variant="ghost"
        size="icon"
        className="shrink-0"
        aria-label={t('patients.deleteFile', { name })}
        onClick={() => setAsking(true)}
      >
        <Trash2 className="size-4" />
      </Button>
      <ConfirmDialog
        open={asking}
        onOpenChange={setAsking}
        title={t('patients.deleteFileTitle')}
        confirmLabel={t('action.delete')}
        variant="danger"
        busy={remove.isPending}
        onConfirm={() => remove.mutate({ id: attachmentId })}
      >
        {t('patients.deleteFileConfirm', { name })}
        {waitingWithMail ? ` ${t('patients.deleteFileLeavesMail')}` : ''}
      </ConfirmDialog>
    </>
  )
}
