// What the Usage and Performance pages say about a
// history: the figures across the top with
// their trend lines, the tables, and the token mix. The history is the
// ledger's own shape (`GET /history`).
import {
  agentFacts,
  History,
  HistoryBucket,
  type LeftAccount,
  matchesAny,
  type PlanUsage,
  providerFacts,
  type ProviderId,
  type Summary,
  Totals,
} from "@slopmax/client"
import { compact, fixed, grouped, hourShifted, providerTitle } from "@slopmax/client/format"
import { DateTime } from "effect"
import { feesReturned } from "./daily.ts"
import { cacheShare, type SparkPoint } from "./charts.ts"
import { count, dollars, priced } from "./words.ts"

/**
 * A history as the daemon counts it, read on this page's clock: its hours
 * (`09:00` on the daemon's clock) as `zone` reads them at `at`, and the week's
 * activity moved by the nearest whole hour. Nothing moves on the daemon's own
 * machine, or with a daemon too old to say its offset.
 */
export const historyHere = (history: History, at: DateTime.DateTime, zone: DateTime.TimeZone): History => {
  const theirs = history.utcOffset
  const ours = DateTime.zonedOffset(DateTime.setZone(at, zone)) / 60_000
  const shift = theirs === undefined ? 0 : Math.round(ours - theirs / 60)
  const buckets = history.buckets.map((bucket) => {
    const hour = /^(\d{2}):00$/.exec(bucket.label)?.[1]
    return hour === undefined ? bucket : new HistoryBucket({ ...bucket, label: hourShifted(Number(hour), shift) })
  })
  const hours = Math.round(shift / 60)
  const activity = Array.from({ length: 7 }, () => Array.from({ length: 24 }, () => 0))
  history.activity.slice(0, 7).forEach((row, day) =>
    row.slice(0, 24).forEach((n, hour) => {
      const cell = (((day * 24 + hour + hours) % 168) + 168) % 168
      const target = activity[Math.floor(cell / 24)]
      if (target !== undefined) target[cell % 24] = (target[cell % 24] ?? 0) + n
    }),
  )
  return new History({ ...history, buckets, activity })
}

/** How a figure moved since the span before. */
export interface Change {
  /** `12.0%`, by how much either way. */
  readonly text: string
  readonly direction: "up" | "down" | "flat"
  /** Against what, in short: `w/w`, `vs yesterday`. */
  readonly versus: string
  /** `1,204 yesterday by this hour`. */
  readonly tip: string
}

/** A figure's line over its buckets, in one of the trend colors. */
export interface Trend {
  readonly series: 1 | 2 | 3 | 4
  readonly points: ReadonlyArray<SparkPoint>
}

/** A figure with its caption, how it moved when there is a span before to tell, and its trend. */
export interface Stat {
  readonly title: string
  readonly value: string
  readonly note: string
  readonly change?: Change
  readonly trend?: Trend
}

/** What the span before a range is called: `yesterday by this hour`, `in the previous 7 days`. */
const before = (history: History): string =>
  history.range === "today" ? "yesterday by this hour" : "in the previous 7 days"

/** The span before a range, in short. */
const versus = (history: History): string => (history.range === "today" ? "vs yesterday" : "vs prior 7 days")

/** How `now` moved from `then`; nothing when there was nothing then to move from. */
export const change = (now: number, then: number, said: string, when: string, against: string): Change | undefined => {
  if (then <= 0) return undefined
  const percent = ((now - then) / then) * 100
  const flat = Math.abs(percent) < 0.05
  return {
    text: `${fixed(flat ? 0 : Math.abs(percent), 1)}%`,
    direction: flat ? "flat" : percent > 0 ? "up" : "down",
    versus: against,
    tip: `${said} ${when}`,
  }
}

/** A stat with its change from the span before, when the history has one. */
const moved = (
  stat: Stat,
  history: History,
  pick: (totals: History["total"]) => number,
  say: (n: number) => string,
) => {
  const previous = history.previous
  if (previous === undefined) return stat
  const changed = change(
    pick(history.total),
    pick(previous.total),
    say(pick(previous.total)),
    before(history),
    versus(history),
  )
  return changed === undefined ? stat : { ...stat, change: changed }
}

