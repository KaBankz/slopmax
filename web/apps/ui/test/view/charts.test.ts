import { describe, expect, test } from "bun:test"
import { HistoryBucket } from "@slopmax/client"
import {
  activityTip,
  axis,
  cacheAxis,
  cacheTip,
  columnSlots,
  firstByteTip,
  fitLabels,
  labelEvery,
  levels,
  linearPath,
  monotonePath,
  inProgress,
  moneyAxis,
  moneyTick,
  nearest,
  places,
  requestsTip,
  rhythm,
  runs,
  secondsTick,
  tickValues,
  tokensTick,
  tokensTip,
  zeroAxis,
} from "../../src/view/charts.ts"

const bucket = (fields: Partial<ConstructorParameters<typeof HistoryBucket>[0]> = {}) =>
  new HistoryBucket({
    label: "Oct 31",
    tokens: [],
    requests: 0,
    failed: 0,
    rescued: 0,
    sessions: 0,
    cost: 0,
    ...fields,
  })

describe("value axes", () => {
  test("end on round values, three to five steps of 1, 2, 2.5 or 5 times a power of ten", () => {
    expect(axis(9, 1)).toEqual({ top: 10, ticks: 6 })
    expect(axis(47, 1)).toEqual({ top: 50, ticks: 6 })
    expect(axis(1_234, 1)).toEqual({ top: 1_250, ticks: 6 })
    expect(axis(0.37, 0.01)).toEqual({ top: 0.4, ticks: 5 })
    // Whole counts never get half steps.
    expect(axis(3, 1)).toEqual({ top: 3, ticks: 4 })
    // Nothing to show still draws a small axis.
    expect(axis(0, 1)).toEqual({ top: 3, ticks: 4 })
    expect(tickValues(zeroAxis(9, 1))).toEqual([0, 2, 4, 6, 8, 10])
  })

  test("ticks keep the places their steps need", () => {
    expect(places(5)).toBe(0)
    expect(places(0.5)).toBe(1)
    expect(places(0.25)).toBe(2)
    expect(secondsTick(0.5)(1.5)).toBe("1.5 s")
    expect(secondsTick(1)(2)).toBe("2 s")
    expect(tokensTick(2_000_000)).toBe("2M")
    expect(tokensTick(2_500_000)).toBe("2.5M")
    expect(moneyTick(5)).toBe("$5")
    expect(moneyTick(2.5)).toBe("$2.50")
  })

  test("the cache axis ends at 100% and starts low enough to hold the lowest value", () => {
    expect(cacheAxis([95, 97])).toEqual({ bottom: 90, top: 100, ticks: 3 })
    expect(cacheAxis([86, 92])).toEqual({ bottom: 80, top: 100, ticks: 3 })
    expect(cacheAxis([60])).toEqual({ bottom: 50, top: 100, ticks: 3 })
    expect(cacheAxis([20])).toEqual({ bottom: 0, top: 100, ticks: 3 })
  })

  test("bucket labels thin out on long ranges", () => {
    expect(labelEvery("today")).toBe(3)
    expect(labelEvery("7d")).toBe(1)
    expect(labelEvery("30d")).toBe(5)
    expect(labelEvery("90d", 90)).toBe(13)
    expect(labelEvery("all", 3)).toBe(1)
  })
})

describe("long axes", () => {
  test("dollars read in thousands once there are some", () => {
    expect(moneyAxis(25_000)).toBe("$25k")
    expect(moneyAxis(2_500)).toBe("$2.5k")
    expect(moneyAxis(500)).toBe("$500")
  })

  test("a history says what its last bucket covers, older daemons by range", () => {
    expect(inProgress({ range: "today" })).toBe("Current hour in progress")
    expect(inProgress({ range: "30d" })).toBe("Today in progress")
    expect(inProgress({ range: "all", grain: "week" })).toBe("This week in progress")
  })
})

describe("tooltips", () => {
  test("say each bucket's figures", () => {
    expect(requestsTip(bucket({ requests: 12, failed: 2 }))).toBe("Oct 31\n12 answered\n2 failed")
    expect(requestsTip(bucket({ requests: 1 }))).toBe("Oct 31\n1 answered\n0 failed")
    expect(cacheTip(bucket({ cached: 0.864 }))).toBe("Oct 31\n86% of input from cache")
    expect(cacheTip(bucket())).toBe("Oct 31\nNo cache data")
    expect(firstByteTip(bucket({ firstByte: [840, 3_125] }))).toBe("Oct 31\nMedian 0.84 s\nSlowest 5% 3.12 s")
    expect(firstByteTip(bucket())).toBe("Oct 31\nNo response timings")
    expect(tokensTip({ providers: ["claude", "codex"] }, bucket({ tokens: [30_900_000, 11_100_000] }))).toBe(
      "Oct 31\nClaude: 30.9M\nChatGPT: 11.1M\nTotal: 42.0M",
    )
  })
})

