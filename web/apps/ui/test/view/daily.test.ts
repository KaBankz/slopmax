import { describe, expect, test } from "bun:test"
import { type Daily, History, PlanUsage, Totals } from "@slopmax/client"
import {
  calendar,
  dayName,
  feesReturned,
  feesView,
  nextRound,
  outlook,
  rates,
  records,
  yearAhead,
} from "../../src/view/daily.ts"
import { planComparison, usageStats } from "../../src/view/usage.ts"
import { fixtureDaily, quietHistory } from "../support/fixtures.ts"

const totals = (fields: Partial<ConstructorParameters<typeof Totals>[0]>) => new Totals({ ...Totals.zero, ...fields })

const history = (daily: Daily, fields: Partial<ConstructorParameters<typeof History>[0]> = {}) =>
  new History({
    ...quietHistory("all"),
    daily,
    total: totals({
      requests: daily.days.reduce((n, day) => n + day.requests, 0),
      input: daily.days.reduce((n, day) => n + day.tokens, 0),
      cost: daily.days.reduce((n, day) => n + day.cost, 0),
    }),
    ...fields,
  })

/** Fifty whole days, the first twenty at twice the rest, then a today just begun. */
const fifty = fixtureDaily("2026-11-15", 51, (i) => {
  const cost = i === 50 ? 5 : i < 20 ? 200 : 100
  return { tokens: cost * 1_000_000, requests: cost, cost, covered: cost, fees: 10 }
})

describe("averages and estimates", () => {
  test("a day, week, month and year, on average and at the recent pace", () => {
    const table = rates(fifty)
    expect(table?.groups).toEqual(["Average of all 50 days", "At the pace of the last 30"])
    expect(table?.rows.map((row) => row.title)).toEqual(["Day", "Week", "Month", "Year"])
    expect(table?.rows[0]?.cells).toEqual([
      { tokens: "140.0M", requests: "140", value: "$140.00" },
      { tokens: "100.0M", requests: "100", value: "$100.00" },
    ])
    expect(table?.rows[3]?.cells[1]).toEqual({ tokens: "36.5B", requests: "36,500", value: "$36,500" })
  })

  test("one group while the two are the same days, none before a whole day", () => {
    expect(rates(fixtureDaily("2026-11-15", 4, () => ({ cost: 1 })))?.groups).toEqual(["Average of 3 whole days"])
    expect(rates(fixtureDaily("2026-11-15", 2, () => ({ cost: 1 })))?.groups).toEqual(["Average of 1 whole day"])
    expect(rates(fixtureDaily("2026-11-15", 1, () => ({ cost: 1 })))).toBeUndefined()
  })
})

describe("what is ahead", () => {
  test("round figures step by 1, 2.5 and 5", () => {
    expect([0, 1, 65.7e9, 100, 240, 250, 25_919].map(nextRound)).toEqual([1, 2.5, 100e9, 250, 250, 500, 50_000])
  })

  test("a year on, the calendar year, and when the next milestones come", () => {
    expect(outlook(history(fifty), fifty).map(({ title, value, note }) => [title, value, note])).toEqual([
      ["Next 12 months at API prices", "$36,500", "36.5B tokens, at the average of the last 30 whole days"],
      ["2026 by Dec 31", "$11,005", "$7,005 and 7.0B tokens so far"],
      // January 4th is today: 7.005B at 100M a day, then $7,005 at $100.
      ["Next token milestone", "10B", "Around Feb 3, 2027"],
      ["Next value milestone", "$10k", "Around Feb 3, 2027"],
    ])
    const idle = fixtureDaily("2026-11-15", 50, (i) => (i === 0 ? { tokens: 9, cost: 1, requests: 1 } : {}))
    expect(outlook(history(idle), idle)[2]?.note).toBe("Years away at this pace")
  })

  test("the year ahead runs on from today at the pace", () => {
    const view = yearAhead(fifty)
    expect(view?.soFar[50]).toBe(7_005)
    expect(view?.ahead.slice(0, 50).every((value) => value === undefined)).toBe(true)
    expect(view?.ahead[50]).toBe(7_005)
    expect(view?.ahead.at(-1)).toBe(7_005 + 36_500)
    expect(view?.steps.at(-1)).toBe(50 + 365)
    expect(view?.steps.length).toBe(view?.tips.length ?? -1)
    expect(view?.labels.slice(0, 2)).toEqual([
      { step: 16, label: "Dec" },
      { step: 47, label: "Jan 2027" },
    ])
  })
})

