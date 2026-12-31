// The charts, drawn by hand on components/ui/chart.tsx: stacked and grouped
// columns, lines, a pool's use over time with where it is heading, a
// figure's trend line, and a list row's bar; plus the "When you work" grid
// and the token mix. Series take the theme's chart colors, and state colors
// where they mean a state (a failure is destructive).
import type { History } from "@slopmax/client"
import { hourOfDay } from "@slopmax/client/format"
import { cva } from "class-variance-authority"
import type { DateTime } from "effect"
import {
  type Axis,
  activityTip,
  axis,
  columnSlots,
  countTick,
  grainOf,
  labelEvery,
  type Level,
  levelScale,
  levels,
  linearPath,
  monotonePath,
  type Point,
  requestsTip,
  rhythm,
  runs,
  type SparkPoint,
  tickValues,
  weekdays,
  zeroAxis,
} from "../view/charts.ts"
import type { CalendarView } from "../view/daily.ts"
import { tickLabel, type TrendView } from "../view/forecast.ts"
import { Button } from "./ui/button.tsx"
import { Collapsible, CollapsibleContent, CollapsibleTrigger } from "./ui/collapsible.tsx"
import {
  type BarPart,
  ChartArea,
  ChartBars,
  ChartFrame,
  ChartLine,
  ChartMeter,
  type Dot,
  type Plot,
} from "./ui/chart.tsx"

/** A series' color: one of the theme's chart colors, a trend line's, the primary color, or a state. */
export type Ink =
  | "chart-1"
  | "chart-2"
  | "chart-3"
  | "chart-4"
  | "provider-grok"
  | "provider-claude"
  | "provider-codex"
  | "provider-xai"
  | "provider-openai"
  | "activity"
  | "provider-anthropic"
  | "meter"
  | "bad"
  | "warn"
  | "fees"

/** The CSS color of an ink, which follows the theme. */
const color = (ink: Ink): string => {
  switch (ink) {
    case "meter":
      return "var(--activity)"
    case "bad":
      return "var(--destructive)"
    case "warn":
      return "var(--warning)"
    default:
      return `var(--${ink})`
  }
}

const fill = cva("", {
  variants: {
    ink: {
      "chart-1": "bg-chart-1",
      "chart-2": "bg-chart-2",
      "chart-3": "bg-chart-3",
      "chart-4": "bg-chart-4",
      "provider-grok": "bg-provider-grok",
      "provider-claude": "bg-provider-claude",
      "provider-codex": "bg-provider-codex",
      "provider-xai": "bg-provider-xai",
      "provider-openai": "bg-provider-openai",
      activity: "bg-activity",
      "provider-anthropic": "bg-provider-anthropic",
      meter: "bg-activity",
      bad: "bg-destructive",
      warn: "bg-warning",
      fees: "bg-fees",
    },
  },
})

/** The series a chart shows, for its legend. */
export function Legend({ items }: { readonly items: ReadonlyArray<{ readonly ink: Ink; readonly title: string }> }) {
  return (
    <div className="flex flex-wrap items-center gap-4 text-xs text-muted-foreground">
      {items.map((item) => (
        <span key={item.title} className="inline-flex items-center gap-1.5">
          <Swatch ink={item.ink} />
          {item.title}
        </span>
      ))}
    </div>
  )
}

const heights = cva("w-full", {
  variants: { size: { sm: "h-36", md: "h-44", lg: "h-44 sm:h-56" } },
})

/** The frame's colors for series `s0`, `s1`, … in these inks. */
const colorsFor = (inks: ReadonlyArray<Ink>): Record<string, string> =>
  Object.fromEntries(inks.map((ink, i) => [`s${i}`, color(ink)]))

/** The labels named beneath a chart: every `every`th, and the last. */
const named = (labels: ReadonlyArray<string>, every: number, x: (index: number) => number) =>
  labels.flatMap((label, i) => (i % every === 0 || i === labels.length - 1 ? [{ x: x(i), label }] : []))

/** Each of `count` buckets' middles across the plot, sharing its width evenly. */
const bandMiddles = (plot: Plot, count: number): ReadonlyArray<number> => {
  const band = (plot.right - plot.left) / Math.max(1, count)
  return Array.from({ length: count }, (_, i) => plot.left + band * (i + 0.5))
}

