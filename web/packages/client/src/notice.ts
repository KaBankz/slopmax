// Notices: what slopmax tells people, through the webhook, the notify
// command, the dashboard's notifications and the report's nudges.
import { Schema } from "effect"
import { Instant, ProviderId, Span, Tone } from "./ids.ts"

export const NoticeKind = Schema.Literals([
  /** Every account of a provider is limited or signed out, so its requests fail. */
  "exhausted",
  /** A provider's requests are served again. */
  "recovered",
  /** An account's sign-in stopped working. */
  "signed-out",
  /** A provider's pooled usage crossed one of `[notify] pool_usage`. */
  "pool-usage",
  /** An account's usage crossed one of `[notify] account_usage`: it is about to run dry. */
  "running-low",
  /** Sessions moved to another account, as theirs couldn't serve them. */
  "switched",
  /** A banked limit reset is about to expire unredeemed. */
  "reset-expiring",
  /** A week or month is about to reset with much of its quota unused. */
  "quota-unused",
  /** A newer slopmax is out. */
  "update",
  /** One account hit a usage limit. */
  "limited",
  /** A limited account can serve again. */
  "available",
  /** `slopmax notify test`'s check that notifications arrive. */
  "test",
])
export type NoticeKind = typeof NoticeKind.Type

/** The kinds sent when the settings name none: all but each account's limits coming and going. */
export const defaultNoticeKinds: ReadonlyArray<NoticeKind> = [
  "exhausted",
  "recovered",
  "signed-out",
  "pool-usage",
  "running-low",
  "switched",
  "reset-expiring",
  "quota-unused",
  "update",
]

export class Notice extends Schema.Class<Notice>("Notice")({
  kind: NoticeKind,
  /** Names what the notice is about, so it is told once and a newer one replaces it. */
  key: Schema.String,
  /** A headline for a notification; a proxy older than titles sends none. */
  title: Schema.optionalKey(Schema.String),
  /** How to color it. */
  tone: Schema.optionalKey(Tone),
  /** Whether `[notify] events` names its kind: posted as a notification then, otherwise only shown. Absent from an older proxy, which posted every one. */
  notify: Schema.optionalKey(Schema.Boolean),
  provider: Schema.optionalKey(ProviderId),
  /** The account's name, as people know it. */
  account: Schema.optionalKey(Schema.String),
  /** When it stops mattering: the reset, the expiry, or when the account is back. */
  until: Schema.optionalKey(Instant),
  /** What happened, for people; commands to run are in backticks. */
  message: Schema.String,
  at: Instant,
  /** For unused quota: what that part of the plan cost, in dollars. */
  worth: Schema.optionalKey(Schema.Number),
  /** The window it is about. */
  span: Schema.optionalKey(Span),
  /** How much of that window is used, in percent. */
  used: Schema.optionalKey(Schema.Number),
  /** For sessions moved: the account they left (`account` is where they went), and how many. */
  from: Schema.optionalKey(Schema.String),
  sessions: Schema.optionalKey(Schema.Number),
}) {}