/** Price changes need complete coverage in both periods. */
const movedPrice = (stat: Stat, history: History): Stat =>
  history.total.unpriced > 0 || (history.previous?.total.unpriced ?? 0) > 0
    ? stat
    : moved(stat, history, (total) => total.cost, dollars)

/** Every token a bucket moved. */
const bucketTokens = (bucket: HistoryBucket): number => bucket.tokens.reduce((sum, n) => sum + n, 0)

/** A figure's trend over `buckets`: a point each, its tooltip the bucket and the figure in words. */
const trend = (
  buckets: ReadonlyArray<HistoryBucket>,
  series: Trend["series"],
  pick: (bucket: HistoryBucket) => number | undefined,
  say: (n: number) => string,
): Trend => {
  const points = buckets.map((bucket) => {
    const value = pick(bucket)
    return { label: bucket.label, value, tip: value === undefined ? bucket.label : `${bucket.label}\n${say(value)}` }
  })
  // A measure with nothing to measure at either end (a rate before the
  // first request) starts and stops where it has values, rather than
  // leaving the card's width empty.
  const first = points.findIndex((point) => point.value !== undefined)
  const last = points.findLastIndex((point) => point.value !== undefined)
  return { series, points: first < 0 ? [] : points.slice(first, last + 1) }
}

/** Whether a history has nothing in it. */
export const isQuiet = (history: History): boolean => history.total.requests === 0 && history.total.failed === 0

/** The estimated cost at model API rates, with any gaps in pricing made visible. */
export const apiPriceValue = "Value at API prices"

const costNote = (total: Totals): string =>
  total.unpriced > 0
    ? `${count(total.unpriced, "answer")} missing prices`
    : total.requests === 0
      ? "No answered requests"
      : "Pay-as-you-go equivalent"

export const requestTotal = (totals: Pick<Totals, "requests" | "failed">): number => totals.requests + totals.failed

const successPercent = (totals: Pick<Totals, "requests" | "failed">): number | undefined => {
  const requests = requestTotal(totals)
  return requests === 0 ? undefined : (totals.requests / requests) * 100
}

/** Keep a recorded success or failure visible when rounding near 0% or 100%. */
const successLabel = (value: number): string =>
  value > 0 && value < 0.05 ? "<0.1%" : value < 100 && value >= 99.95 ? ">99.9%" : `${fixed(value, 1)}%`

/** The percentage-point change in success across matched ledger periods. */
const successChange = (history: History, rate: number | undefined): Change | undefined => {
  const previous = history.previous?.total
  const priorRate = previous === undefined ? undefined : successPercent(previous)
  if (rate === undefined || priorRate === undefined) return undefined
  const points = rate - priorRate
  return Math.abs(points) < 0.05
    ? undefined
    : {
        text: `${fixed(Math.abs(points), 1)} points`,
        direction: points > 0 ? "up" : "down",
        versus: versus(history),
        tip: `${successLabel(priorRate)} ${before(history)}`,
      }
}

export const usageMetrics = ["tokens", "requests", "value"] as const
export type UsageMetric = (typeof usageMetrics)[number]

/** The selected measure in the preceding span, when the ledger can compare it. */
export const previousMetric = (history: History, metric: UsageMetric): string | undefined => {
  const total = history.previous?.total
  if (total === undefined) return undefined
  if (metric === "value" && (total.unpriced > 0 || history.total.unpriced > 0)) return undefined
  const value =
    metric === "tokens"
      ? `${compact(total.tokens)} tokens`
      : metric === "requests"
        ? count(total.requests, "answered request")
        : `${dollars(total.cost)} at API prices`
  return `For comparison, ${value} ${before(history)}`
}