/**
 * Each of `count` points across the plot, the first and last `inset` px in
 * from its edges (so their labels are not cut); one point sits in the middle.
 */
const pointsAcross = (plot: Plot, count: number, inset = 0): ReadonlyArray<number> => {
  const left = plot.left + inset
  const width = Math.max(0, plot.right - plot.left - 2 * inset)
  if (count === 1) return [left + width / 2]
  return Array.from({ length: count }, (_, i) => left + (width * i) / Math.max(1, count - 1))
}

/**
 * A series' runs as curves: where it has no gap, a line through its points
 * and the fill down to `floor(i)` (the plot's floor, or the series below
 * in a stack). A run of one value draws nothing here; it is a lone dot.
 */
const curves = (
  values: ReadonlyArray<number | undefined>,
  xs: ReadonlyArray<number>,
  y: (value: number) => number,
  floor: (index: number) => number,
  smooth: boolean,
): { readonly lines: ReadonlyArray<string>; readonly fills: ReadonlyArray<string> } => {
  const lines: Array<string> = []
  const fills: Array<string> = []
  for (const run of runs(values)) {
    if (run.length < 2) continue
    const top: Array<Point> = run.map((i) => [xs[i] ?? 0, y(values[i] ?? 0)])
    const line = smooth ? monotonePath(top) : linearPath(top)
    const under = run
      .toReversed()
      .map((i) => `L${xs[i] ?? 0},${floor(i)}`)
      .join("")
    lines.push(line)
    fills.push(`${line}${under}Z`)
  }
  return { lines, fills }
}

/** The pointer's dot on a series, where it has a value at the active bucket. */
const activeDot = (
  values: ReadonlyArray<number | undefined>,
  xs: ReadonlyArray<number>,
  y: (value: number) => number,
  active: number | undefined,
): ReadonlyArray<Dot> => {
  const value = active === undefined ? undefined : values[active]
  return active === undefined || value === undefined ? [] : [{ x: xs[active] ?? 0, y: y(value), r: 3 }]
}

export interface ColumnBucket {
  readonly label: string
  readonly parts: ReadonlyArray<{ readonly value: number; readonly ink: Ink }>
  readonly tip: string
}

/** Columns over the buckets, stacked or side by side, each with its tooltip. */
export function Columns({
  buckets,
  scale,
  tick,
  every,
  size = "md",
  grouped = false,
}: {
  readonly buckets: ReadonlyArray<ColumnBucket>
  readonly scale: Axis
  readonly tick: (value: number) => string
  readonly every: number
  readonly size?: "sm" | "md" | "lg"
  readonly grouped?: boolean
}) {
  const inks = buckets[0]?.parts.map((part) => part.ink) ?? []
  const labels = buckets.map((bucket) => bucket.label)
  return (
    <div className={heights({ size })}>
      <ChartFrame
        colors={colorsFor(inks)}
        margin={{ top: 5, right: 20, bottom: 5, left: 0 }}
        domain={[scale.bottom, scale.top]}
        ticks={tickValues(scale)}
        format={tick}
        labels={(plot) => {
          const middles = bandMiddles(plot, buckets.length)
          return named(labels, every, (i) => middles[i] ?? 0)
        }}
        gap={10}
        place={(plot) => bandMiddles(plot, buckets.length)}
        tips={buckets.map((bucket) => bucket.tip)}
      >
        {({ plot, y, active }) => {
          const slot = columnSlots(plot.left, plot.right - plot.left, buckets.length, inks.length, grouped)
          const floor = y(Math.max(scale.bottom, 0))
          return inks.map((_, k) => (
            <ChartBars
              key={k}
              dataKey={`s${k}`}
              active={active}
              parts={buckets.map((bucket, i): BarPart => {
                const values = bucket.parts.map((part) => part.value)
                const value = values[k] ?? 0
                const { x, width } = slot(i, k)
                if (grouped) {
                  const top = y(value)
                  return { bucket: i, x, width, y: top, height: floor - top, topOfStack: true }
                }
                const below = values.slice(0, k).reduce((sum, n) => sum + n, 0)
                const total = values.reduce((sum, n) => sum + n, 0)
                const top = y(below + value)
                return {
                  bucket: i,
                  x,
                  width,
                  y: top,
                  height: y(below) - top,
                  column: [y(total), floor],
                  topOfStack: values.slice(k + 1).every((n) => n === 0),
                }
              })}
            />
          ))
        }}
      </ChartFrame>
    </div>
  )
}

