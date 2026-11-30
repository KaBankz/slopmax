// slopmax's charts, drawn as SVG by hand: no chart library, so the bundle
// carries only what the dashboard draws. Two parts:
//
// - ChartFrame measures itself, lays out a plot with its value axis, its
//   labels beneath and a grid, and shows a tooltip for the bucket under the
//   pointer (or picked with the arrow keys). Series colors reach CSS as
//   custom properties in the frame's own `style` (`--color-<key>`), since
//   the dashboard's content security policy refuses an injected <style>.
// - ChartArea, ChartLine and ChartBars draw series in slopmax's look (an
//   ordered dither in the series' color under smooth curves and in bars,
//   after Dither Kit's, and the columns not under the pointer stepping
//   back), so every chart draws alike. ChartMeter is the same dither as a
//   bar across, for a list's rows.
import * as React from "react"
import { cn } from "cn"
import { fitLabels, nearest } from "../../view/charts.ts"

/** The plot's edges, in the chart's pixels. */
export interface Plot {
  readonly left: number
  readonly top: number
  readonly right: number
  readonly bottom: number
}

/** The room kept around the plot (beyond its axes), in px. */
export interface Margin {
  readonly top: number
  readonly right: number
  readonly bottom: number
  readonly left: number
}

/** What a frame hands its series: the plot, the value scale, each bucket's x, and the bucket under the pointer. */
export interface Frame {
  readonly plot: Plot
  readonly y: (value: number) => number
  readonly xs: ReadonlyArray<number>
  readonly active: number | undefined
}

/** A label beneath the plot, at `x`. */
export interface XLabel {
  readonly x: number
  readonly label: string
}

/** The value axis's width at the left, as Recharts' was. */
const Y_AXIS = 44
/** The label row's height beneath the plot. */
const X_AXIS = 30
const axisText = { fill: "var(--muted-foreground)", fontSize: 12 } as const

/** An element's size, following resizes; 320×200 until measured. */
function useSize(ref: React.RefObject<Element | null>) {
  const [size, setSize] = React.useState({ width: 320, height: 200 })
  React.useLayoutEffect(() => {
    const element = ref.current
    if (element === null) return
    const read = (width: number, height: number) =>
      setSize((was) => (was.width === width && was.height === height ? was : { width, height }))
    const box = element.getBoundingClientRect()
    read(box.width, box.height)
    if (typeof ResizeObserver === "undefined") return
    const observer = new ResizeObserver((entries) => {
      const rect = entries[0]?.contentRect
      if (rect !== undefined) read(rect.width, rect.height)
    })
    observer.observe(element)
    return () => observer.disconnect()
  }, [ref])
  return size
}

let measure: CanvasRenderingContext2D | null | undefined

/** A label's width at the axis's 12px, measured in the page's font where a canvas can, else estimated. */
const textWidth = (text: string): number => {
  if (measure === undefined) {
    try {
      measure = document.createElement("canvas").getContext("2d")
      if (measure !== null) measure.font = `12px ${getComputedStyle(document.body).fontFamily}`
    } catch {
      measure = null
    }
  }
  return measure?.measureText(text).width ?? text.length * 6.5
}

/**
 * The bucket whose tooltip shows, of how many there were when it was picked
 * (new data drops it), and whether the pointer picked it, so the tooltip
 * sits by the pointer, or a key, so it sits by the bucket.
 */
interface Tip {
  readonly index: number
  readonly count: number
  readonly pointer: boolean
}

/** Whether focus came by keyboard, where the browser can say. */
const focusVisible = (element: Element) => {
  try {
    return element.matches(":focus-visible")
  } catch {
    return true
  }
}

/**
 * A chart: a frame that fills its box (give the box a height), its
 * value axis at the left (`domain` and `ticks`, written by `format`) unless
 * `ticks` is left out, its labels beneath from `labels(plot)` unless left
 * out, a line across the plot at each tick, and the series `children(frame)`
 * draws. `place(plot)` gives each bucket's x and `tips` its tooltip's words;
 * the bucket nearest the pointer is the active one, and with `cursor` a
 * faint rule marks it.
 */