/** The known fee share for one account, with older ledgers using their range-wide price coverage. */
export const leftAccountValue = (account: LeftAccount, unpriced: number): string => {
  const noKnownPrice = account.unpriced === undefined ? unpriced > 0 : account.unpriced === account.windows
  return account.unused > 0 && account.dollars === 0 && noKnownPrice ? "—" : dollars(account.dollars)
}

/** Keep cents for the range total even when individual rows use rounded dollars. */
const rangeValue = (total: Totals): string => {
  if (total.cost < 1000 || (total.unpriced > 0 && total.unpriced === total.requests))
    return priced(total.cost, total.unpriced, total.requests)
  const cents = Math.round(total.cost * 100)
  return (
    "$" +
    grouped(Math.floor(cents / 100)) +
    "." +
    String(cents % 100).padStart(2, "0") +
    (total.unpriced > 0 ? "+" : "")
  )
}

/** The Usage page's figures. */
export const usageStats = (history: History): readonly [Stat, Stat, Stat, Stat] => {
  const total = history.total
  const value = rangeValue(total)
  const valueNote = history.billed > 0 ? `Estimated API-key spend ${dollars(history.billed)}` : costNote(total)
  return [
    moved(
      {
        title: "Tokens",
        value: compact(total.tokens),
        note: cacheShare(history.cached),
        trend: trend(history.buckets, 2, bucketTokens, (n) => `${compact(n)} tokens`),
      },
      history,
      (t) => t.input + t.output + t.cacheRead + t.cacheWrite,
      compact,
    ),
    moved(
      {
        title: "Answered requests",
        value: grouped(total.requests),
        note: history.sessions > 0 ? `in ${count(history.sessions, "conversation")}` : "answered",
        trend: trend(
          history.buckets,
          3,
          (b) => b.requests,
          (n) => count(n, "request"),
        ),
      },
      history,
      (t) => t.requests,
      grouped,
    ),
    movedPrice(
      {
        title: apiPriceValue,
        value,
        note: valueNote,
        trend: trend(
          history.buckets,
          1,
          (b) => b.cost,
          (n) => `${dollars(n)} at API prices`,
        ),
      },
      history,
    ),
    monthPace(history),
  ]
}

/** How many whole days the month's pace averages: as many as the 7-day range holds besides today, so it reads the same there as on 30 days. */
export const paceDays = 6

/**
 * What 30 days at the recent pace would be worth: the average of the last
 * {@link paceDays} whole days, from the first of them that held a request
 * (today left out, as it is not over); for today, the hours so far. The
 * same figure on 7 and 30 days.
 */
const monthPace = (history: History): Stat => {
  const title = "Monthly pace at API prices"
  const { cost, unpriced, requests } = history.total
  if (unpriced > 0 && unpriced >= requests) return { title, value: "—", note: "No model prices available" }
  // Buckets only carry the known value. The range total tells us if it may be incomplete.
  const forecast = (pace: number, basis: string): Stat => ({
    title,
    value: priced(pace, unpriced, requests),
    note: unpriced === 0 ? basis : `${basis}. Known model prices only.`,
  })
  if (history.range === "today") {
    const hours = history.buckets.length
    return hours < 3
      ? { title, value: "—", note: "after a few hours of today" }
      : forecast((cost / hours) * 24 * 30, "30 days at today's hourly rate")
  }
  // A long range's buckets may be weeks or months: its days are apart.
  const spent: ReadonlyArray<{ readonly used: number; readonly cost: number }> =
    history.daily?.days.map((day) => ({ used: day.requests, cost: day.cost })) ??
    history.buckets.map((day) => ({ used: day.requests + day.failed, cost: day.cost }))
  // The window first, then from its first day of use, so a request older than the 7-day range can't stretch it.
  const window = spent.slice(0, -1).slice(-paceDays)
  const first = window.findIndex((day) => day.used > 0)
  if (first < 0) return { title, value: "—", note: "after a whole day of use" }
  const days = window.slice(first)
  const basis =
    days.length === 1 ? "30 days at the last full day's rate" : `30 days at the last ${days.length} full days' rate`
  return forecast(perDay(days) * 30, basis)
}

