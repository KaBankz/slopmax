// Numbers, times and states written for people, as the dashboard shows them.
// Times of day take the zone to show them in, so tests and the page agree on
// what "local" is, and are written as the browser's locale writes them:
// `14:05`, or `2:05 PM` where the clock has two halves (`useHourCycle`).
import { DateTime, Duration, Option } from "effect"
import type { Window } from "./limits.ts"
import { upcomingReset, usedAt } from "./limits.ts"
import type { Notice, NoticeKind } from "./notice.ts"
import { providerFacts } from "./providers.ts"
import type { Tone } from "./ids.ts"
import type { AccountView, Condition, Note } from "./report.ts"

const numbers = new Map<string, Intl.NumberFormat>()

/**
 * `value` with exactly `places` decimals, ties rounded to even (2.5 reads
 * `2`, 0.125 reads `0.12`) so a percent never jumps a point on a tie.
 */
export const fixed = (value: number, places: number): string => {
  const key = String(places)
  let format = numbers.get(key)
  if (format === undefined) {
    format = new Intl.NumberFormat("en-US", {
      minimumFractionDigits: places,
      maximumFractionDigits: places,
      roundingMode: "halfEven",
      useGrouping: false,
    })
    numbers.set(key, format)
  }
  return format.format(value)
}

const groupedFormat = new Intl.NumberFormat("en-US", { maximumFractionDigits: 0, roundingMode: "halfEven" })

/** A whole number with thousands separated: `1,234,567`. */
export const grouped = (value: number): string => groupedFormat.format(value)

/** A count in about three figures: `999`, `12.3k`, `1.2M`, `5.0B`, `31.7T`. */
export const compact = (count: number): string =>
  count >= 1e12
    ? `${fixed(count / 1e12, 1)}T`
    : count >= 1e9
      ? `${fixed(count / 1e9, 1)}B`
      : count >= 1e6
        ? `${fixed(count / 1e6, 1)}M`
        : count >= 1e3
          ? `${fixed(count / 1e3, 1)}k`
          : String(Math.trunc(count))

/** Dollars to the cent: `$12.50`. */
export const money = (dollars: number): string => `$${fixed(dollars, 2)}`

/** A percentage to the point: `42%`. */
export const percent = (used: number): string => `${fixed(used, 0)}%`

const two = (n: number) => String(n).padStart(2, "0")

/** A duration in its two largest units: `42s`, `9m30s`, `2h05m`, `3d4h`. Below zero reads `0s`. */
export const duration = (length: Duration.Duration): string => {
  const total = Math.max(0, Math.trunc(Duration.toSeconds(length)))
  const days = Math.floor(total / 86_400)
  const hours = Math.floor((total % 86_400) / 3_600)
  const minutes = Math.floor((total % 3_600) / 60)
  const seconds = total % 60
  if (days > 0) return `${days}d${hours}h`
  if (hours > 0) return `${hours}h${two(minutes)}m`
  if (minutes > 0) return `${minutes}m${two(seconds)}s`
  return `${seconds}s`
}

/** The time left until `at`, or `now` once it has passed. */
export const until = (at: DateTime.DateTime, now: DateTime.DateTime): string =>
  DateTime.isGreaterThan(at, now) ? duration(DateTime.distance(now, at)) : "now"

/** How times of day are written: `h23` through the day (`14:05`), `h12` in two halves (`2:05 PM`). */
export type HourCycle = "h12" | "h23"

/** The hour cycle `locale` writes times with; with none, the runtime's own locale. */
export const hourCycleOf = (locale?: string): HourCycle => {
  const cycle = new Intl.DateTimeFormat(locale, { hour: "numeric" }).resolvedOptions().hourCycle
  return cycle === "h12" || cycle === "h11" ? "h12" : "h23"
}

let hours: HourCycle = hourCycleOf()

/** The hour cycle times of day are written in: the browser's, unless set. */
export const hourCycle = (): HourCycle => hours

/** Writes times of day in `cycle` from now on; tests fix it, as they fix the zone. */
export const useHourCycle = (cycle: HourCycle): void => {
  hours = cycle
}

