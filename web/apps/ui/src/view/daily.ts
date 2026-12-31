// What a long range's days say: the averages and estimates by day, week,
// month and year, where the recent pace leads, what the subscriptions gave
// for their fees, the records, and the calendar of days. The daemon counts
// the days and the pace (`History.daily`); this puts them in words and on
// axes. Pure.
import type { Daily, DailyRate, DayTotals, History } from "@slopmax/client"
import { compact, fixed, grouped } from "@slopmax/client/format"
import { DateTime } from "effect"
import { type Level, levels } from "./charts.ts"
import type { Stat, UsageMetric } from "./usage.ts"
import { count, dollars } from "./words.ts"

/** A local day of the ledger, `days` after `since`, held at UTC midnight: only its date is read. */
const dayAfter = (since: string, days: number): DateTime.Utc =>
  DateTime.add(DateTime.makeUnsafe(`${since}T00:00:00Z`), { days })

const named = (day: DateTime.Utc, options: Intl.DateTimeFormatOptions): string =>
  DateTime.formatUtc(day, { locale: "en-US", ...options })

/** `Nov 15`, or `Nov 15, 2027` where the year must be told. */
export const dayName = (since: string, days: number, year = false): string =>
  named(dayAfter(since, days), { month: "short", day: "numeric", ...(year ? { year: "numeric" } : {}) })

/** Known dollars, with the `+` that marks answers without a price left out. */
const worth = (cost: number, unpriced: number): string => dollars(cost) + (unpriced > 0 ? "+" : "")

/** Value for each dollar of fees so far: a floor, marked `+`, while some answers have no price. */
export const feesReturned = (value: number, fees: number | undefined, unpriced: number): string =>
  fees === undefined || fees <= 0 || (value <= 0 && unpriced > 0)
    ? "—"
    : `${fixed(value / fees, 1)}×${unpriced > 0 ? "+" : ""}`

// --- Averages and estimates -----------------------------------------------------------------

const spans = [
  { title: "Day", days: 1 },
  { title: "Week", days: 7 },
  { title: "Month", note: "30 days", days: 30 },
  { title: "Year", note: "365 days", days: 365 },
] as const

/** A rate over one span. */
export interface RateCell {
  readonly tokens: string
  readonly requests: string
  readonly value: string
}

export interface RatesTable {
  readonly groups: ReadonlyArray<string>
  readonly rows: ReadonlyArray<{
    readonly title: string
    readonly note?: string
    readonly cells: ReadonlyArray<RateCell>
  }>
}

/** A rate over `days` of it. */
const over = (rate: DailyRate, days: number): RateCell => ({
  tokens: compact(rate.tokens * days),
  requests: grouped(Math.round(rate.requests * days)),
  value: worth(rate.cost * days, rate.unpriced),
})

/**
 * What a day, a week, a month and a year come to: on average over every
 * whole day, and at the recent pace once that is another figure. Nothing
 * before a whole day.
 */
export const rates = (daily: Daily): RatesTable | undefined => {
  const { average, pace } = daily
  if (average === undefined || pace === undefined) return undefined
  const both = average.days > pace.days
  const kinds = both ? [average, pace] : [pace]
  return {
    groups: both
      ? [`Average of all ${grouped(average.days)} days`, `At the pace of the last ${pace.days}`]
      : [`Average of ${count(pace.days, "whole day")}`],
    rows: spans.map(({ days, ...span }) => ({ ...span, cells: kinds.map((rate) => over(rate, days)) })),
  }
}

// --- What is ahead --------------------------------------------------------------------------

/** The next round figure past `total`: 1, 2.5 or 5 times a power of ten. */
export const nextRound = (total: number): number => {
  const power = 10 ** Math.floor(Math.log10(Math.max(1, total)))
  return [1, 2.5, 5, 10].map((step) => step * power).find((round) => round > total) ?? 10 * power
}

/** Milestones further off than this say little. */
const farthest = 3 * 365

const milestone = (daily: Daily, title: string, total: number, perDay: number, say: (n: number) => string): Stat => {
  const next = nextRound(total)
  const days = perDay > 0 ? Math.ceil((next - total) / perDay) : Number.POSITIVE_INFINITY
  return {
    title,
    value: say(next),
    note:
      days > farthest
        ? "Years away at this pace"
        : `Around ${dayName(daily.since, daily.days.length - 1 + days, true)}`,
  }
}

const round = (n: number): string => compact(n).replace(/\.0(?=\D)/, "")

/** Where the pace leads: a year on, the calendar year's end, and the next round totals. */
export const outlook = (history: History, daily: Daily): ReadonlyArray<Stat> => {
  const { pace, year } = daily
  if (pace === undefined || year === undefined) return []
  const { total } = history
  return [
    {
      title: "Next 12 months at API prices",
      value: worth(pace.cost * 365, pace.unpriced),
      note: `${compact(pace.tokens * 365)} tokens, at the average of the last ${count(pace.days, "whole day")}`,
    },
    {
      title: `${year.year} by Dec 31`,
      value: worth(year.projectedCost, year.unpriced),
      note: `${worth(year.cost, year.unpriced)} and ${compact(year.tokens)} tokens so far`,
    },
    milestone(daily, "Next token milestone", total.tokens, pace.tokens, round),
    milestone(daily, "Next value milestone", total.cost, pace.cost, (n) => `$${round(n)}`),
  ]
}

