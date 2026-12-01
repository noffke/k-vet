import { readFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'
import { prepareZXingModule, writeBarcode } from 'zxing-wasm/writer'

// The writer's WebAssembly from node_modules, not the CDN zxing-wasm would otherwise ask.
const wasm = readFileSync(fileURLToPath(import.meta.resolve('zxing-wasm/writer/zxing_writer.wasm')))
prepareZXingModule({
  overrides: {
    wasmBinary: wasm.buffer.slice(wasm.byteOffset, wasm.byteOffset + wasm.byteLength),
  },
})

/**
 * A Data Matrix as an SVG, printed the way the packs the scanner cannot read are: white dots on
 * black (2026-12-01). The colours of the writer's picture are simply swapped.
 */
export async function invertedMatrixSvg(text: string): Promise<string> {
  const written = await writeBarcode(text, { format: 'DataMatrix', scale: 8 })
  if (written.error) throw new Error(`the Data Matrix could not be written: ${written.error}`)
  return written.svg
    .replaceAll('fill="#000000"', 'fill="@dark"')
    .replaceAll('fill="#FFFFFF"', 'fill="#000000"')
    .replaceAll('fill="@dark"', 'fill="#FFFFFF"')
}
