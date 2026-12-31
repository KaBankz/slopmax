// The arithmetic behind the hand-drawn charts: round value axes, how often a
// bucket is labeled, the cache and first-byte axes, and the words of every
// axis label and tooltip. The SVG itself is in components/charts.tsx.
import type { Grain, History, HistoryBucket, HistoryRange } from "@slopmax/client"
import { compact, fixed, grouped, hourOfDay, providerTitle } from "@slopmax/client/format"
import { count, dollars, priced } from "./words.ts"

/** A point on a figure's trend line: its bucket's label, its tooltip, and its value, if it has one. */
export interface SparkPoint {
  readonly label: string
  readonly tip: string
  readonly value: number | undefined
}

/** A value axis: from `bottom` to `top`, with `ticks` evenly spaced lines including both ends. */
export interface Axis {
  readonly bottom: number
  readonly top: number
  readonly ticks: number
}

/**
 * The lowest round top for values up to `most`, and how many ticks reach
 * it: three to five even steps of 1, 2, 2.5 or 5 times a power of ten,
 * whichever ends lowest, none finer than `finest`. Steps of whole counts
 * stay whole.
 */
export const axis = (most: number, finest: number): { readonly top: number; readonly ticks: number } => {
  let best: { top: number; ticks: number } | undefined
  for (const steps of [3, 4, 5]) {
    const least = Math.max(most / steps, finest)
    const power = 10 ** Math.floor(Math.log10(least))
    const step =
      [1, 2, 2.5, 5]
        .map((m) => m * power)
        .find((s) => s >= least * (1 - 1e-9) && (finest < 1 || Number.isInteger(s))) ?? 10 * power
    const top = step * steps
    if (best === undefined || top < best.top) best = { top, ticks: steps + 1 }
  }
  return best ?? { top: 1, ticks: 2 }
}

/** The decimal places that tell ticks `step` apart: none for whole steps. */
export const places = (step: number): number => {
  for (const p of [0, 1]) {
    const scaled = step * 10 ** p
    if (Math.abs(scaled - Math.round(scaled)) < 1e-6) return p
  }
  return 2
}

/** An axis from zero for values up to `most`. */
export const zeroAxis = (most: number, finest: number): Axis => ({ bottom: 0, ...axis(most, finest) })

/**
 * The cache axis, in percent: it ends at 100 and starts at 100 less the
 * smallest of 10, 20, 50 or 100 that keeps the lowest value inside, so a
 * cache that reads well stays readable.
 */
export const cacheAxis = (values: ReadonlyArray<number>): Axis => {
  const lowest = values.length === 0 ? 100 : Math.min(...values)
  const span = [10, 20, 50, 100].find((s) => 100 - s <= lowest - 1) ?? 100
  return { bottom: 100 - span, top: 100, ticks: 3 }
}

/** The values of an axis's ticks, bottom first. */
export const tickValues = (scale: Axis): ReadonlyArray<number> =>
  Array.from({ length: scale.ticks }, (_, i) => scale.bottom + ((scale.top - scale.bottom) * i) / (scale.ticks - 1))

/** Every how-many-th of `buckets` is named beneath a chart, so labels never crowd. */
export const labelEvery = (range: HistoryRange, buckets = 0): number =>
  range === "today" ? 3 : range === "7d" ? 1 : range === "30d" ? 5 : Math.max(1, Math.ceil(buckets / 7))

/** What a history's buckets cover, told by its range where an older daemon does not say. */
export const grainOf = (history: Pick<History, "grain" | "range">): Grain =>
  history.grain ?? (history.range === "today" ? "hour" : "day")

/** The last bucket, which is not over. */
export const inProgress = (history: Pick<History, "grain" | "range">): string =>
  ({
    hour: "Current hour in progress",
    day: "Today in progress",
    week: "This week in progress",
    month: "This month in progress",
  })[grainOf(history)]

/** Token counts on an axis: compact, without a trailing `.0`. */
export const tokensTick = (value: number): string => compact(value).replace(".0", "")

/** Counts on an axis. */
export const countTick = (value: number): string => grouped(value)