export function ChartFrame({
  colors,
  margin,
  domain,
  ticks,
  format = String,
  labels,
  gap = 5,
  place,
  tips,
  cursor = false,
  children,
}: {
  readonly colors: Readonly<Record<string, string>>
  readonly margin: Margin
  readonly domain: readonly [number, number]
  readonly ticks?: ReadonlyArray<number>
  readonly format?: (value: number) => string
  readonly labels?: (plot: Plot) => ReadonlyArray<XLabel>
  readonly gap?: number
  readonly place: (plot: Plot) => ReadonlyArray<number>
  readonly tips: ReadonlyArray<string>
  readonly cursor?: boolean
  readonly children: (frame: Frame) => React.ReactNode
}) {
  const box = React.useRef<HTMLDivElement>(null)
  const tipBox = React.useRef<HTMLDivElement>(null)
  const { width, height } = useSize(box)
  const [tip, setTip] = React.useState<Tip | undefined>(undefined)
  // The pointer's place, kept out of state: moving within a bucket moves
  // the tooltip without drawing the chart again.
  const spot = React.useRef({ x: 0, y: 0 })
  const plot: Plot = {
    left: margin.left + (ticks === undefined ? 0 : Y_AXIS),
    top: margin.top,
    right: width - margin.right,
    bottom: height - margin.bottom - (labels === undefined ? 0 : X_AXIS),
  }
  const drawn = plot.right > plot.left && plot.bottom > plot.top
  const [low, high] = domain
  const y = (value: number) =>
    high === low ? plot.bottom : plot.bottom - ((value - low) / (high - low)) * (plot.bottom - plot.top)
  const xs = drawn ? place(plot) : []
  // New data drops a tooltip picked among a different number of buckets,
  // so it cannot come back when the count does.
  if (tip !== undefined && tip.count !== tips.length) setTip(undefined)
  const active = tip !== undefined && tip.count === tips.length && tip.index < xs.length ? tip.index : undefined
  const words = active === undefined ? undefined : tips[active]

  // Beside the pointer, or the bucket picked by key, below and right,
  // turned back where it would leave the frame.
  const moveTip = () => {
    const element = tipBox.current
    if (element === null || active === undefined) return
    const at = tip?.pointer === true ? spot.current : { x: xs[active] ?? 0, y: (plot.top + plot.bottom) / 2 }
    const w = element.offsetWidth
    const h = element.offsetHeight
    const x = at.x + 10 + w > width ? Math.max(0, at.x - 10 - w) : at.x + 10
    const top = at.y + 10 + h > height ? Math.max(0, at.y - 10 - h) : at.y + 10
    element.style.transform = `translate(${x}px, ${top}px)`
  }
  React.useLayoutEffect(moveTip)

  const point = (event: React.PointerEvent<SVGSVGElement>) => {
    const rect = event.currentTarget.getBoundingClientRect()
    const x = event.clientX - rect.left
    const at = event.clientY - rect.top
    spot.current = { x, y: at }
    const inside = x >= plot.left && x <= plot.right && at >= plot.top && at <= plot.bottom
    const index = inside ? nearest(xs, x) : undefined
    if (index === undefined) setTip(undefined)
    else if (tip?.pointer === true && index === active) moveTip()
    else setTip({ index, count: tips.length, pointer: true })
  }
  const step = (event: React.KeyboardEvent<SVGSVGElement>) => {
    const by = event.key === "ArrowRight" ? 1 : event.key === "ArrowLeft" ? -1 : 0
    if (by === 0 || xs.length === 0) return
    event.preventDefault()
    const index = Math.max(0, Math.min(xs.length - 1, active === undefined ? 0 : active + by))
    setTip({ index, count: tips.length, pointer: false })
  }

  const shown = labels === undefined || !drawn ? [] : labels(plot)
  const fitted = fitLabels(
    shown.map((label) => ({ x: label.x, width: textWidth(label.label) })),
    gap,
  ).flatMap((i) => shown[i] ?? [])
  const cursorX = cursor && active !== undefined ? xs[active] : undefined

  return (
    <div
      ref={box}
      data-slot="chart"
      className="relative size-full text-xs"
      style={Object.fromEntries(Object.entries(colors).map(([key, color]) => [`--color-${key}`, color]))}
    >
      <svg
        role="application"
        tabIndex={xs.length > 0 ? 0 : -1}
        width={width}
        height={height}
        className="absolute inset-0 block touch-pan-y touch-pinch-zoom overflow-visible rounded-sm focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring"
        onPointerMove={point}
        // A tap shows its bucket's tooltip, and it stays when the finger lifts.
        onPointerDown={point}
        // A pinch or scroll the browser takes over drops the tap's tooltip.
        onPointerCancel={() => setTip(undefined)}
        onPointerLeave={(event) => {
          if (event.pointerType !== "touch") setTip(undefined)
        }}
        onKeyDown={step}
        onFocus={(event) => {
          // Reached by keyboard: the first bucket's tooltip says where focus is.
          if (xs.length > 0 && focusVisible(event.currentTarget))
            setTip({ index: 0, count: tips.length, pointer: false })
        }}
        onBlur={() => setTip(undefined)}
      >
        {drawn && (
          <>
            {ticks?.map((tick) => (
              <g key={tick}>
                <line
                  x1={plot.left}
                  x2={plot.right}
                  y1={y(tick)}
                  y2={y(tick)}
                  stroke="var(--border)"
                  strokeOpacity={0.5}
                />
                <text x={plot.left - 8} y={y(tick)} dy="0.355em" textAnchor="end" {...axisText}>
                  {format(tick)}
                </text>
              </g>
            ))}
            {fitted.map((label, i) => (
              <text key={i} x={label.x} y={plot.bottom + 14} dy="0.71em" textAnchor="middle" {...axisText}>
                {label.label}
              </text>
            ))}
            {cursorX !== undefined && (
              <line x1={cursorX} x2={cursorX} y1={plot.top} y2={plot.bottom} stroke="var(--border)" />
            )}
            {children({ plot, y, xs, active })}
          </>
        )}
      </svg>
      {tip !== undefined && words !== undefined && (
        <div ref={tipBox} className="pointer-events-none absolute top-0 left-0 z-10">
          <div className="grid min-w-32 gap-1.5 rounded-lg border border-border/50 bg-background px-2.5 py-1.5 text-xs whitespace-pre-line shadow-xl">
            {words}
          </div>
        </div>
      )}
    </div>
  )
}