export const requestInks = { answered: "activity", failed: "bad" } as const

/** Requests by outcome, with each stacked column showing the total for its bucket. */
export function RequestColumns({ history, size }: { readonly history: History; readonly size: "sm" | "lg" }) {
  const most = Math.max(0, ...history.buckets.map((bucket) => bucket.requests + bucket.failed))
  return (
    <figure>
      <figcaption className="sr-only">Answered and failed requests by {grainOf(history)}</figcaption>
      <Columns
        size={size}
        every={labelEvery(history.range, history.buckets.length)}
        scale={zeroAxis(most, 1)}
        tick={countTick}
        buckets={history.buckets.map((bucket) => ({
          label: bucket.label,
          tip: requestsTip(bucket),
          parts: [
            { value: bucket.requests, ink: requestInks.answered },
            { value: bucket.failed, ink: requestInks.failed },
          ],
        }))}
      />
    </figure>
  )
}

/** Lines through each bucket with a value; a lone value shows as a dot. */
export function Lines({
  labels,
  series,
  tips,
  scale,
  tick,
  every,
  size = "sm",
  stacked = false,
}: {
  readonly labels: ReadonlyArray<string>
  readonly series: ReadonlyArray<{
    readonly ink: Ink
    readonly values: ReadonlyArray<number | undefined>
  }>
  readonly tips: ReadonlyArray<string>
  readonly scale: Axis
  readonly tick: (value: number) => string
  readonly every: number
  readonly size?: "sm" | "md" | "lg"
  readonly stacked?: boolean
}) {
  return (
    <div className={heights({ size })}>
      <ChartFrame
        colors={colorsFor(series.map((line) => line.ink))}
        margin={{ top: 5, right: 5, bottom: 5, left: 5 }}
        domain={[scale.bottom, scale.top]}
        ticks={tickValues(scale)}
        format={tick}
        labels={(plot) => {
          const xs = pointsAcross(plot, labels.length, 20)
          return named(labels, every, (i) => xs[i] ?? 0)
        }}
        gap={10}
        place={(plot) => pointsAcross(plot, labels.length, 20)}
        tips={labels.map((label, i) => tips[i] ?? label)}
      >
        {({ plot, y, xs, active }) => {
          // In a stack each series sits on the sum of those before it.
          const sums: Array<ReadonlyArray<number | undefined>> = []
          series.forEach((line, k) =>
            sums.push(
              line.values.map((value, i) =>
                value === undefined || !stacked ? value : value + (k === 0 ? 0 : (sums[k - 1]?.[i] ?? 0)),
              ),
            ),
          )
          return series.map((line, k) => {
            const tops = sums[k] ?? []
            const below = stacked && k > 0 ? sums[k - 1] : undefined
            const floor = (i: number) => (below === undefined ? plot.bottom : y(below[i] ?? scale.bottom))
            const { lines, fills } = curves(tops, xs, y, floor, !stacked)
            const lone = runs(line.values).flatMap((run) =>
              run.length === 1 && run[0] !== undefined ? [{ x: xs[run[0]] ?? 0, y: y(tops[run[0]] ?? 0), r: 2.5 }] : [],
            )
            return (
              <ChartArea
                key={k}
                dataKey={`s${k}`}
                plot={plot}
                lines={lines}
                fills={fills}
                dots={[...lone, ...activeDot(tops, xs, y, active)]}
              />
            )
          })
        }}
      </ChartFrame>
    </div>
  )
}

/** One line of a {@link Growth} chart. */
export interface GrowthSeries {
  readonly ink: Ink
  readonly values: ReadonlyArray<number | undefined>
  /** Filled for what was measured, a line beside it, dashed for what is only estimated. */
  readonly look: "area" | "line" | "dashed"
}

/**
 * Totals adding up over days, each day an equal step across: what came to
 * pass filled or a line, what is ahead dashed. `steps` gives each point's
 * day, and `labels` the days named beneath.
 */