/** The Performance page's figures. */
export const performanceStats = (history: History): ReadonlyArray<Stat> => {
  const total = history.total
  const rate = successPercent(total)
  const successDelta = successChange(history, rate)
  return [
    {
      title: "Success rate",
      value: rate === undefined ? "—" : successLabel(rate),
      note: total.failed === 0 ? "none failed" : `${grouped(total.failed)} failed`,
      ...(successDelta === undefined ? {} : { change: successDelta }),
      trend: trend(history.buckets, 4, successPercent, (n) => `${successLabel(n)} answered`),
    },
    {
      title: "Saved by failover",
      value: grouped(history.rescued),
      note:
        total.requests === 0
          ? "No answers"
          : `${successLabel((history.rescued * 100) / total.requests)} of answers needed a backup account`,
      trend: trend(
        history.buckets,
        3,
        (b) => b.rescued,
        (n) => `${grouped(n)} saved by failover`,
      ),
    },
    {
      title: "Input from cache",
      value: history.cached === undefined ? "—" : `${fixed(history.cached * 100, 0)}%`,
      note: history.cached === undefined ? cacheShare(undefined) : `Saved ${dollars(history.cacheSaved)} at API prices`,
      trend: trend(history.buckets, 2, (b) => b.cached, cacheShare),
    },
    {
      title: "Median wait",
      value: history.firstByte === undefined ? "—" : `${fixed(history.firstByte / 1000, 2)} s`,
      note: history.firstByte === undefined ? "No response timings" : "Time to first response",
      trend: trend(
        history.buckets,
        1,
        (b) => (b.firstByte === undefined ? undefined : b.firstByte[0] / 1000),
        (n) => `${fixed(n, 2)} s to start responding`,
      ),
    },
  ]
}

/** What a day of `span` cost on average. */
const perDay = (span: ReadonlyArray<{ readonly cost: number }>): number =>
  span.reduce((sum, day) => sum + day.cost, 0) / span.length

export interface MachineRow {
  readonly name: string
  readonly fraction: number
  readonly tokens: string
  readonly requests: string
  readonly value: string
}

/** Infer a provider for older reports only when the model matches one provider's patterns. */
export const modelProvider = (providers: ReadonlyArray<ProviderId>, model: string): ProviderId | undefined => {
  if (providers.includes("compat")) return undefined
  const matches = providers.filter((id) => matchesAny(providerFacts[id].models, model))
  return matches.length === 1 ? matches[0] : undefined
}

/** The provider an agent is made for, by its title; none for `Other` and `Warmups`. */
export const agentProvider = (name: string): ProviderId | undefined =>
  Object.values(agentFacts).find((agent) => agent.title === name)?.provider

/** A share keeps small but nonzero contributors visible. */
export const shareLabel = (part: number, total: number): string => {
  if (total <= 0) return "—"
  const percent = (part / total) * 100
  if (percent > 0 && percent < 0.1) return "<0.1%"
  if (percent > 99.9 && percent < 99.999999) return ">99.9%"
  return fixed(percent, 1) + "%"
}

export const perMillion = (t: Totals): string => {
  if (t.tokens === 0 || t.unpriced > 0) return "—"
  const value = (t.cost * 1e6) / t.tokens
  return value > 0 && value < 0.005 ? "<$0.01" : dollars(value)
}

/** The current fee is a benchmark, not historical billing data. */
export const planMultiple = (value: number, fee: number | undefined, unpriced: number) =>
  fee === undefined || fee <= 0 || unpriced > 0 ? "—" : fixed(value / fee, 2) + "×"