/**
 * The fields of a time of day for `Intl.DateTimeFormat`, in the hour cycle in
 * use: `14:05` (`14:05:09` with `seconds`), or `2:05 PM`.
 */
export const timeOfDay = (seconds = false): Intl.DateTimeFormatOptions => ({
  hour: hours === "h23" ? "2-digit" : "numeric",
  minute: "2-digit",
  ...(seconds ? { second: "2-digit" } : {}),
  hourCycle: hours,
})

/** The start of an hour of the day, 0 to 23: `14:00`, or `2 PM`. */
export const hourOfDay = (hour: number): string =>
  hours === "h23" ? `${two(hour)}:00` : `${hour % 12 === 0 ? 12 : hour % 12} ${hour < 12 ? "AM" : "PM"}`

/**
 * Hour `hour` of another clock's day, read on this one `shift` minutes ahead
 * of it: `14:00` or `2 PM`, and `14:30` or `2:30 PM` across a half-hour
 * difference.
 */
export const hourShifted = (hour: number, shift: number): string => {
  const minutes = (((hour * 60 + shift) % 1440) + 1440) % 1440
  const h = Math.floor(minutes / 60)
  const m = minutes % 60
  if (m === 0) return hourOfDay(h)
  return hours === "h23" ? `${two(h)}:${two(m)}` : `${h % 12 === 0 ? 12 : h % 12}:${two(m)} ${h < 12 ? "AM" : "PM"}`
}

// Building an Intl formatter costs far more than using one, and a page
// shows many times in the same zone, so each is kept.
const formats = new Map<string, Intl.DateTimeFormat>()

/**
 * An `en-US` formatter in `zone`, from `options` the first time `kind` is
 * asked for in this zone and hour cycle: one `kind` always means the same
 * options.
 */
export const formatIn = (
  zone: DateTime.TimeZone,
  kind: string,
  options: () => Intl.DateTimeFormatOptions,
): Intl.DateTimeFormat => {
  const timeZone = DateTime.zoneToString(zone)
  const key = `${kind} ${hours} ${timeZone}`
  let format = formats.get(key)
  if (format === undefined) {
    format = new Intl.DateTimeFormat("en-US", { timeZone, ...options() })
    formats.set(key, format)
  }
  return format
}

/** `14:05`, or `2:05 PM`. */
export const timeIn = (zone: DateTime.TimeZone): Intl.DateTimeFormat => formatIn(zone, "time", timeOfDay)
/** `Wed`. */
export const weekdayIn = (zone: DateTime.TimeZone): Intl.DateTimeFormat =>
  formatIn(zone, "weekday", () => ({ weekday: "short" }))
const monthDayIn = (zone: DateTime.TimeZone): Intl.DateTimeFormat =>
  formatIn(zone, "monthDay", () => ({ month: "short", day: "numeric" }))

/** How many calendar days in `zone` lie from `from`'s date to `to`'s. */
const daysBetween = (from: DateTime.DateTime, to: DateTime.DateTime, zone: DateTime.TimeZone): number => {
  const dayOf = (at: DateTime.DateTime) => DateTime.startOf(DateTime.setZone(at, zone), "day")
  // A day with a clock change is 23 or 25 hours long.
  return Math.round(Duration.toDays(DateTime.distance(dayOf(from), dayOf(to))))
}

/**
 * When `at` comes, on the clock in `zone`: `22:59` on today's date there,
 * `Wed 20:27` within the next six days, `Nov 3` otherwise; on a 12-hour clock
 * `10:59 PM` and `Wed 8:27 PM`.
 */
export const clock = (at: DateTime.DateTime, now: DateTime.DateTime, zone: DateTime.TimeZone): string => {
  const time = DateTime.formatIntl(at, timeIn(zone))
  const ahead = daysBetween(now, at, zone)
  if (ahead === 0) return time
  if (ahead >= 1 && ahead <= 6) return `${DateTime.formatIntl(at, weekdayIn(zone))} ${time}`
  return DateTime.formatIntl(at, monthDayIn(zone))
}