export function Growth({
  steps,
  series,
  labels,
  tips,
  tick,
}: {
  readonly steps: ReadonlyArray<number>
  readonly series: ReadonlyArray<GrowthSeries>
  readonly labels: ReadonlyArray<{ readonly step: number; readonly label: string }>
  readonly tips: ReadonlyArray<string>
  readonly tick: (value: number) => string
}) {
  const most = Math.max(0, ...series.flatMap((line) => line.values.map((value) => value ?? 0)))
  const scale = zeroAxis(most, 0.01)
  const end = Math.max(1, steps.at(-1) ?? 1)
  const at = (plot: Plot) => (step: number) => plot.left + (step / end) * (plot.right - plot.left)
  return (
    <div className={heights({ size: "lg" })}>
      <ChartFrame
        colors={colorsFor(series.map((line) => line.ink))}
        margin={{ top: 8, right: 20, bottom: 0, left: 8 }}
        domain={[scale.bottom, scale.top]}
        ticks={tickValues(scale)}
        format={tick}
        labels={(plot) => labels.map(({ step, label }) => ({ x: at(plot)(step), label }))}
        gap={10}
        place={(plot) => steps.map(at(plot))}
        tips={tips}
        cursor
      >
        {({ plot, y, xs, active }) =>
          series.map((line, k) => {
            const { lines, fills } = curves(line.values, xs, y, () => plot.bottom, false)
            const dots = activeDot(line.values, xs, y, active)
            return line.look === "area" ? (
              <ChartArea key={k} dataKey={`s${k}`} plot={plot} lines={lines} fills={fills} dots={dots} />
            ) : (
              <ChartLine
                key={k}
                dataKey={`s${k}`}
                lines={lines}
                dots={dots}
                {...(line.look === "dashed" ? { dash: "5 4" } : {})}
              />
            )
          })
        }
      </ChartFrame>
    </div>
  )
}

const percents = [0, 25, 50, 75, 100]

/**
 * A pool's use over time: what was recorded, filled, then where it is
 * heading, dashed (in the warning color when that runs it dry); the full
 * line at 100%, now, and each account's reset ahead as a faint rule.
 */
export function TrendChart({ view, zone }: { readonly view: TrendView; readonly zone: DateTime.TimeZone }) {
  const span = view.to - view.from
  const at = (plot: Plot) => (t: number) =>
    span <= 0 ? plot.left : plot.left + ((t - view.from) / span) * (plot.right - plot.left)
  const recorded = view.data.map((datum) => datum.recorded)
  const projected = view.data.map((datum) => datum.projected)
  return (
    <div className={heights({ size: "lg" })}>
      <ChartFrame
        colors={{
          recorded: "var(--activity)",
          projected: view.dry ? "var(--warning)" : "var(--muted-foreground)",
        }}
        margin={{ top: 12, right: 12, bottom: 0, left: 0 }}
        domain={[0, 100]}
        ticks={percents}
        format={(value) => `${value}%`}
        labels={(plot) => view.ticks.map((t) => ({ x: at(plot)(t), label: tickLabel(t, view.span, zone) }))}
        place={(plot) => view.data.map((datum) => at(plot)(datum.t))}
        tips={view.data.map((datum) => datum.tip)}
        cursor
      >
        {({ plot, y, xs, active }) => {
          const x = at(plot)
          const inside = (t: number) => t >= view.from && t <= view.to
          const filled = curves(recorded, xs, y, () => plot.bottom, false)
          const ahead = curves(projected, xs, y, () => plot.bottom, false)
          return (
            <>
              <line
                x1={plot.left}
                x2={plot.right}
                y1={y(100)}
                y2={y(100)}
                stroke="var(--destructive)"
                strokeOpacity={0.5}
                strokeDasharray="3 3"
              />
              {view.resets
                .filter((reset) => inside(reset.t))
                .map((reset, i) => (
                  <line
                    key={`${reset.t}:${i}`}
                    x1={x(reset.t)}
                    x2={x(reset.t)}
                    y1={plot.top}
                    y2={plot.bottom}
                    stroke="var(--border)"
                  />
                ))}
              {inside(view.now) && (
                <g>
                  <line
                    x1={x(view.now)}
                    x2={x(view.now)}
                    y1={plot.top}
                    y2={plot.bottom}
                    stroke="var(--muted-foreground)"
                    strokeDasharray="2 3"
                  />
                  <text x={x(view.now) + 5} y={plot.top + 5} dy="0.71em" fill="var(--muted-foreground)" fontSize={11}>
                    Now
                  </text>
                </g>
              )}
              <ChartArea
                dataKey="recorded"
                plot={plot}
                lines={filled.lines}
                fills={filled.fills}
                dots={activeDot(recorded, xs, y, active)}
              />
              <ChartLine
                dataKey="projected"
                lines={ahead.lines}
                dots={activeDot(projected, xs, y, active)}
                dash="5 4"
              />
            </>
          )
        }}
      </ChartFrame>
    </div>
  )
}