export const planComparison = (history: History) => {
  const accounts = history.plans ?? []
  // A month against the monthly fee; longer, against the fees so far.
  const long = history.daily !== undefined
  const feeOf = (p: PlanUsage) => (long ? p.fees : p.monthlyFee)
  const multipleOf = long ? feesReturned : planMultiple
  const fees = accounts.every((p) => feeOf(p) !== undefined)
    ? accounts.reduce((n, p) => n + (feeOf(p) ?? 0), 0)
    : undefined
  const cost = accounts.reduce((n, p) => n + p.totals.cost, 0)
  const unknown = accounts.reduce((n, p) => n + p.totals.unpriced, 0)
  const requests = accounts.reduce((n, p) => n + p.totals.requests, 0)
  return {
    accounts,
    rows: accounts.map((p) => {
      const fee = feeOf(p)
      return {
        name: p.name,
        provider: p.provider,
        plan: p.plan,
        tokens: compact(p.totals.tokens),
        fee: fee === undefined ? "—" : dollars(fee),
        value: priced(p.totals.cost, p.totals.unpriced, p.totals.requests),
        multiple: multipleOf(p.totals.cost, fee, p.totals.unpriced),
      }
    }),
    value: priced(cost, unknown, requests),
    fee: fees === undefined ? "—" : dollars(fees),
    multiple: multipleOf(cost, fees, unknown),
  }
}

export const routeValues = (history: History) => {
  const { total, billed, cacheSaved } = history
  const direct = history.accounts.filter((a) => providerFacts[a.provider].billing !== "subscription")
  const requests = direct.reduce((n, a) => n + a.totals.requests, 0)
  const unknown = direct.reduce((n, a) => n + a.totals.unpriced, 0)
  return {
    subscriptions: priced(
      Math.max(0, total.cost - billed),
      Math.max(0, total.unpriced - unknown),
      Math.max(0, total.requests - requests),
    ),
    direct: priced(billed, unknown, requests),
    cache: priced(cacheSaved, total.unpriced, total.requests),
    rate: perMillion(total),
  }
}

/** Rank by the chart's metric. Shares always include the complete tail. */
const distribution = (
  items: ReadonlyArray<{
    readonly name: string
    readonly provider?: ProviderId | undefined
    readonly totals: Totals
  }>,
  metric: UsageMetric,
) => {
  const tokens = items.reduce((s, r) => s + r.totals.tokens, 0)
  const cost = items.reduce((s, r) => s + r.totals.cost, 0)
  const score = (t: Totals) => (metric === "value" ? t.cost : metric === "requests" ? t.requests : t.tokens)
  return items
    .map(({ name, provider, totals: t }, i) => {
      const unknown = t.requests > 0 && t.unpriced === t.requests
      return {
        key: [provider, name, i].join("/"),
        name,
        provider,
        score: score(t),
        tokens: compact(t.tokens),
        requests: grouped(t.requests),
        value: priced(t.cost, t.unpriced, t.requests),
        rate: perMillion(t),
        fraction: tokens === 0 ? 0 : t.tokens / tokens,
        costFraction: cost === 0 ? 0 : t.cost / cost,
        tokenShare: shareLabel(t.tokens, tokens),
        valueShare: unknown ? "—" : shareLabel(t.cost, cost),
      }
    })
    .toSorted((a, b) => b.score - a.score)
}

export const modelRows = (history: History, metric: UsageMetric = "tokens") =>
  distribution(
    history.models.map((r) => ({
      name: r.name,
      provider: r.provider ?? modelProvider(history.providers, r.name),
      totals: r.totals,
    })),
    metric,
  )

export const agentRows = (history: History, metric: UsageMetric = "tokens") =>
  distribution(
    history.agents.map((r) => ({ name: r.name, provider: agentProvider(r.name), totals: r.totals })),
    metric,
  )

/** What the summary calls requests sent with slopmax's own key: here, or the hub read from another machine. */
const ownKey: ReadonlyArray<string> = ["this machine", "hub"]

/**
 * The machines that sent requests, most tokens first: none when only this
 * slopmax's own key did, as on a machine no other uses.
 */
