import { Camera } from 'lucide-react'
import { useCallback, useEffect, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { Button } from '@/components/ui/button'
import { Dialog } from '@/components/ui/dialog'
import { decodeImage, imageDataOf, imageOfFile } from '@/lib/barcodeImage'
import { cn } from '@/lib/utils'

type Phase = 'starting' | 'live' | 'noCamera' | 'reading' | 'noCode'

/** How often a frame of the live picture is read: often enough to feel immediate. */
const FRAME_MS = 200

interface CameraScanProps {
  open: boolean
  onOpenChange: (open: boolean) => void
  /** The code read, as the scanner would have typed it. */
  onRead: (text: string) => void
  /** Where the focus goes once the dialog closed — the scan field, for the next pack. */
  returnFocusTo?: (() => void) | undefined
}

/**
 * Reads a pack's code with the camera (2026-12-01): the codes printed white on black, which the
 * scanner does not find. A live picture of the laptop's or the phone's camera, read a few times a
 * second until a code turns up — the page is on https, so the browser allows it. "Foto
 * aufnehmen" takes the phone's own camera app instead, which focuses closest, and is what is
 * left where no camera opens. Everything is read here in the browser; no picture leaves it.
 */
export function CameraScan({ open, onOpenChange, onRead, returnFocusTo }: CameraScanProps) {
  const { t } = useTranslation()
  const [video, setVideo] = useState<HTMLVideoElement | null>(null)
  const photo = useRef<HTMLInputElement | null>(null)
  const [phase, setPhase] = useState<Phase>('starting')
  const [mirrored, setMirrored] = useState(false)
  // The latest callbacks, so a parent's re-render does not restart the camera.
  const handlers = useRef({ onOpenChange, onRead })
  handlers.current = { onOpenChange, onRead }
  const finished = useRef(false)

  // Stable: it reads only refs, so the camera below does not restart because of it.
  const found = useCallback((text: string) => {
    if (finished.current) return
    finished.current = true
    handlers.current.onRead(text)
    handlers.current.onOpenChange(false)
  }, [])

  useEffect(() => {
    if (!open || !video) return
    finished.current = false
    setPhase('starting')
    let stream: MediaStream | null = null
    let stopped = false
    let timer: number | undefined

    const start = async () => {
      try {
        stream = await navigator.mediaDevices.getUserMedia({
          video: { facingMode: 'environment', width: { ideal: 1920 }, height: { ideal: 1080 } },
          audio: false,
        })
      } catch {
        if (!stopped) setPhase('noCamera')
        return
      }
      if (stopped) {
        for (const track of stream.getTracks()) track.stop()
        return
      }
      const track = stream.getVideoTracks()[0]
      // A laptop's camera faces the vet: shown as a mirror it is aimed the way a hand expects.
      // What is read is the frame itself, never the mirror.
      setMirrored(track?.getSettings().facingMode !== 'environment')
      try {
        await track?.applyConstraints({
          advanced: [{ focusMode: 'continuous' } as MediaTrackConstraintSet],
        })
      } catch {
        // A camera without autofocus control reads all the same.
      }
      video.srcObject = stream
      await video.play().catch(() => undefined)
      if (stopped) return
      setPhase('live')

      const read = async () => {
        if (stopped || finished.current) return
        const pixels = video.readyState >= 2 ? imageDataOf(video) : null
        const text = pixels ? await decodeImage(pixels).catch(() => null) : null
        if (text && !stopped) {
          found(text)
          return
        }
        timer = window.setTimeout(() => void read(), FRAME_MS)
      }
      void read()
    }
    void start()

    return () => {
      stopped = true
      window.clearTimeout(timer)
      for (const track of stream?.getTracks() ?? []) track.stop()
      video.srcObject = null
    }
  }, [open, video, found])

  const readPhoto = async (file: File | undefined) => {
    if (!file) return
    setPhase('reading')
    try {
      const pixels = imageDataOf(await imageOfFile(file))
      const text = pixels ? await decodeImage(pixels) : null
      if (text) found(text)
      else setPhase('noCode')
    } catch {
      setPhase('noCode')
    }
  }

  const message: Record<Phase, string> = {
    starting: t('camera.starting'),
    live: t('camera.hint'),
    noCamera: t('camera.noCamera'),
    reading: t('camera.reading'),
    noCode: t('camera.noCode'),
  }

  return (
    <Dialog
      open={open}
      onOpenChange={onOpenChange}
      title={t('camera.title')}
      returnFocusTo={returnFocusTo}
      footer={
        <>
          <Button onClick={() => onOpenChange(false)}>{t('action.cancel')}</Button>
          <Button variant="primary" onClick={() => photo.current?.click()}>
            <Camera className="size-4" />
            {t('camera.photo')}
          </Button>
        </>
      }
    >
      <video
        ref={setVideo}
        playsInline
        muted
        className={cn(
          'aspect-video w-full rounded-card bg-ink object-cover',
          mirrored && '-scale-x-100',
          phase === 'noCamera' && 'hidden',
        )}
      />
      <p
        role={phase === 'noCamera' || phase === 'noCode' ? 'alert' : 'status'}
        className={cn(
          'mt-3 text-sm',
          phase === 'noCamera' || phase === 'noCode' ? 'text-danger' : 'text-ink-soft',
        )}
      >
        {message[phase]}
      </p>
      <input
        ref={photo}
        type="file"
        accept="image/*"
        capture="environment"
        aria-label={t('camera.photo')}
        className="sr-only"
        tabIndex={-1}
        onChange={(event) => {
          void readPhoto(event.target.files?.[0])
          event.target.value = ''
        }}
      />
    </Dialog>
  )
}