// ---------------------------------------------------------------------------
// slopmax's series. Each takes its color from the frame by its key
// (`--color-<key>`).

/** The series' color, from the frame's custom properties. */
const seriesColor = (key: string) => `var(--color-${key})`

/** A paint server's id, unique on the page (`useId` gives colons, which `url(#…)` refuses). */
function usePaintId(name: string) {
  return `${name}-${React.useId().replace(/:/g, "")}`
}

// The dither. An ordered (Bayer) dither in the series' color: cells on a
// fixed grid, lit where the fill's density beats the matrix's threshold, so
// a fill thins from solid at its foot to a scatter at its top edge. A cell
// that isn't lit still shows as a faint tint of the color, so the fill
// keeps its shape where it thins out, on light and dark alike. The density
// runs over 17 steps, each a 4×4-cell pattern; the cells sit on the page's
// grid, so neighbouring bars line up.

/** A dither cell's side, in px. */
const CELL = 2
/** The 4×4 Bayer matrix as thresholds in (0, 1). */
const BAYER = [
  [0, 8, 2, 10],
  [12, 4, 14, 6],
  [3, 11, 1, 9],
  [15, 7, 13, 5],
].map((row) => row.map((v) => (v + 0.5) / 16))
/** The density steps, 0 (nothing lit) to 16 (all lit). */
const STEPS = 16
/** A cell's opacity at `density`, lit or not: lit cells near full at every density, unlit ones a tint. */
const cellOpacity = (density: number, lit: boolean) => (lit ? 0.75 + 0.25 * density : 0.1 + 0.08 * density)