export const machineRows = (summary: Summary): ReadonlyArray<MachineRow> => {
  if (summary.rows.every((row) => ownKey.includes(row.key))) return []
  const rows = summary.rows
    .filter((row) => row.totals.requests > 0 || row.totals.failed > 0)
    .toSorted((a, b) => b.totals.tokens - a.totals.tokens || a.key.localeCompare(b.key))
  const most = Math.max(1, rows[0]?.totals.tokens ?? 0)
  return rows.map(({ key, totals }) => ({
    name: key,
    fraction: totals.tokens / most,
    tokens: compact(totals.tokens),
    requests: count(totals.requests, "request"),
    value: priced(totals.cost, totals.unpriced, totals.requests),
  }))
}

/** One part of the token mix. */
export interface MixPart {
  readonly title: string
  readonly tokens: number
  readonly share: number
  readonly series: 1 | 2 | 3 | 4
}

/** Input, cache reads, cache writes and output, as shares of every token. */
export const tokenMix = (total: Totals): ReadonlyArray<MixPart> => {
  const sum = total.tokens
  const parts: ReadonlyArray<Omit<MixPart, "share">> = [
    { title: "Input", tokens: total.input, series: 1 },
    { title: "Cache read", tokens: total.cacheRead, series: 2 },
    { title: "Cache write", tokens: total.cacheWrite, series: 3 },
    { title: "Output", tokens: total.output, series: 4 },
  ]
  return parts.map((part) => ({ ...part, share: sum === 0 ? 0 : part.tokens / sum }))
}

/** What each request carried in and brought back, on average. */
export const perRequest = (total: Totals): { readonly context: string; readonly output: string } => {
  const n = Math.max(1, total.requests)
  return {
    context: compact(Math.round((total.input + total.cacheRead + total.cacheWrite) / n)),
    output: compact(Math.round(total.output / n)),
  }
}

/** A row of the accounts table. */
export interface AccountRow {
  readonly name: string
  readonly provider: string
  /** For its color; none on the total. */
  readonly providerId?: ProviderId
  readonly fraction: number
  readonly share: string
  readonly tokens: string
  readonly requests: string
  readonly failed: string
  readonly value: string
}

/** The accounts table: each account's share of the tokens, its figures, and a total. */
export const accountRows = (
  history: History,
): { readonly rows: ReadonlyArray<AccountRow>; readonly unplaced: number; readonly total: AccountRow } => {
  const sum = history.accounts.reduce((s, row) => s + row.totals.tokens, 0)
  const shareOf = (tokens: number) => (sum === 0 ? 0 : (tokens / sum) * 100)
  const rows = history.accounts.map((row) => ({
    name: row.name,
    provider: providerFacts[row.provider].title,
    providerId: row.provider,
    fraction: sum === 0 ? 0 : row.totals.tokens / sum,
    share: `${fixed(shareOf(row.totals.tokens), 0)}%`,
    tokens: compact(row.totals.tokens),
    requests: grouped(row.totals.requests),
    failed: row.totals.failed === 0 ? "—" : grouped(row.totals.failed),
    value: priced(row.totals.cost, row.totals.unpriced, row.totals.requests),
  }))
  const total = history.total
  return {
    rows,
    unplaced: history.unplaced,
    total: {
      name: "Total",
      provider: "",
      fraction: 1,
      share: sum === 0 ? "—" : "100%",
      tokens: compact(total.tokens),
      requests: grouped(total.requests),
      failed: total.failed === 0 ? "—" : grouped(total.failed),
      value: priced(total.cost, total.unpriced, total.requests),
    },
  }
}

/** The output speeds, fastest first, for the Performance page. */
export const speedRows = (
  history: History,
): ReadonlyArray<{
  readonly model: string
  readonly provider: string
  readonly providerId: ProviderId
  readonly speed: string
  readonly fraction: number
}> => {
  const rows = history.speeds.slice(0, 6)
  const fastest = Math.max(1, ...rows.map((row) => row.tokensPerSecond))
  return rows.map((row) => ({
    model: row.model,
    provider: providerTitle(row.provider),
    providerId: row.provider,
    speed: `${fixed(row.tokensPerSecond, 0)} tok/s`,
    fraction: row.tokensPerSecond / fastest,
  }))
}
