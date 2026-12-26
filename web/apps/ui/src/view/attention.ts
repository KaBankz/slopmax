// How the accounts stand in a line, and what wants a look: the overview's
// headline and the "Needs attention" list.
import { type AccountView, type Notice, type ProviderId, type Report, type Tone } from "@slopmax/client"
import { clock, fixed, pace, retimed, until } from "@slopmax/client/format"
import { DateTime, Duration, Option } from "effect"
import { expiringWithin, resetsLeft, unexpiredResets, windowTitle } from "./groups.ts"
import { listed, lowercaseFirst, resetCount } from "./words.ts"

/** How the accounts stand: what an overview leads with. */
export interface Standing {
  /** `All 4 accounts are ready`, or `3 of 4 accounts are ready`. */
  readonly headline: string
  /** What keeps the rest: `1 limited and 1 needs signing in`. */
  readonly detail?: string
  readonly tone: Tone
}

export const standing = (report: Report): Standing => {
  const enabled = report.accounts.filter((account) => !account.disabled)
  const tags = enabled.map((account) => account.condition._tag)
  const ready = tags.filter((tag) => tag === "Ready" || tag === "Active").length
  const limited = tags.filter((tag) => tag === "Limited" || tag === "Throttled").length
  const signedOut = tags.filter((tag) => tag === "SignInNeeded").length
  const off = report.accounts.length - enabled.length
  const headline =
    enabled.length === 0
      ? off === 0
        ? "No accounts yet"
        : "Every account is turned off"
      : enabled.length === 1 && ready === 1
        ? "Your account is ready"
        : ready === enabled.length
          ? `All ${enabled.length} accounts are ready`
          : `${ready} of ${enabled.length} accounts are ready`
  const parts = [
    ...(limited > 0 ? [`${limited} limited`] : []),
    ...(signedOut === 1 ? ["1 needs signing in"] : signedOut > 1 ? [`${signedOut} need signing in`] : []),
    ...(off > 0 ? [`${off} turned off`] : []),
  ]
  return {
    headline,
    ...(parts.length > 0 ? { detail: listed(parts) } : {}),
    tone: ready === 0 && signedOut > 0 ? "bad" : limited + signedOut > 0 ? "warn" : ready > 0 ? "good" : "muted",
  }
}

/** What an item that wants a look offers to do about it. */
export type Remedy = "sign-in" | "redeem" | "look"

/** Something about an account that wants a look. */
export interface Attention {
  readonly provider: ProviderId
  readonly account: string
  readonly text: string
  readonly tone: Tone
  readonly remedy: Remedy
  readonly kind?: "quota-unused"
}

const item = (account: AccountView, text: string, tone: Tone, remedy: Remedy): Attention => ({
  provider: account.provider,
  account: account.id,
  text,
  tone,
  remedy,
})

/**
 * A notice's first sentence, without its full stop or the marks around a
 * command, and its times as the window sets them: `in 19h59m (19:12)` reads
 * `in 19h59m · 19:12`.
 */
const firstSentence = (message: string): string =>
  (message.split(". ")[0] ?? message)
    .replace(/\.+$/, "")
    .replaceAll("`", "")
    .replace(/ \(([^)]*)\)/g, " · $1")

/** Whether a notice is about this account: its name, and its provider when the notice says. */
const names = (notice: Notice, account: AccountView): boolean =>
  notice.account === account.name && (notice.provider === undefined || notice.provider === account.provider)

/**
 * What wants a look, most pressing first: an account signed out, one limited
 * that holds a limit reset, a window running out before it resets, a limit
 * reset soon to expire, then the report's nudges not already listed. An
 * account merely limited is slopmax's to work around, and wants nothing.
 */