/** Dollars on an axis: `$5` when whole, else `$2.50`. */
export const moneyTick = (value: number): string =>
  Number.isInteger(value) ? `$${grouped(value)}` : `$${fixed(value, 2)}`

/** Dollars on an axis that runs to thousands: `$25k`. */
export const moneyAxis = (value: number): string => (value >= 1000 ? `$${tokensTick(value)}` : moneyTick(value))

/** A share on an axis: `90%`. */
export const percentTick = (value: number): string => `${fixed(value, 0)}%`

/** Seconds on an axis, with the places its step needs: `0.5 s`. */
export const secondsTick =
  (step: number) =>
  (value: number): string =>
    `${fixed(value, places(step))} s`

/** A bucket's token counts per provider and in all, for the tokens chart's tooltip. */
export const tokensTip = (history: Pick<History, "providers">, bucket: HistoryBucket): string =>
  [
    bucket.label,
    ...history.providers.map((provider, i) => `${providerTitle(provider)}: ${compact(bucket.tokens[i] ?? 0)}`),
    `Total: ${compact(bucket.tokens.reduce((sum, n) => sum + n, 0))}`,
  ].join("\n")

export const requestsTip = (bucket: HistoryBucket): string =>
  [bucket.label, `${grouped(bucket.requests)} answered`, `${grouped(bucket.failed)} failed`].join("\n")

/** Keep token and value totals together when inspecting either chart. */
export const usageTip = (history: History, bucket: HistoryBucket, byValue: boolean): string => {
  const value = priced(bucket.cost, bucket.unpriced ?? 0, bucket.requests)
  const total = compact(bucket.tokens.reduce((n, t) => n + t, 0))
  const details = [count(bucket.requests, "answer"), count(bucket.sessions, "session")].join(" · ")
  if (!byValue) return [tokensTip(history, bucket), value + " at API prices", details].join("\n")
  const providers =
    (bucket.unpriced ?? 0) === 0 && bucket.costs?.length === history.providers.length
      ? history.providers.map((provider, i) => providerTitle(provider) + " " + dollars(bucket.costs?.[i] ?? 0))
      : []
  return [bucket.label, ...providers, value + " at API prices", total + " tokens", details].join("\n")
}

export const reliabilityTip = (bucket: HistoryBucket): string =>
  `${bucket.label}\n${grouped(bucket.rescued)} saved by failover\n${grouped(bucket.failed)} failed`

/** The percentage of input read from cache, when recorded. */
export const cacheShare = (cached: number | undefined): string =>
  cached === undefined ? "No cache data" : `${fixed(cached * 100, 0)}% of input from cache`

export const cacheTip = (bucket: HistoryBucket): string => `${bucket.label}\n${cacheShare(bucket.cached)}`

export const firstByteTip = (bucket: HistoryBucket): string =>
  bucket.firstByte === undefined
    ? `${bucket.label}\nNo response timings`
    : `${bucket.label}\nMedian ${fixed(bucket.firstByte[0] / 1000, 2)} s\nSlowest 5% ${fixed(bucket.firstByte[1] / 1000, 2)} s`

/** A cell's level in the "When you work" grid: 0 for none, else 1 to 4. */
export type Level = 0 | 1 | 2 | 3 | 4

/**
 * The "When you work" grid's levels, as a contribution graph has them: 0
 * for an hour with no request, else 1 to 4 by where the hour ranks among
 * the busy ones, so a single burst does not wash every other hour out.
 * The busiest hours are 4; hours alike share a level.
 */
export const levels = (activity: ReadonlyArray<ReadonlyArray<number>>): ReadonlyArray<ReadonlyArray<Level>> => {
  // Ranked among the distinct counts, so many quiet hours alike can't share the peak's level.
  const busy = [...new Set(activity.flat().filter((n) => n > 0))]
  const level = (n: number): Level => {
    if (n <= 0) return 0
    const atMost = busy.filter((v) => v <= n).length
    const step = Math.max(1, Math.min(4, Math.ceil((4 * atMost) / busy.length)))
    return step === 1 ? 1 : step === 2 ? 2 : step === 3 ? 3 : 4
  }
  return activity.map((hours) => hours.map(level))
}

