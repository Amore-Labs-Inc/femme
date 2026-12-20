# Subscriptions and AWS spend

FEMME keeps a list of the subscriptions that run now, what they cost a month and when each renews,
plus AWS spend per month. The daemon reads it every 6 hours (`crates/femmed/src/compat/subs.rs`,
the rules in `crates/femmed/src/subs.rs`) and keeps the last read in `<state>/subscriptions.json`.
Desktop: the Subscriptions tab of the right-hand panel. Phone: Box → Subscriptions. Terminal:
`femmed subs`.

## Where it comes from

- **Mercury** (the company bank): card payments, sent or pending, of the last 400 days, read with the read-only token
  `MERCURY_API_KEY` from the key vault (its IP allow-list holds the box's address). Per card line
  (`OPENAI *CHATGPT SUBSCR`), charges a month (26-35 days) or a year apart for about the same
  amount (within 35%, same currency) form a run; a run of two or more is a subscription. It
  renews one period after its last charge. A run whose next charge is more than 7 days overdue has
  stopped and is left out: only current subscriptions are listed.
- **ChatGPT**: the plan of each Codex account on the box (`backend-api/subscriptions`): renewal
  date, or the day a cancelled plan ends. An ended plan is left out.
- **Claude**: the plan of the account Claude Code runs on (`api/oauth/profile`); a team counts the
  box's accounts in it as seats. It renews monthly on the day it started.
- An account plan the bank pays (a run of the same name renewing within four days of it, else a
  single charge of that name one period before its renewal: a plan bought again) takes the bank's
  price and card (`Mercury ••6965`); one Mercury does not show is marked **Cem's personal card**.
- **By hand**: `femmed subs set <id or a word of its name> [--price N] [--currency USD]
  [--paid-by "Mercury ••6965"] [--period yearly]` for what no source tells (a plan that costs
  nothing, a card the
  bank does not show, a yearly team plan: its renewal then moves to the next anniversary of its
  start). Kept in `<state>/subscriptions-overrides.json` by id, applied on every read.
- **AWS**: Cost Explorer through the box's role (`aws ce`), three calls per read ($0.01 each):
  usage, credits and what was paid per month for 12 months, this month's forecast (the whole month,
  spent so far included) and this month's five biggest services.

A source that fails is named in `errors`; the others still count.

## Pushes (ntfy, the box's topic)

- A renewal 3 days ahead or closer, once per renewal (not for a plan that is ending).
- On the 1st of the month: every subscription, the monthly total, and last month's AWS spend.

## The answer (`GET /api/subscriptions`, `POST /api/subscriptions/refresh`, through `Req::BoardApi`)

Only current subscriptions are listed (old, stopped ones are left out by the daemon).
`subs` comes sorted by `next` ascending (nulls last).

```json
{
  "subs": [
    {
      "id": "mercury:CLAUDE.AI SUBSCRIPTION:9",
      "name": "Claude",
      "detail": "CLAUDE.AI SUBSCRIPTION",        // card descriptor or account email
      "amount": 20.0, "currency": "USD",         // null amount when unknown
      "period": "monthly",                       // "monthly" | "yearly"
      "last_charged": "2026-11-09",              // null when unknown
      "next": "2026-12-09",                      // next renewal, YYYY-MM-DD, null when unknown
      "paid_by": "Mercury",                      // "Mercury" | "Cem's personal card"
      "source": "mercury",                       // "mercury" | "chatgpt" | "claude"
      "status": "active",                        // "active" | "cancelling" (ends on `ends`)
      "ends": null,                              // YYYY-MM-DD when cancelling
      "manage_url": null                         // a page to manage it, when known
    }
  ],
  "monthly_total": {"USD": 40.0, "EUR": 18.85},  // per currency; a yearly one counts /12
  "updated_at": 1797683454000,                   // unix ms of the last read
  "errors": ["mercury: HTTP 401"]                // sources that failed this time; may be empty
}
```
```json
"aws": {
  "currency": "USD",
  "months": [                                     // newest first, up to 12
    {"month": "2026-12", "usage": 6473.07, "credits": 6473.07, "paid": 0.0, "estimated": true},
    {"month": "2026-11", "usage": 4934.07, "credits": 4934.07, "paid": 0.0, "estimated": false}
  ],
  "forecast": 8491.36,                            // this whole month's usage as AWS expects it; null when unknown
  "top_services": [{"name": "Amazon Elastic Compute Cloud - Compute", "usage": 5000.0}]   // this month, up to 5
}
```