/** Snaps a coordinate to the dither grid. */
const snap = (v: number) => Math.round(v / CELL) * CELL

/** The 4×4 cells of one density step, for a tile. */
function StepCells({ step, color }: { step: number; color: string }) {
  const density = step / STEPS
  return (
    <>
      {BAYER.flatMap((row, j) =>
        row.map((threshold, i) => (
          <rect
            key={`${i}:${j}`}
            x={i * CELL}
            y={j * CELL}
            width={CELL}
            height={CELL}
            fill={color}
            fillOpacity={cellOpacity(density, density > threshold)}
            shapeRendering="crispEdges"
          />
        )),
      )}
    </>
  )
}

/** One pattern per density step, `${id}-<step>`, in the series' color. */
function DitherSteps({ id, color }: { id: string; color: string }) {
  return (
    <defs>
      {Array.from({ length: STEPS + 1 }, (_, step) => (
        <pattern key={step} id={`${id}-${step}`} patternUnits="userSpaceOnUse" width={4 * CELL} height={4 * CELL}>
          <StepCells step={step} color={color} />
        </pattern>
      ))}
    </defs>
  )
}

/**
 * The fill under a curve as one tall pattern over the plot: thin at the
 * plot's top, solid at its floor, so the dither deepens as values fall
 * toward it, the same at every x.
 */
function DitherColumn({ id, color, plot }: { id: string; color: string; plot: Plot }) {
  const height = plot.bottom - plot.top
  if (height <= 0) return null
  const top = snap(plot.top)
  const rows = Math.max(1, Math.round(height / CELL))
  return (
    <defs>
      <pattern id={id} patternUnits="userSpaceOnUse" x={0} y={top} width={4 * CELL} height={rows * CELL}>
        {Array.from({ length: rows }, (_, r) => {
          const density = (r + 0.5) / rows
          const thresholds = BAYER[(top / CELL + r) & 3] ?? []
          return thresholds.map((threshold, i) => (
            <rect
              key={`${r}:${i}`}
              x={i * CELL}
              y={r * CELL}
              width={CELL}
              height={CELL}
              fill={color}
              fillOpacity={cellOpacity(density, density > threshold)}
              shapeRendering="crispEdges"
            />
          ))
        })}
      </pattern>
    </defs>
  )
}

/** A dot on a curve, `r` px across its middle. */
export interface Dot {
  readonly x: number
  readonly y: number
  readonly r: number
}

const stroke = {
  strokeWidth: 2,
  strokeLinejoin: "round",
  strokeLinecap: "round",
  fill: "none",
} as const

/**
 * A curve over its fill: 2px, round joins, the fill the dither down the
 * plot at 60% (as Recharts' areas were). `fills` are the closed shapes under the curve, `lines` the curve's
 * runs, and `dots` its marks (the pointer's, and any lone values).
 */
function ChartArea({
  dataKey,
  plot,
  fills,
  lines,
  dots = [],
}: {
  dataKey: string
  plot: Plot
  fills: ReadonlyArray<string>
  lines: ReadonlyArray<string>
  dots?: ReadonlyArray<Dot>
}) {
  const paint = usePaintId(`area-${dataKey}`)
  const color = seriesColor(dataKey)
  return (
    <g>
      <DitherColumn id={paint} color={color} plot={plot} />
      {fills.map((d, i) => (
        <path key={i} d={d} fill={`url(#${paint})`} fillOpacity={0.6} />
      ))}
      {lines.map((d, i) => (
        <path key={i} d={d} stroke={color} {...stroke} />
      ))}
      {dots.map((dot, i) => (
        <circle key={i} cx={dot.x} cy={dot.y} r={dot.r} fill={color} />
      ))}
    </g>
  )
}