/** One line's values at each point of a chart, and the words and names beneath. */
export interface GrowthView {
  /** Each point's day, counted from the first. */
  readonly steps: ReadonlyArray<number>
  readonly labels: ReadonlyArray<{ readonly step: number; readonly label: string }>
  readonly tips: ReadonlyArray<string>
}

/** `pick` of each day added up, day by day. */
const adding = (days: ReadonlyArray<DayTotals>, pick: (day: DayTotals) => number): ReadonlyArray<number> => {
  let sum = 0
  return days.map((day) => (sum += pick(day)))
}

/** Up to about seven days named, evenly apart. */
const evenly = (since: string, days: number): GrowthView["labels"] => {
  const every = Math.max(1, Math.ceil(days / 7))
  return Array.from({ length: Math.ceil(days / every) }, (_, i) => ({
    step: i * every,
    label: dayName(since, i * every),
  }))
}

/** The value so far, then a year at the recent pace. */
export const yearAhead = (
  daily: Daily,
):
  | (GrowthView & {
      readonly soFar: ReadonlyArray<number | undefined>
      readonly ahead: ReadonlyArray<number | undefined>
    })
  | undefined => {
  const { pace, since } = daily
  if (pace === undefined || pace.cost <= 0) return undefined
  const past = adding(daily.days, (day) => day.cost)
  const today = past.length - 1
  const total = past[today] ?? 0
  // A point a week is enough for a straight line; the last is a year on.
  const weeks = Array.from({ length: 53 }, (_, i) => (i === 52 ? 365 : (i + 1) * 7))
  const future = weeks.map((days) => total + pace.cost * days)
  const steps = [...past.keys(), ...weeks.map((days) => today + days)]
  const end = steps.at(-1) ?? 0
  const labels: Array<{ step: number; label: string }> = []
  // Past some 16 months, quarters are named, so each January keeps its year.
  const every = end > 500 ? 3 : 1
  for (let step = 0; step <= end; step++) {
    const day = dayAfter(since, step)
    const month = DateTime.getPartUtc(day, "month")
    if (DateTime.getPartUtc(day, "day") !== 1 || (month - 1) % every !== 0) continue
    const january = month === 1
    labels.push({ step, label: named(day, january ? { month: "short", year: "numeric" } : { month: "short" }) })
  }
  return {
    steps,
    labels,
    soFar: [...past, ...weeks.map(() => undefined)],
    ahead: [...past.map((value, i) => (i === today ? value : undefined)), ...future],
    tips: [
      ...past.map((value, i) => `${dayName(since, i, true)}\n${dollars(value)} at API prices so far`),
      ...weeks.map((days, i) => `${dayName(since, today + days, true)}\n${dollars(future[i] ?? 0)} at this pace`),
    ],
  }
}

// --- The subscriptions ----------------------------------------------------------------------

export interface FeesView extends GrowthView {
  readonly value: ReadonlyArray<number>
  readonly fees: ReadonlyArray<number>
  /** `29.4×`. */
  readonly multiple: string
  readonly facts: ReadonlyArray<{ readonly title: string; readonly value: string }>
}

/** A span of days in words, down to hours: `1.2 days`, `7 hours`. */
const spanWords = (days: number): string => {
  if (days >= 1) return days >= 10 ? `${Math.round(days)} days` : `${fixed(days, 1)} days`
  return count(Math.max(1, Math.round(days * 24)), "hour")
}

/** What the current subscriptions answered at API prices beside what their plans cost, adding up. */
export const feesView = (history: History, daily: Daily): FeesView | undefined => {
  const value = adding(daily.days, (day) => day.covered)
  const fees = adding(daily.days, (day) => day.fees)
  const gave = value.at(-1) ?? 0
  const paid = fees.at(-1) ?? 0
  if (paid <= 0 || gave <= 0) return undefined
  const unpriced = (history.plans ?? []).reduce((n, plan) => n + plan.totals.unpriced, 0)
  // A month's fees at today's plans, against what a recent whole day gives.
  const recent = daily.days.slice(0, -1).slice(-(daily.pace?.days ?? 0))
  const perDay = recent.reduce((sum, day) => sum + day.covered, 0) / Math.max(1, recent.length)
  const month = (daily.days.at(-1)?.fees ?? 0) * 30
  return {
    steps: [...value.keys()],
    labels: evenly(daily.since, value.length),
    tips: value.map((sum, i) =>
      [
        dayName(daily.since, i, true),
        `${dollars(sum)} at API prices`,
        `${dollars(fees[i] ?? 0)} in fees`,
        feesReturned(sum, fees[i], 0),
      ].join("\n"),
    ),
    value,
    fees,
    multiple: feesReturned(gave, paid, unpriced),
    facts: [
      { title: "API value", value: worth(gave, unpriced) },
      { title: "Plan fees", value: dollars(paid) },
      { title: gave >= paid ? "Ahead by" : "Behind by", value: worth(Math.abs(gave - paid), unpriced) },
      ...(perDay > 0 ? [{ title: "A month of fees pays off in", value: spanWords(month / perDay) }] : []),
    ],
  }
}