/** The levels beside the grid, from least to most. */
export const levelScale: ReadonlyArray<Level> = [0, 1, 2, 3, 4]

export const weekdays: ReadonlyArray<string> = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"]
const weekdayNames: ReadonlyArray<string> = [
  "Monday",
  "Tuesday",
  "Wednesday",
  "Thursday",
  "Friday",
  "Saturday",
  "Sunday",
]

/** The parts of a day, six hours each, for when most of the work falls. */
const dayParts: ReadonlyArray<string> = ["Nights", "Mornings", "Afternoons", "Evenings"]

/** A fact beside the grid: what it is, its figure, and a line under it. */
export interface RhythmFact {
  readonly title: string
  readonly value: string
  readonly note: string
}

const share = (part: number, whole: number): string => `${fixed(whole === 0 ? 0 : (part / whole) * 100, 0)}%`

/**
 * What the grid says in words: the busiest hour, the busiest day, the part
 * of the day most requests fall in, and the weekends' share. None when no
 * request was made.
 */
export const rhythm = (activity: ReadonlyArray<ReadonlyArray<number>>): ReadonlyArray<RhythmFact> => {
  const total = activity.flat().reduce((sum, n) => sum + n, 0)
  if (total === 0) return []
  let hour = { day: 0, hour: 0, n: -1 }
  activity.forEach((hours, day) =>
    hours.forEach((n, h) => {
      if (n > hour.n) hour = { day, hour: h, n }
    }),
  )
  const days = activity.map((hours) => hours.reduce((sum, n) => sum + n, 0))
  const day = days.reduce((best, n, i) => ((days[best] ?? 0) >= n ? best : i), 0)
  const parts = dayParts.map((_, part) =>
    activity.reduce((sum, hours) => sum + hours.slice(part * 6, part * 6 + 6).reduce((s, n) => s + n, 0), 0),
  )
  const part = parts.reduce((best, n, i) => ((parts[best] ?? 0) >= n ? best : i), 0)
  const weekend = (days[5] ?? 0) + (days[6] ?? 0)
  return [
    {
      title: "Busiest hour",
      value: `${weekdays[hour.day] ?? ""} ${hourOfDay(hour.hour)}`,
      note: count(hour.n, "request"),
    },
    { title: "Busiest day", value: weekdayNames[day] ?? "", note: `${share(days[day] ?? 0, total)} of requests` },
    { title: "Most active", value: dayParts[part] ?? "", note: `${share(parts[part] ?? 0, total)} of requests` },
    { title: "Weekends", value: share(weekend, total), note: "of requests" },
  ]
}

/** An activity cell as a time and the number of client requests answered. */
export const activityTip = (day: number, hour: number, n: number): string =>
  `${weekdays[day] ?? ""} ${hourOfDay(hour)} | ${grouped(n)} answered`

// The geometry of the drawn charts: curves through points, the runs a line
// breaks into at a gap, where columns stand in their buckets, and which
// labels fit beneath a chart.

/** A point in a chart's pixels. */
export type Point = readonly [x: number, y: number]

/** A straight line through the points. */
export const linearPath = (points: ReadonlyArray<Point>): string =>
  points.map(([x, y], i) => `${i === 0 ? "M" : "L"}${x},${y}`).join("")

const sign = (x: number): number => (x < 0 ? -1 : 1)

const at = (values: ReadonlyArray<number>, i: number): number => values[i] ?? 0

/**
 * A smooth curve through points rising left to right, that never overshoots
 * between them: d3's monotone-x cubic (Steffen's method), as Recharts drew.
 */