/** A curve alone, in the same hand as ChartArea: for a projection or a series that should not fill. */
function ChartLine({
  dataKey,
  lines,
  dots = [],
  dash,
}: {
  dataKey: string
  lines: ReadonlyArray<string>
  dots?: ReadonlyArray<Dot>
  dash?: string
}) {
  const color = seriesColor(dataKey)
  return (
    <g>
      {lines.map((d, i) => (
        <path key={i} d={d} stroke={color} strokeDasharray={dash} {...stroke} />
      ))}
      {dots.map((dot, i) => (
        <circle key={i} cx={dot.x} cy={dot.y} r={dot.r} fill={color} />
      ))}
    </g>
  )
}

/** Where the pointer is: on this bar's column, on another's (this one steps back), or off the chart. */
type Pointer = "here" | "elsewhere" | "away"

/** A rectangle's path with its top corners rounded by `r`. */
const topRounded = (x: number, y: number, width: number, height: number, r: number) => {
  const radius = Math.max(0, Math.min(r, width / 2, height))
  return `M${x},${y + height}V${y + radius}Q${x},${y} ${x + radius},${y}H${x + width - radius}Q${x + width},${y} ${x + width},${y + radius}V${y + height}Z`
}

/**
 * One part of a column, in px: its bucket, its edges, for a stack the whole
 * column's top and foot (`column`, so the dither runs over the column as
 * one), and whether nothing sits on it (`topOfStack`, which takes the cap).
 */
export interface BarPart {
  readonly bucket: number
  readonly x: number
  readonly y: number
  readonly width: number
  readonly height: number
  readonly column?: readonly [top: number, foot: number] | undefined
  readonly topOfStack: boolean
}

/**
 * A bar dithered from its column's top to its foot: bands of rows at each
 * density step, sparse at the top and solid at the foot, under a soft
 * rounded cap. A stacked part takes its rows' density from the whole
 * column, so a stack fades as one. The column under the pointer thickens;
 * the others step back.
 */
function DitherBar({ part, paint, color, pointer }: { part: BarPart; paint: string; color: string; pointer: Pointer }) {
  const left = snap(part.x)
  const right = Math.max(left + CELL, snap(part.x + part.width))
  const top = snap(part.y)
  const bottom = snap(part.y + part.height)
  const head = part.column === undefined ? top : snap(part.column[0])
  const foot = part.column === undefined ? bottom : snap(part.column[1])
  const depth = Math.max(CELL, foot - head)
  const lift = pointer === "here" ? 2 : 0
  const bands: Array<{ from: number; to: number; step: number }> = []
  for (let row = top; row < bottom; row += CELL) {
    const density = (row + CELL / 2 - head) / depth
    const step = Math.max(0, Math.min(STEPS, Math.round(density * STEPS) + lift))
    const last = bands.at(-1)
    if (last && last.step === step) last.to = row + CELL
    else bands.push({ from: row, to: row + CELL, step })
  }
  return (
    <g opacity={pointer === "elsewhere" ? 0.5 : 1}>
      {bands.map((band) => (
        <rect
          key={band.from}
          x={left}
          y={band.from}
          width={right - left}
          height={band.to - band.from}
          fill={`url(#${paint}-${band.step})`}
        />
      ))}
      {!part.topOfStack && bottom - top >= CELL * 2 && (
        <line x1={left} x2={right} y1={top + 1} y2={top + 1} stroke="var(--card)" strokeWidth={2} />
      )}
      {part.topOfStack && (
        <path
          d={topRounded(left, top - CELL / 2, right - left, 3, 2)}
          fill={color}
          fillOpacity={pointer === "here" ? 1 : 0.85}
        />
      )}
    </g>
  )
}

/** A column too narrow for the dither: flat, its top marked, and a sliver kept visible. */
function SolidBar({ part, color, pointer }: { part: BarPart; color: string; pointer: Pointer }) {
  const { x, y, width, height } = part
  return (
    <g opacity={pointer === "elsewhere" ? 0.5 : 1}>
      <path d={topRounded(x, y, width, height, part.topOfStack ? 4 : 0)} fill={color} />
      {!part.topOfStack && height >= CELL * 2 && (
        <line x1={x} x2={x + width} y1={y + 1} y2={y + 1} stroke="var(--card)" strokeWidth={2} />
      )}
      {part.topOfStack && height < 1 && <line x1={x} x2={x + width} y1={y} y2={y} stroke={color} strokeWidth={2} />}
    </g>
  )
}

