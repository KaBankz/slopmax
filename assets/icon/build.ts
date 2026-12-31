/**
 * slopmax's icon, Plume: writes every size and copy from the two masters
 * beside this script.
 *
 *   bun assets/icon/build.ts
 *
 * Run from anywhere. It needs ImageMagick 6 or 7 with librsvg on PATH
 * (MAGICK=magick for 7).
 */
import { mkdtemp, rm } from "node:fs/promises"
import os from "node:os"
import path from "node:path"
import { $ } from "bun"

const magick = process.env.MAGICK ?? "convert"
const here = import.meta.dir
const root = path.join(here, "../..")
const icon = path.join(here, "icon.png")
const mark = path.join(here, "mark.svg")

const flat = (size: number, out: string) =>
  $`${magick} -background none -density 576 ${mark} -filter Lanczos -resize ${size}x${size} -depth 8 -strip ${out}`

// The web UI's favicon.
await Bun.write(path.join(root, "web/apps/ui/src/logo.svg"), Bun.file(mark))
// The terminal UI's sidebar mark, sent to terminals that show images.
await flat(96, path.join(root, "crates/slopmax-tui/src/mark.png"))

// slopmax.exe: the flat mark where the relief would blur, the icon above.
const dir = await mkdtemp(path.join(os.tmpdir(), "slopmax-icon-"))
try {
  const sizes = [256, 128, 64, 48, 32, 24, 16]
  const files = sizes.map((size) => path.join(dir, `${size}.png`))
  for (const [i, size] of sizes.entries()) {
    if (size <= 48) await flat(size, files[i]!)
    else await $`${magick} ${icon} -filter Lanczos -resize ${size}x${size} -depth 8 -strip ${files[i]!}`
  }
  await $`${magick} ${files} ${path.join(here, "icon.ico")}`
} finally {
  await rm(dir, { recursive: true, force: true })
}
console.log("wrote icon.ico, the web UI's logo.svg and the terminal UI's mark.png")
