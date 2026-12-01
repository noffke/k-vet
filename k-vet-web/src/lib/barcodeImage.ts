// The decoder's WebAssembly, emitted into the build and served by the Pi itself: zxing-wasm would
// otherwise fetch it from a CDN, and nothing in k-vet asks the internet for what it needs to run.
import wasmUrl from 'zxing-wasm/reader/zxing_reader.wasm?url'

type Reader = typeof import('zxing-wasm/reader')

let reader: Promise<Reader> | null = null

/** The decoder, loaded the first time a code is read from a picture — not with every page. */
function loadReader(): Promise<Reader> {
  reader ??= import('zxing-wasm/reader').then((module) => {
    module.prepareZXingModule({
      overrides: {
        locateFile: (path: string, prefix: string) =>
          path.endsWith('.wasm') ? wasmUrl : prefix + path,
      },
    })
    return module
  })
  return reader
}

/** What a pack carries: its Data Matrix, else an EAN, a PZN (Code 39) or a GS1-128. */
const FORMATS = ['DataMatrix', 'EAN-13', 'EAN-8', 'UPC-A', 'Code39', 'Code128'] as const

/**
 * The code in a picture, as the scanner would have typed it — or `null` when there is none.
 *
 * Inverted codes are read too (white dots on black: the reason this exists, 2026-12-01; the
 * scanner does not find them). `Plain` text keeps the group separators and the IFA envelope,
 * exactly what `domain/barcode.rs::read` takes from a scanner.
 */
export async function decodeImage(image: ImageData): Promise<string | null> {
  const { readBarcodes } = await loadReader()
  const results = await readBarcodes(image, {
    formats: [...FORMATS],
    textMode: 'Plain',
    tryHarder: true,
    tryRotate: true,
    tryInvert: true,
    tryDownscale: true,
    maxNumberOfSymbols: 4,
  })
  const found = results.filter((result) => result.isValid && result.text)
  const best = found.find((result) => result.format === 'DataMatrix') ?? found[0]
  return best?.text ?? null
}

/** A phone's photo is 12 MP; this much is plenty for a code and quick to read. */
const LONGEST_SIDE = 2000

/** A camera frame or a picture as the pixels the decoder reads, shrunk to `LONGEST_SIDE`. */
export function imageDataOf(source: HTMLVideoElement | HTMLImageElement): ImageData | null {
  const width = source instanceof HTMLVideoElement ? source.videoWidth : source.naturalWidth
  const height = source instanceof HTMLVideoElement ? source.videoHeight : source.naturalHeight
  if (!width || !height) return null
  const scale = Math.min(1, LONGEST_SIDE / Math.max(width, height))
  const canvas = document.createElement('canvas')
  canvas.width = Math.round(width * scale)
  canvas.height = Math.round(height * scale)
  const context = canvas.getContext('2d', { willReadFrequently: true })
  if (!context) return null
  context.drawImage(source, 0, 0, canvas.width, canvas.height)
  return context.getImageData(0, 0, canvas.width, canvas.height)
}

/** A photo file as an image — JPEG, PNG, WebP or SVG alike, whatever the browser can show. */
export async function imageOfFile(file: Blob): Promise<HTMLImageElement> {
  const url = URL.createObjectURL(file)
  try {
    const image = new Image()
    image.src = url
    await image.decode()
    return image
  } finally {
    URL.revokeObjectURL(url)
  }
}