describe("when you work", () => {
  test("levels each hour by where it ranks among the busy ones, as a contribution graph does", () => {
    expect(levels([[0, 1, 2, 3, 4, 100]])).toEqual([[0, 1, 2, 3, 4, 4]])
    // One burst does not wash the rest out, and hours alike share a level.
    expect(levels([[5, 5, 5, 0]])).toEqual([[4, 4, 4, 0]])
    expect(levels([[0, 0]])).toEqual([[0, 0]])
    // Many quiet hours alike stay below the one busy hour.
    expect(levels([[1, 1, 1, 1, 1, 1, 1, 1, 1, 25]])).toEqual([[2, 2, 2, 2, 2, 2, 2, 2, 2, 4]])
  })

  test("says when the work falls, in words", () => {
    const week = Array.from({ length: 7 }, (_, day) =>
      Array.from({ length: 24 }, (_hour, hour) => (day === 1 && hour === 20 ? 9 : day === 5 && hour === 3 ? 1 : 0)),
    )
    expect(rhythm(week)).toEqual([
      { title: "Busiest hour", value: "Tue 20:00", note: "9 requests" },
      { title: "Busiest day", value: "Tuesday", note: "90% of requests" },
      { title: "Most active", value: "Evenings", note: "90% of requests" },
      { title: "Weekends", value: "10%", note: "of requests" },
    ])
    expect(rhythm([[0, 0]])).toEqual([])
    expect(activityTip(1, 9, 1)).toBe("Tue 09:00 | 1 answered")
  })
})

describe("chart geometry", () => {
  test("a monotone curve passes through every point and never overshoots a flat stretch", () => {
    const path = monotonePath([
      [0, 10],
      [10, 0],
      [20, 0],
      [30, 5],
    ])
    expect(path.startsWith("M0,10C")).toBe(true)
    for (const end of ["10,0", "20,0", "30,5"]) expect(path).toContain(`,${end}`)
    // Between two equal values the tangents are flat, so the curve stays on them.
    const flat = path.split("C")[2]?.split(",").map(Number) ?? []
    expect(flat[1]).toBe(0)
    expect(flat[3]).toBe(0)
    expect(
      monotonePath([
        [0, 1],
        [5, 2],
      ]),
    ).toBe(
      linearPath([
        [0, 1],
        [5, 2],
      ]),
    )
    expect(
      linearPath([
        [0, 1],
        [5, 2],
      ]),
    ).toBe("M0,1L5,2")
  })

  test("a line breaks where a value is missing", () => {
    expect(runs([1, 2, undefined, 3, undefined, undefined, 4, 5])).toEqual([[0, 1], [3], [6, 7]])
    expect(runs([undefined])).toEqual([])
  })

  test("columns stand in the middle three fifths of their bucket, side by side 4px apart", () => {
    const stacked = columnSlots(0, 100, 2, 2, false)
    expect(stacked(0, 1)).toEqual({ x: 10, width: 30 })
    expect(stacked(1, 0)).toEqual({ x: 60, width: 30 })
    const grouped = columnSlots(0, 100, 2, 2, true)
    expect(grouped(0, 0)).toEqual({ x: 10, width: 13 })
    expect(grouped(0, 1)).toEqual({ x: 27, width: 13 })
    expect(columnSlots(0, 100, 0, 1, false)(0, 0).width).toBe(0)
    // Thirty days in 200px leave 4px a bucket: the gap goes, not the bars.
    const narrow = columnSlots(0, 200, 30, 2, true)
    expect(narrow(0, 0).width).toBeCloseTo(2)
    expect(narrow(0, 1).x).toBeCloseTo(narrow(0, 0).x + 2)
  })

  test("labels keep the first and last and drop those that would crowd", () => {
    const labels = [0, 10, 20, 30, 40, 50].map((x) => ({ x, width: 8 }))
    expect(fitLabels(labels, 5)).toEqual([0, 2, 5])
    expect(fitLabels([{ x: 0, width: 50 }], 5)).toEqual([0])
    expect(fitLabels([], 5)).toEqual([])
  })

  test("the pointer picks the nearest bucket", () => {
    expect(nearest([10, 30, 50], 38)).toBe(1)
    expect(nearest([10, 30, 50], 41)).toBe(2)
    expect(nearest([], 4)).toBeUndefined()
  })
})