/**
 * A bar series in the house look, the columns not under the pointer
 * (`active`, a bucket) stepping back. A column narrower than two pattern
 * tiles uses a solid fill, with a cap that keeps a subpixel top visible.
 */
function ChartBars({
  dataKey,
  parts,
  active,
}: {
  dataKey: string
  parts: ReadonlyArray<BarPart>
  active: number | undefined
}) {
  const paint = usePaintId(`bar-${dataKey}`)
  const color = seriesColor(dataKey)
  return (
    <g>
      <DitherSteps id={paint} color={color} />
      {parts.map((part) => {
        if (part.height <= 0) return null
        const pointer: Pointer = active === undefined ? "away" : active === part.bucket ? "here" : "elsewhere"
        return part.width >= 8 * CELL ? (
          <DitherBar key={part.bucket} part={part} paint={paint} color={color} pointer={pointer} />
        ) : (
          <SolidBar key={part.bucket} part={part} color={color} pointer={pointer} />
        )
      })}
    </g>
  )
}

/** A rectangle's path with its right corners rounded by `r`. */
const rightRounded = (x: number, y: number, width: number, height: number, r: number) => {
  const radius = Math.max(0, Math.min(r, width, height / 2))
  return `M${x},${y}H${x + width - radius}Q${x + width},${y} ${x + width},${y + radius}V${y + height - radius}Q${x + width},${y + height} ${x + width - radius},${y + height}H${x}Z`
}

/** How dense a meter stays at its far end, so its whole length reads. */
const METER_FLOOR = 0.25

/**
 * A bar across, in the house dither: a column on its side, solid at its
 * start and thinning toward its end under a soft cap, over a dotted track
 * in the same color. The thinning runs over the whole track, not the bar,
 * so a short bar stays solid and bars in a list fade alike. `value` is how
 * far it reaches, 0 to 1. It only draws: the figure it stands for belongs
 * beside it, in words.
 */
function ChartMeter({ value, color, className }: { value: number; color: string; className?: string }) {
  const paint = usePaintId("meter")
  const ref = React.useRef<SVGSVGElement>(null)
  const { width } = useSize(ref)
  const height = 4 * CELL
  const full = Math.floor(width / CELL) * CELL
  const end = value > 0 ? Math.min(full, Math.max(2 * CELL, snap(full * Math.min(1, value)))) : 0
  const bands: Array<{ from: number; to: number; step: number }> = []
  for (let col = 0; col < end; col += CELL) {
    const density = METER_FLOOR + (1 - METER_FLOOR) * (1 - (col + CELL / 2) / full)
    const step = Math.max(0, Math.min(STEPS, Math.round(density * STEPS)))
    const last = bands.at(-1)
    if (last && last.step === step) last.to = col + CELL
    else bands.push({ from: col, to: col + CELL, step })
  }
  const track = end === 0 ? 0 : end + CELL
  return (
    <svg ref={ref} aria-hidden height={height} className={cn("block w-full overflow-visible", className)}>
      <DitherSteps id={paint} color={color} />
      <defs>
        <pattern id={`${paint}-track`} patternUnits="userSpaceOnUse" width={2 * CELL} height={2 * CELL}>
          <rect width={CELL} height={CELL} fill={color} fillOpacity={0.22} shapeRendering="crispEdges" />
        </pattern>
      </defs>
      {full > track && <rect x={track} y={0} width={full - track} height={height} fill={`url(#${paint}-track)`} />}
      {bands.map((band) => (
        <rect
          key={band.from}
          x={band.from}
          y={0}
          width={band.to - band.from}
          height={height}
          fill={`url(#${paint}-${band.step})`}
        />
      ))}
      {end > 0 && <path d={rightRounded(end - CELL / 2, 0, 3, height, 2)} fill={color} fillOpacity={0.9} />}
    </svg>
  )
}

export { ChartArea, ChartLine, ChartBars, ChartMeter }