/** The day `at` fell on, in `zone`: `today`, `yesterday`, or `Sep 21`. */
export const day = (at: DateTime.DateTime, now: DateTime.DateTime, zone: DateTime.TimeZone): string => {
  const back = daysBetween(at, now, zone)
  return back === 0 ? "today" : back === 1 ? "yesterday" : DateTime.formatIntl(at, monthDayIn(zone))
}

/** When an account was last used, coarsely: `used just now`, `used 3m ago`, `used 2h ago`, `used 4d ago`. */
export const ago = (at: DateTime.DateTime, now: DateTime.DateTime): string => {
  const seconds = Math.max(0, Math.floor(Duration.toSeconds(DateTime.distance(at, now))))
  if (seconds < 60) return "used just now"
  if (seconds < 3_600) return `used ${Math.floor(seconds / 60)}m ago`
  if (seconds < 86_400) return `used ${Math.floor(seconds / 3_600)}h ago`
  return `used ${Math.floor(seconds / 86_400)}d ago`
}

/** A window's use against spending it evenly until it resets. */
export interface Pace {
  /** How much of the window has passed, 0 to 1. */
  readonly elapsed: number
  readonly text: string
  readonly tone: Tone
}

const spanSeconds = { "5h": 5 * 3_600, "7d": 7 * 86_400, "30d": 30 * 86_400 } as const

/** Within this many points of an even spend counts as on pace. */
const onPace = 5

/**
 * How a window is being spent: `On pace`, `Runs out ~Wed 20:27 at the pace so
 * far` when ahead * of an even spend, or `12% in reserve` when behind. Nothing before 3% of
 * the window has passed (too soon to say), nor once it is spent.
 */
export const pace = (window: Window, now: DateTime.DateTime, zone: DateTime.TimeZone): Option.Option<Pace> => {
  const utcNow = DateTime.toUtc(now)
  const used = usedAt(window, utcNow)
  const length = spanSeconds[window.span]
  return Option.flatMap(upcomingReset(window, utcNow), (resets): Option.Option<Pace> => {
    const passed = length - Math.trunc(Duration.toSeconds(DateTime.distance(now, resets)))
    const elapsed = passed / length
    if (elapsed < 0.03 || elapsed >= 1 || used >= 100) return Option.none()
    const ahead = used - elapsed * 100
    if (Math.abs(ahead) < onPace) return Option.some({ elapsed, text: "On pace", tone: "muted" })
    if (ahead > 0) {
      // Ahead of an even spend, the same rate fills the window before it resets.
      const rate = used / passed
      const out = DateTime.addDuration(now, Duration.seconds(Math.trunc((100 - used) / rate)))
      return Option.some({ elapsed, text: `Runs out ~${clock(out, now, zone)} at the pace so far`, tone: "warn" })
    }
    return Option.some({ elapsed, text: `${fixed(-ahead, 0)}% in reserve`, tone: "muted" })
  })
}

/** An account's condition as every front end words it. */
export const conditionText = (condition: Condition, now: DateTime.DateTime): string => {
  switch (condition._tag) {
    case "SignInNeeded":
      return `sign in again (${condition.error})`
    case "Disabled":
      return "disabled"
    case "Limited":
      return `limited · back in ${until(condition.until, now)}`
    case "Throttled":
      return "throttled"
    case "Active":
      return condition.sessions === 1 ? "● active · 1 session" : `● active · ${condition.sessions} sessions`
    case "Ready":
      return "ready"
  }
}

