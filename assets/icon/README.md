# The slopmax icon

Plume: three strokes rising together, cream on cobalt. It is the mark
[slopmax.sh](https://slopmax.sh) uses.

## Files

| File       | What it is                                                                              |
| ---------- | --------------------------------------------------------------------------------------- |
| `icon.png` | The 1024 px app icon, the mark in relief. The larger sizes derive from it.              |
| `mark.svg` | The flat mark on its tile, for small sizes. It is the site's `favicon.svg`.             |
| `icon.ico` | Windows: 16 to 48 px from `mark.svg`, 64 to 256 px from `icon.png`.                     |
| `build.ts` | Writes `icon.ico` and the copies below: `bun assets/icon/build.ts` (needs ImageMagick). |

## Where it is used

| Where                                           | What                                                                                        |
| ----------------------------------------------- | ------------------------------------------------------------------------------------------- |
| `README.md`                                     | `icon.png` at the top.                                                                      |
| `web/apps/ui/src/logo.svg` (copy)               | The web UI's favicon.                                                                       |
| `web/apps/ui/src/components/parts.tsx` (`Logo`) | The mark without its tile, in the text's color, beside the name. Its path is `mark.svg`'s.  |
| `crates/slopmax/build.rs`                       | `icon.ico` in `slopmax.exe`, for Explorer and the taskbar.                                  |
| `crates/slopmax-tui/src/mark.png` (copy)        | `mark.svg` at 96 px: the terminal UI's sidebar mark, in terminals that show kitty graphics. |

## Colors

| Use                 | Value     |
| ------------------- | --------- |
| Tile (flat mark)    | `#1036BE` |
| Strokes (flat mark) | `#FFFDF3` |