describe("a long ledger", () => {
  test("names quarters on the year ahead, each January with its year", () => {
    const long = fixtureDaily("2025-11-26", 400, () => ({ cost: 1, requests: 1 }))
    expect(yearAhead(long)?.labels.map((label) => label.label)).toEqual([
      "Jan 2026",
      "Apr",
      "Jul",
      "Oct",
      "Jan 2027",
      "Apr",
      "Jul",
      "Oct",
    ])
  })
})

describe("subscriptions against API prices", () => {
  test("value and fees add up day by day to one multiple", () => {
    const view = feesView(history(fifty), fifty)
    expect(view?.multiple).toBe("13.7×")
    expect(view?.facts.map((fact) => fact.value)).toEqual(["$7,005", "$510.00", "$6,495", "3.0 days"])
    expect(view?.tips[1]).toBe("Nov 16, 2026\n$400.00 at API prices\n$20.00 in fees\n20.0×")
  })

  test("a multiple with answers left unpriced is a floor", () => {
    expect(feesReturned(100, 10, 0)).toBe("10.0×")
    expect(feesReturned(100, 10, 3)).toBe("10.0×+")
    expect(feesReturned(0, 10, 3)).toBe("—")
    expect(feesReturned(100, undefined, 0)).toBe("—")
    expect(feesReturned(100, 0, 0)).toBe("—")
  })

  test("nothing to compare without a known fee", () => {
    const free = fixtureDaily("2026-11-15", 3, () => ({ cost: 1, covered: 1 }))
    expect(feesView(history(free), free)).toBeUndefined()
  })

  test("the plans table goes by the fees so far on a long range", () => {
    const plans = [
      new PlanUsage({
        name: "a",
        provider: "claude",
        monthlyFee: 20,
        fees: 40,
        totals: totals({ requests: 9, cost: 400 }),
      }),
    ]
    expect(planComparison(history(fifty, { plans }))).toMatchObject({ fee: "$40.00", multiple: "10.0×" })
  })
})

describe("records and the calendar", () => {
  test("the best days, the streaks, and what the output and the cache come to", () => {
    const total = totals({ requests: 1, output: 12_000_000, cost: 100 })
    const shown = records(history(fifty, { total, cacheSaved: 300 }), fifty)
    expect(shown.map(({ title, value, note }) => [title, value, note])).toEqual([
      ["Most tokens in a day", "200.0M", "Nov 15, 2026, 200 answers"],
      ["Most value in a day", "$200.00", "Nov 15, 2026"],
      ["Active days", "51 of 51", "Since Nov 15, 2026"],
      ["Longest streak", "18 days", "12 days and counting"],
      ["Output, in novels", "≈100", "12.0M tokens at 90,000 words a book"],
      ["Without caching", "$400.00", "Cache reads took 75% off at API prices"],
    ])
  })

  test("weeks begin on Monday, with nothing before the first day or after today", () => {
    // November 15th 2026 is a Sunday.
    const { weeks } = calendar(fifty, "tokens")
    expect(weeks[0]?.days.map((day) => day !== undefined)).toEqual([false, false, false, false, false, false, true])
    expect(weeks.flatMap((week) => week.days).filter((day) => day !== undefined)).toHaveLength(51)
    expect(weeks[0]?.days[6]?.level).toBe(4)
    expect(weeks[0]?.days[6]?.tip).toBe("Nov 15, 2026\n200.0M tokens\n200 answers\n$200.00 at API prices")
    expect(weeks.map((week) => week.month).filter((month) => month !== "")).toEqual(["Nov", "Dec", "Jan"])
  })

  test("days are named across a new year", () => {
    expect(dayName("2026-11-15", 47, true)).toBe("Jan 1, 2027")
  })
})

describe("the month's pace", () => {
  test("reads the days of a range whose buckets are weeks", () => {
    expect(usageStats(history(fifty, { grain: "week" }))[3]?.value).toBe("$3,000")
  })
})