/** Whether requests would use credits, plus the amounts the provider can substantiate. */
export const usageCreditStatus = (
  account: AccountView,
  now: DateTime.Utc,
  next?: string,
): { readonly paying: boolean; readonly text: string } | undefined => {
  const credits = account.usageCredits
  if (credits === undefined) return undefined
  const { balance, granted, currency, unlimited, used, limit } = credits
  const available = credits.available && account.condition._tag !== "Limited"
  const full = account.windows.some((w) => w.model === undefined && usedAt(w, now) >= 100)
  if (!available && !full && (used ?? 0) <= 0 && (balance ?? 0) <= 0 && (granted ?? 0) <= 0) return undefined
  const ready = account.condition._tag === "Ready" || account.condition._tag === "Active"
  const claude = account.provider === "claude"
  const needsCredits = available && full && ready && !account.disabled
  const paying = needsCredits && (next === undefined || next === account.id)
  let status = available ? "usage credits available" : "usage credits unavailable"
  if (needsCredits && !paying) status = "Paid credits on standby"
  else if (paying) status = claude ? "Using paid credits" : "on usage credits"
  const amount = (n: number) =>
    currency === undefined ? String(n) : currency === "USD" ? money(n) : `${n} ${currency}`
  const parts = [status]
  // Claude's monthly spending cap is independent of the prepaid grants, and monthly spend can lag.
  const grant =
    claude && balance !== undefined && balance >= 0 && granted !== undefined && granted > 0 && granted >= balance
  if (available && unlimited) parts.push("unlimited")
  else if (grant) {
    // Claude's currency exponent is at most nine. Drop any subtraction noise beyond it.
    const spent = Number((granted - balance).toFixed(9))
    parts.push(`${amount(balance)} left of ${amount(granted)}`, `${amount(spent)} spent`)
    return { paying, text: parts.join(" · ") }
  } else if (balance !== undefined) parts.push(`balance ${amount(balance)}`)
  if (claude) {
    if (used !== undefined && (used > 0 || available)) parts.push(`${amount(used)} spent this month`)
    if (limit !== undefined && limit > 0) parts.push(`${amount(limit)} monthly cap`)
  } else if (used !== undefined && limit !== undefined) parts.push(`${amount(used)} of ${amount(limit)} used`)
  else if (used !== undefined) parts.push(`${amount(used)} used`)
  else if (limit !== undefined) parts.push(`${amount(limit)} limit`)
  return { paying, text: parts.join(" · ") }
}

/** Paid usage beside the condition. */
export const usageCreditText = (account: AccountView, now: DateTime.Utc): string | undefined =>
  usageCreditStatus(account, now)?.text

/** A note beside an account, as every front end words it. */
export const noteText = (note: Note): string => {
  switch (note._tag) {
    case "Pinned":
      return "pinned"
    case "Priority":
      return `priority ${note.value}`
    case "Follows":
      return `follows ${note.tool}`
    case "Resets":
      return note.count === 1 ? "1 limit reset" : `${note.count} limit resets`
    case "Served":
      return `${note.requests} req · ${compact(note.tokens)} tok`
    case "LastError":
      return `last error: ${note.text}`
  }
}

const noticeTitles: { readonly [K in NoticeKind]: string } = {
  exhausted: "Every account is limited",
  recovered: "Accounts are back",
  "signed-out": "Sign in again",
  "pool-usage": "Pool usage",
  "running-low": "Account running low",
  switched: "Switched accounts",
  "reset-expiring": "Limit reset expiring",
  "quota-unused": "Quota going unused",
  update: "Update available",
  limited: "Account limited",
  available: "Account available",
  test: "slopmax",
}

/** A notification's title: the notice's own, or one for its kind from a proxy older than titles. */
export const noticeTitle = (notice: Pick<Notice, "kind" | "title">): string => notice.title ?? noticeTitles[notice.kind]

// Where a daemon's message gives its one time of day, `in 2h05m (14:00)` or `until 14:00` (`2:00 PM` on a 12-hour
// clock), and not a time in a name.
const daemonClock =
  /(?<=\bin (?:now|\d[\dhms]*) \()\d{1,2}:\d{2}(?: [AP]M)?(?=\))|(?<=\buntil )\d{1,2}:\d{2}(?: [AP]M)?(?![\d:])/

/**
 * A daemon's message with the time of day it gives, `at`, on the clock in `zone`: the daemon's clock can be in
 * another zone, or write hours otherwise.
 */
export const retimed = (message: string, at: DateTime.DateTime | undefined, zone: DateTime.TimeZone): string =>
  at === undefined ? message : message.replace(daemonClock, DateTime.formatIntl(at, timeIn(zone)))

/** A notification's body: the notice's message, its time on the clock in `zone`, without the backticks around commands. */
export const noticeBody = (notice: Notice, zone: DateTime.TimeZone): string =>
  retimed(notice.message, notice.until, zone).replaceAll("`", "")

/** A provider's name for people. */
export const providerTitle = (id: keyof typeof providerFacts): string => providerFacts[id].title