export const monotonePath = (points: ReadonlyArray<Point>): string => {
  const n = points.length
  if (n < 3) return linearPath(points)
  const x = points.map((p) => p[0])
  const y = points.map((p) => p[1])
  const secants = Array.from({ length: n - 1 }, (_, i) => {
    const h = at(x, i + 1) - at(x, i)
    return h === 0 ? 0 : (at(y, i + 1) - at(y, i)) / h
  })
  const tangents = Array.from({ length: n }, () => 0)
  for (let i = 1; i < n - 1; i++) {
    const h0 = at(x, i) - at(x, i - 1)
    const h1 = at(x, i + 1) - at(x, i)
    const s0 = at(secants, i - 1)
    const s1 = at(secants, i)
    const p = h0 + h1 === 0 ? 0 : (s0 * h1 + s1 * h0) / (h0 + h1)
    tangents[i] = (sign(s0) + sign(s1)) * Math.min(Math.abs(s0), Math.abs(s1), 0.5 * Math.abs(p)) || 0
  }
  tangents[0] = (3 * at(secants, 0) - at(tangents, 1)) / 2
  tangents[n - 1] = (3 * at(secants, n - 2) - at(tangents, n - 2)) / 2
  let path = `M${at(x, 0)},${at(y, 0)}`
  for (let i = 0; i < n - 1; i++) {
    const dx = (at(x, i + 1) - at(x, i)) / 3
    path += `C${at(x, i) + dx},${at(y, i) + dx * at(tangents, i)},${at(x, i + 1) - dx},${at(y, i + 1) - dx * at(tangents, i + 1)},${at(x, i + 1)},${at(y, i + 1)}`
  }
  return path
}

/** The indexes of each run of values with no gap, so a line breaks where a value is missing. */
export const runs = (values: ReadonlyArray<number | undefined>): ReadonlyArray<ReadonlyArray<number>> => {
  const out: Array<Array<number>> = []
  let run: Array<number> = []
  values.forEach((value, i) => {
    if (value === undefined) {
      if (run.length > 0) out.push(run)
      run = []
    } else run.push(i)
  })
  if (run.length > 0) out.push(run)
  return out
}

/** A column's left edge and width, in pixels. */
export interface Slot {
  readonly x: number
  readonly width: number
}

/** The gap between columns side by side in one bucket, in px. */
const BAR_GAP = 4

/**
 * Where each bucket's columns stand: buckets share the width evenly, a fifth
 * of each left empty at either side, and the rest holds one column (stacked)
 * or `series` side by side, 4px apart. Widths over a pixel are whole, as
 * Recharts drew them. `slot(bucket, series)`.
 */
export const columnSlots =
  (left: number, width: number, buckets: number, series: number, sideBySide: boolean) =>
  (bucket: number, part: number): Slot => {
    const band = buckets === 0 ? 0 : width / buckets
    const room = band * 0.6
    const k = sideBySide ? Math.max(1, series) : 1
    // Too narrow for the gaps: the bars touch rather than vanish.
    const gap = room - (k - 1) * BAR_GAP > 0 ? BAR_GAP : 0
    const raw = (room - (k - 1) * gap) / k
    const size = raw > 1 ? Math.floor(raw) : raw
    const total = size * k + (k - 1) * gap
    const start = left + bucket * band + (band - total) / 2
    return { x: start + (sideBySide ? part * (size + gap) : 0), width: size }
  }

/**
 * Which labels to show beneath a chart, by index: the first and the last
 * always, and those between in order wherever they clear the label before
 * and the last by `gap` px. `labels` are each label's center and width.
 */
export const fitLabels = (
  labels: ReadonlyArray<{ readonly x: number; readonly width: number }>,
  gap: number,
): ReadonlyArray<number> => {
  const last = labels.at(-1)
  const first = labels[0]
  if (first === undefined || last === undefined || labels.length === 1) return labels.map((_, i) => i)
  const end = last.x - last.width / 2
  const kept = [0]
  let edge = first.x + first.width / 2
  for (let i = 1; i < labels.length - 1; i++) {
    const label = labels[i]
    if (label === undefined) continue
    const left = label.x - label.width / 2
    const right = label.x + label.width / 2
    if (left >= edge + gap && right + gap <= end) {
      kept.push(i)
      edge = right
    }
  }
  kept.push(labels.length - 1)
  return kept
}

/** The index of the position nearest `x`, if any. */
export const nearest = (positions: ReadonlyArray<number>, x: number): number | undefined => {
  let best: number | undefined
  let distance = Number.POSITIVE_INFINITY
  positions.forEach((p, i) => {
    const d = Math.abs(p - x)
    if (d < distance) {
      distance = d
      best = i
    }
  })
  return best
}
