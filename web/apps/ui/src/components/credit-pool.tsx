import { toneOfUse } from "@slopmax/client"
import type { Group } from "../view/groups.ts"
import { pageHash, Pages } from "../view/pages.ts"
import { creditPool, quotaLeft } from "../view/quota.ts"
import { RemainingMeter } from "./parts.tsx"

/** Latest account readings, independent of the selected ledger range. */
export function CreditPool({ group, details = false }: { readonly group: Group; readonly details?: boolean }) {
  const { rows } = creditPool(
    group.provider,
    group.rows.map((row) => row.account),
  )
  if (rows.length === 0) return null
  const label = group.title + " usage credits"
  return (
    <section aria-label={label} className="border-t px-4 py-3 text-sm tabular-nums @container">
      <div className="grid items-center gap-x-5 gap-y-1.5 @lg:grid-cols-[8rem_minmax(0,1fr)]">
        <h4 className="font-medium">Usage credits</h4>
        <div className="grid min-w-0 gap-y-2">
          {rows.map(({ account, balance, grant, spend, paid, estimates }) => (
            <a
              key={account.id}
              href={pageHash(Pages.provider(account.provider, account.id))}
              className="flex min-w-0 flex-wrap items-center gap-x-4 gap-y-1 hover:text-primary focus-visible:outline-2 focus-visible:outline-ring"
            >
              {group.rows.length > 1 && (
                <span className="text-xs text-muted-foreground wrap-anywhere">{account.name}</span>
              )}
              {grant && (
                <>
                  <div className="min-w-24 flex-1">
                    <RemainingMeter used={grant.fraction} tone={toneOfUse(grant.fraction * 100)} />
                  </div>
                  <strong>{quotaLeft(grant.fraction)} left</strong>
                </>
              )}
              <span className="tabular-nums">
                <strong>{balance === "—" && spend ? spend : balance}</strong>
                {grant && <span className="text-muted-foreground"> / {grant.total}</span>}
              </span>
              {estimates.length > 0 && (
                <span className="text-xs text-muted-foreground">≈ {estimates.join(" or ")} messages</span>
              )}
              {balance !== "—" && spend !== undefined && (account.usageCredits?.limit === 0 || details) && (
                <span className="text-xs text-muted-foreground">
                  {account.usageCredits?.limit !== 0 && "This month "}
                  {spend}
                </span>
              )}
              {details && paid !== undefined && (
                <span
                  className="text-xs text-muted-foreground"
                  title="Current grants, excluding promotions. May overlap monthly spending."
                >
                  Prepaid used {paid}
                </span>
              )}
            </a>
          ))}
        </div>
      </div>
    </section>
  )
}