export const attention = (report: Report, now: DateTime.Utc, zone: DateTime.TimeZone): ReadonlyArray<Attention> => {
  const found: Array<Attention> = []
  for (const account of report.accounts.filter((a) => !a.disabled)) {
    const held = resetsLeft(account, now)
    const condition = account.condition
    if (condition._tag === "SignInNeeded") {
      found.push(item(account, `${account.name} needs signing in again`, "bad", "sign-in"))
      continue
    }
    const expiring = unexpiredResets(account, now)
      .flatMap((reset) => (reset.expiresAt === undefined ? [] : [reset.expiresAt]))
      .find((at) => Duration.isLessThan(DateTime.distance(now, at), expiringWithin))
    if (condition._tag === "Limited") {
      if (held === 0) continue
      const at = clock(condition.until, now, zone)
      const expires = expiring === undefined ? "" : ` · next expires in ${until(expiring, now)}`
      const autoOff = report.nudges.some((n) => n.kind === "reset-expiring" && names(n, account))
      const mode = autoOff ? " · auto-redeem is off" : ""
      found.push(
        item(
          account,
          `${account.name} is limited until ${at}, and holds ${resetCount(held)}${expires}${mode}`,
          "warn",
          "redeem",
        ),
      )
      continue
    }
    for (const window of account.windows.filter((w) => w.model === undefined)) {
      const windowPace = pace(window, now, zone)
      if (Option.isNone(windowPace) || windowPace.value.tone !== "warn") continue
      const title = lowercaseFirst(windowTitle(window))
      const text = lowercaseFirst(windowPace.value.text)
      found.push(item(account, `${account.name}'s ${title} window ${text}`, "warn", "look"))
    }
    if (expiring !== undefined) {
      // slopmax redeems it by itself unless a nudge says it will not.
      const autoOff = report.nudges.some((n) => n.kind === "reset-expiring" && names(n, account))
      found.push(
        item(
          account,
          `A limit reset on ${account.name} expires in ${until(expiring, now)} · ${clock(expiring, now, zone)}${autoOff ? "; auto-redeem is off" : ""}`,
          "warn",
          "redeem",
        ),
      )
    }
  }
  for (const nudge of report.nudges) {
    const parts = nudge.key.split(":")
    const known = parts[0] === "unused" || parts[0] === "reset" ? parts[1] : undefined
    const matching = report.accounts.filter(
      (account) => account.id === known || (known === undefined && names(nudge, account)),
    )
    const [account] = matching
    if (account === undefined || matching.length !== 1) continue
    const at = nudge.until ?? now
    if (nudge.kind === "reset-expiring") {
      if (found.some((f) => f.account === account.id && f.remedy === "redeem")) continue
      found.push(item(account, firstSentence(retimed(nudge.message, nudge.until, zone)), "warn", "redeem"))
    } else if (nudge.kind === "quota-unused") {
      if (DateTime.isLessThanOrEqualTo(at, now)) continue
      const long = account.windows.find(
        (window) =>
          window.model === undefined &&
          (window.span === "7d" || window.span === "30d") &&
          window.resetsAt?.epochMilliseconds === at.epochMilliseconds &&
          (parts[0] !== "unused" || window.span === parts[2]),
      )
      if (long === undefined) continue
      const period = long.span === "30d" ? "month" : "week"
      const unused = 100 - long.used
      const worth =
        nudge.worth !== undefined && nudge.worth >= 0.5 ? `, about $${fixed(nudge.worth, 0)} of its plan` : ""
      found.push({
        ...item(
          account,
          `${account.name}'s ${period} resets in ${until(at, now)} · ${clock(at, now, zone)} with ${fixed(unused, 0)}% of it unused${worth}`,
          "warn",
          "look",
        ),
        kind: "quota-unused",
      })
    }
  }
  // Stable: what is broken first, everything else in the order found.
  return found.toSorted((a, b) => Number(a.tone !== "bad") - Number(b.tone !== "bad"))
}

/** The worst tone among a provider's items, for its account directory row. */
export const worstTone = (items: ReadonlyArray<Attention>, provider: ProviderId): Tone | undefined => {
  const tones = items.filter((a) => a.provider === provider).map((a) => a.tone)
  return tones.includes("bad") ? "bad" : tones.includes("warn") ? "warn" : undefined
}