const sparkHeights = cva("w-full", {
  variants: { size: { md: "h-12", lg: "h-24" } },
})

/**
 * A figure's trend, without axes: a line over its buckets, filled to the
 * foot in its color fading out, each point's tooltip under the pointer.
 */
export function Spark({
  points,
  ink,
  size = "md",
}: {
  readonly points: ReadonlyArray<SparkPoint>
  readonly ink: Ink
  readonly size?: "md" | "lg"
}) {
  const values = points.map((point) => point.value)
  const most = Math.max(0, ...values.flatMap((value) => (value === undefined ? [] : [value])))
  const top = most > 0 ? axis(most, Number.MIN_VALUE).top : 1
  return (
    <div className={sparkHeights({ size })}>
      <ChartFrame
        colors={{ value: color(ink) }}
        margin={{ top: 4, right: 2, bottom: 0, left: 2 }}
        domain={[0, top]}
        place={(plot) => pointsAcross(plot, points.length)}
        tips={points.map((point) => point.tip)}
        cursor
      >
        {({ plot, y, xs, active }) => {
          // The line runs on over a missing value, joining its neighbours.
          const present = values.flatMap((value, i) => (value === undefined ? [] : [i]))
          const kept = present.map((i) => values[i])
          const { lines, fills } = curves(
            kept,
            present.map((i) => xs[i] ?? 0),
            y,
            () => plot.bottom,
            true,
          )
          return (
            <ChartArea
              dataKey="value"
              plot={plot}
              lines={lines}
              fills={fills}
              dots={activeDot(values, xs, y, active)}
            />
          )
        }}
      </ChartFrame>
    </div>
  )
}

/** A grid cell's fill at each level: a faint well for none, then the Requests blue, deeper the busier. */
const cell = cva("rounded-xs", {
  variants: {
    level: {
      0: "bg-foreground/6",
      1: "bg-activity/30",
      2: "bg-activity/55",
      3: "bg-activity/80",
      4: "bg-activity",
    },
  },
})

/**
 * The week by hour, as a contribution graph: a square per weekday and hour,
 * in four levels by how busy it was, with an accessible hourly readout.
 */
export function Heatmap({ activity }: { readonly activity: ReadonlyArray<ReadonlyArray<number>> }) {
  const grid = levels(activity)
  const facts = rhythm(activity)
  const hourLabels = [0, 6, 12, 18].map(hourOfDay)
  return (
    <div className="flex flex-col gap-6 @3xl:flex-row @3xl:items-start">
      <div className="flex max-w-3xl min-w-0 flex-1 flex-col gap-3">
        <div aria-hidden className="grid grid-cols-[2rem_repeat(24,minmax(0,1fr))] gap-0.75">
          {grid.map((hours, day) => [
            <span key={`d${day}`} className="self-center text-xs text-muted-foreground">
              {weekdays[day]}
            </span>,
            ...hours.map((level: Level, hour) => (
              <div key={`${day}:${hour}`} className={`aspect-square ${cell({ level })}`} />
            )),
          ])}
          <span />
          {hourLabels.map((label) => (
            <span key={label} className="col-span-6 pt-1 text-xs text-muted-foreground">
              {label}
            </span>
          ))}
        </div>
        <div className="self-end">
          <LevelKey />
        </div>
        {facts.length > 0 && (
          <Collapsible>
            <CollapsibleTrigger render={<Button variant="outline" size="sm" />}>Show active hours</CollapsibleTrigger>
            <CollapsibleContent>
              <ul className="mt-3 grid gap-1 text-xs text-muted-foreground sm:grid-cols-2 @lg:grid-cols-3">
                {activity.flatMap((hours, day) =>
                  hours.map((n, hour) => (n > 0 ? <li key={`${day}:${hour}`}>{activityTip(day, hour, n)}</li> : null)),
                )}
              </ul>
            </CollapsibleContent>
          </Collapsible>
        )}
      </div>
      {facts.length > 0 && (
        <dl className="grid shrink-0 grid-cols-2 gap-x-6 gap-y-4 @3xl:w-48 @3xl:grid-cols-1">
          {facts.map((fact) => (
            <div key={fact.title} className="flex flex-col gap-0.5">
              <dt className="text-xs text-muted-foreground">{fact.title}</dt>
              <dd className="text-sm font-medium tabular-nums">{fact.value}</dd>
              <dd className="text-xs text-muted-foreground">{fact.note}</dd>
            </div>
          ))}
        </dl>
      )}
    </div>
  )
}