// --- Records --------------------------------------------------------------------------------

/** The day `pick` was highest, the first of equals; none when it never rose above zero. */
const best = (days: ReadonlyArray<DayTotals>, pick: (day: DayTotals) => number) => {
  let at = -1
  days.forEach((day, i) => {
    if (pick(day) > (at < 0 ? 0 : pick(days[at] ?? day))) at = i
  })
  const day = days[at]
  return day === undefined ? undefined : { at, day }
}

/** Words to a token of English, and to a novel, about. */
const wordsPerToken = 0.75
const wordsPerNovel = 90_000

/** The figures worth bragging about. */
export const records = (history: History, daily: Daily): ReadonlyArray<Stat> => {
  const { total, cacheSaved } = history
  const busiest = best(daily.days, (day) => day.tokens)
  const dearest = best(daily.days, (day) => day.cost)
  const novels = (total.output * wordsPerToken) / wordsPerNovel
  return [
    ...(busiest === undefined
      ? []
      : [
          {
            title: "Most tokens in a day",
            value: compact(busiest.day.tokens),
            note: `${dayName(daily.since, busiest.at, true)}, ${count(busiest.day.requests, "answer")}`,
          },
        ]),
    ...(dearest === undefined
      ? []
      : [
          {
            title: "Most value in a day",
            value: worth(dearest.day.cost, dearest.day.unpriced),
            note: dayName(daily.since, dearest.at, true),
          },
        ]),
    {
      title: "Active days",
      value: `${grouped(daily.activeDays)} of ${grouped(daily.days.length)}`,
      note: `Since ${dayName(daily.since, 0, true)}`,
    },
    {
      title: "Longest streak",
      value: count(daily.longestStreak, "day"),
      note: daily.streak === 0 ? "None under way" : `${count(daily.streak, "day")} and counting`,
    },
    ...(novels >= 1
      ? [
          {
            title: "Output, in novels",
            value: `≈${grouped(Math.round(novels))}`,
            note: `${compact(total.output)} tokens at ${grouped(wordsPerNovel)} words a book`,
          },
        ]
      : []),
    ...(cacheSaved > 0
      ? [
          {
            title: "Without caching",
            value: worth(total.cost + cacheSaved, total.unpriced),
            note: `Cache reads took ${fixed((cacheSaved / (total.cost + cacheSaved)) * 100, 0)}% off at API prices`,
          },
        ]
      : []),
  ]
}

// --- The calendar ---------------------------------------------------------------------------

export interface CalendarDay {
  readonly level: Level
  readonly tip: string
}

export interface CalendarView {
  readonly weeks: ReadonlyArray<{
    readonly key: number
    /** The month's name above its first week. */
    readonly month: string
    /** Monday first; `undefined` before the first day and after today. */
    readonly days: ReadonlyArray<CalendarDay | undefined>
  }>
}

/** Every day in weeks, leveled among its peers by the measure the page is showing. */
export const calendar = (daily: Daily, metric: UsageMetric): CalendarView => {
  const amount = (day: DayTotals): number =>
    metric === "tokens" ? day.tokens : metric === "requests" ? day.requests : day.cost
  const level = levels([daily.days.map(amount)])[0] ?? []
  // Sunday is 0; weeks here begin on Monday.
  const lead = (DateTime.getPartUtc(dayAfter(daily.since, 0), "weekDay") + 6) % 7
  const total = Math.ceil((lead + daily.days.length) / 7)
  const monthOf = (at: number) => named(dayAfter(daily.since, at), { month: "short" })
  let shown = ""
  const weeks = Array.from({ length: total }, (_, week) => {
    const days = Array.from({ length: 7 }, (_day, weekday): CalendarDay | undefined => {
      const at = week * 7 + weekday - lead
      const day = daily.days[at]
      if (at < 0 || day === undefined) return undefined
      return {
        level: level[at] ?? 0,
        tip: [
          dayName(daily.since, at, true),
          `${compact(day.tokens)} tokens`,
          count(day.requests, "answer"),
          `${worth(day.cost, day.unpriced)} at API prices`,
        ].join("\n"),
      }
    })
    // Named by the week's last day, so a month's name sits over the week it begins in.
    const month = monthOf(Math.min(week * 7 + 6 - lead, daily.days.length - 1))
    const name = month === shown ? "" : month
    shown = month
    return { key: week, month: name, days }
  })
  // Two names a week apart would run into each other: the first gives way.
  return {
    weeks: weeks.map((week, i) =>
      week.month !== "" && (weeks[i + 1]?.month ?? "") !== "" ? { ...week, month: "" } : week,
    ),
  }
}