/** The grid's key: its levels from least to most. */
function LevelKey() {
  return (
    <div aria-hidden className="flex items-center gap-1 text-xs text-muted-foreground">
      <span className="mr-1">Less</span>
      {levelScale.map((level) => (
        <span key={level} className={`size-3 ${cell({ level })}`} />
      ))}
      <span className="ml-1">More</span>
    </div>
  )
}

/**
 * Each day as a contribution graph has it: a column a week, Monday at the
 * top, in four levels by how much the day came to. It scrolls sideways
 * where the weeks do not fit, opening on the latest.
 */
export function Calendar({ view, label }: { readonly view: CalendarView; readonly label: string }) {
  return (
    <div className="flex min-w-0 flex-col gap-3">
      <div
        role="img"
        aria-label={label}
        className="flex w-fit max-w-full flex-row-reverse gap-0.75 overflow-x-auto pb-1"
      >
        {view.weeks.toReversed().map((week) => (
          <div key={week.key} className="flex w-3.5 shrink-0 flex-col gap-0.75">
            <span className="h-4 text-xs whitespace-nowrap text-muted-foreground">{week.month}</span>
            {week.days.map((day, i) =>
              day === undefined ? (
                <span key={i} className="size-3.5" />
              ) : (
                <span key={i} title={day.tip} className={`size-3.5 ${cell({ level: day.level })}`} />
              ),
            )}
          </div>
        ))}
        <div className="sticky left-0 flex w-8 shrink-0 flex-col gap-0.75 bg-card text-xs leading-none text-muted-foreground">
          <span className="h-4" />
          {weekdays.map((day, i) => (
            <span key={day} className="flex h-3.5 items-center">
              {i % 2 === 0 ? day : ""}
            </span>
          ))}
        </div>
      </div>
      <LevelKey />
    </div>
  )
}

/** One bar split by share: the token mix. Each part at least a sliver, none for zero. */
export function SplitBar({
  parts,
}: {
  readonly parts: ReadonlyArray<{
    readonly share: number
    readonly ink: Ink
    readonly title: string
  }>
}) {
  return (
    <div className="flex h-2 w-full gap-px overflow-hidden rounded-full">
      {parts
        .filter((part) => part.share > 0)
        .map((part) => (
          <div
            key={part.title}
            className={`min-w-1 grow-(--share) basis-0 ${fill({ ink: part.ink })}`}
            style={{ "--share": String(part.share) }}
          />
        ))}
    </div>
  )
}

/** A row's bar in a list, as long as its share of the largest, in its series' color. */
export function Share({ fraction, ink }: { readonly fraction: number; readonly ink: Ink }) {
  return <ChartMeter value={fraction} color={color(ink)} />
}

/** A swatch of a series' color and texture. */
export function Swatch({ ink, solid = false }: { readonly ink: Ink; readonly solid?: boolean }) {
  return (
    <span
      aria-hidden
      className={`inline-block size-3 shrink-0 rounded-xs ${solid ? "" : "measurement-dither"} ${fill({ ink })}`}
    />
  )
}
