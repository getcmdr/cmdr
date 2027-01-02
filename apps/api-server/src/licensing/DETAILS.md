# Licensing details

Pull-tier docs for `src/licensing/`. Must-know invariants live in `CLAUDE.md`; app-wide configuration, secrets, and
deploy runbooks live in `../../DETAILS.md`.

Read this before any non-trivial work here: editing, planning, reorganizing, or advising.

## Files

- **`licensing.ts`**: routes `/webhook/paddle`, `/activate`, `/validate`, and the mount for `manual-licenses.ts`.
- **`manual-licenses.ts`**: `/admin/generate`, `/admin/revoke`, and `PUT /admin/licenses/:transactionId/updates-until`,
  the licenses we hand out rather than sell.
- **`admin-licenses.ts`**: `GET /admin/licenses` and `PUT /admin/licenses/:transactionId/note`, the dashboard's view of
  every license we've issued and the one write on it, plus the pure `classifyLedgerEntry`. § The licenses listing.
- **`refunds.ts`**: the `adjustment.*` half of the webhook: records every refund, chargeback, and credit
  (`license_adjustments`), decides which revoke (`classifyAdjustment`, pure), and lists them for the dashboard. §
  Refunds.
- **`license-backup.ts`**: the daily R2 snapshot of the ledger and the key store. § License backups.
- **`refund-comparison.ts`**: the daily, read-only comparison of the ledger with Paddle (§ Comparing with Paddle).
- **`sale-notices.ts`**: `notifySale` (the email to David for each sale) and `POST /admin/sale-notices` (its backfill
  and retry). § Sale notices.
- **`license.ts`**: short-code and license-key generation, the `LicenseType` enum, `isPaddleTransactionId` /
  `generateManualTransactionId` (the id namespaces `/validate` dispatches on), and `generateShortId(prefix, len)` (also
  used for the `ERR-XXXXX` error-report ids).
- **`update-window.ts`**: until when a license's updates run, and what a late renewal costs (pure). § Update window.
- **`signing-keys.ts`**: configuration in, signer out. § Which key signs.
- **`license-issuance.ts`**: the D1 ledger (`license_issuance`) behind both kinds of license: claim, take-over, code
  storage, and delivery marking for a Paddle fulfillment; row writing, lookup, and revocation for a manual one; note
  editing and the two reads (`listLedger`, capped, for the dashboard; `readWholeLedger`, uncapped, for the backup);
  refund revocation (`revokePaddleLicense`), `/validate`'s read of a purchase (`loadPaddleLicenseFacts`: revoked, the
  signed name, and the update window); plus the pure `classifyIssuance` and `classifyManualLicense`.
- **`paddle.ts`**: HMAC-SHA256 webhook verification and `constantTimeEqual` (the timing-safe compare every bearer-token
  check in the Worker uses).
- **`paddle-api.ts`**: Paddle REST client (transaction / subscription / customer fetch, a transaction's business name,
  `getLicenseTypeFromPriceId`).
- **`device-tracking.ts`**: device-set helpers — prune stale devices, alert threshold.
- Tests: `license.test.ts`, `paddle.test.ts`, `license-issuance.test.ts` (the two pure classifiers), `refunds.test.ts`
  (`classifyAdjustment`), `update-window.test.ts`, `updates-until-migration.test.ts` (migration `0037` on a real
  SQLite), `update-window-schemas.test.ts` (§ Update window), `sale-notices.test.ts` (the sandbox and recipient gates),
  `device-tracking.test.ts`, `webhook-paddle.test.ts` (first delivery, duplicate, retry after a failed email, concurrent
  delivery, SMTP2Go reporting a failed send in a 200), `refund-comparison.test.ts`, `refused-lookup.test.ts` (§ Trusting
  Paddle's answer and § Refused lookups), `admin-licenses.test.ts` (the states, the orphan and missing-code
  reconciliation), `signing-keys.test.ts` (which key signs for whom), and the real-runtime suites that run the built
  Worker in workerd (`../../DETAILS.md` § Test runtimes): `production-runtime.test.ts` (minting, manual validation,
  revocation) and `webhook-runtime.test.ts` (the purchase and refund paths end to end, with Paddle and SMTP2Go stubbed
  at the socket), `key-rotation-runtime.test.ts` (a server switched to `k2`), plus `sale-notice-runtime.test.ts` (the
  sale notice and its backfill route, same harness shape).

## Data flow

```
Paddle webhook → HMAC verify (tries both live + sandbox secrets)
  → transaction.completed with a `subscription_*` origin (renewal etc.) → 200 ignored, nothing issued
  → claim the transaction (D1 license_issuance, conditional INSERT; see Fulfillment below)
  → Paddle API: fetch customer details, and the transaction's business when `business_id` is set
  → organization name: the Paddle business name, else custom_data.organizationName (see Organization name)
  → per seat: mintLicenseKey() → generateShortCode() → KV.put(code, {fullKey, orgName})
  → store the codes on the row (short_codes, organization_name, issued_at = the keys' issuedAt)
  → store the update window (updates_until = issued_at + 1 year), best-effort (see Update window)
  → sendLicenseEmail() via SMTP2Go (sendEmail)
  → mark the row delivered (emailed_at)
  → in the background (waitUntil): notifySale() → the sale notice to David (see Sale notices)

Paddle adjustment webhook (refund, chargeback, credit) → same HMAC verify
  → upsert the adjustment (D1 license_adjustments)
  → approved full refund or approved chargeback: set revoked_at on the license_issuance row, delete its codes from KV

App activation: POST /activate → KV.get(shortCode) → return fullKey

Validation: POST /validate → dispatch on the transaction id's namespace
  `txn_...` → ledger: revoked_at set (refunded) → HTTP 200 + invalid, Paddle never asked
    → otherwise Paddle API transactions + subscriptions
    → HTTP 200 + ValidationResponse on success or invalid transaction (Paddle's own `not_found`); its organizationName is the
      ledger's (the signed one), see Organization name
    → Paddle refuses the transaction lookup (403): an unrevoked one-time purchase answers `active` from the ledger
      (see Refused lookups)
    → HTTP 502 + { error: "upstream_error" } if Paddle API unreachable, on any other Paddle error, or on a 200 we can't
      read (see Trusting Paddle's answer)
    → if deviceId present: track device in KV (devices:{seatTransactionId}), log to Analytics Engine
    → if device count >= 6 and not recently alerted: send alert email to legal@getcmdr.com
  anything else → D1 license_issuance row where source = 'manual' (see Manual licenses below)
    → HTTP 200 + ValidationResponse, or HTTP 502 if the ledger read throws
  then, on a 200 with a valid nonce: + signedAnswer (see Key formats)
```

## Key formats

- **Short code:** `CMDR-XXXX-XXXX-XXXX` using 31 unambiguous chars (excludes 0/O/1/I/L). Rejection sampling avoids
  modulo bias (max unbiased byte = `256 - (256 % 31)`).
- **License key:** `base64(JSON payload).base64(Ed25519 signature)`, signed over the bare payload. Any key but `k1`
  issues `v2.<kid>.base64(payload).base64(signature)` instead, signed over `cmdr-license-v2\n<kid>\n` + the payload.
  Payload: email, transactionId, issuedAt, type, organizationName, shortCode, and `expiresAt` on a hand-issued dated
  license only (signed in so the app enforces the date offline; a renewing Paddle subscription has no fixed date to
  sign). The license email carries this full key beside the short code, so a buyer can activate without `/activate`.
- **Signed validation answer:** when the app sends a `nonce` (32 lowercase hex, `isValidNonce`), a 200 from `/validate`
  also carries `signedAnswer: { payload, signature }`. `payload` is base64 JSON (`transactionId`, `nonce`, `status`,
  `type`, `organizationName`, `expiresAt`, `updatesUntil` when known, `signedAt`); `signature` is the license key's
  Ed25519 signature over `validationAnswerSignaturePrefix` + the payload bytes, so it never verifies as a license key.
  The app trusts nothing else, so this is what makes a revocation authentic. Why, and what the app does with it:
  `apps/desktop/src-tauri/src/licensing/DETAILS.md` § Signed validation answers. ❌ Never sign without a valid nonce:
  that answer could be replayed. A 502 is never signed. For a client that sent `trustedKids`, the payload also carries
  the `kid`, under a prefix of its own (`keyedValidationAnswerSignaturePrefix`). Apps ignore signed fields they don't
  know, so a new one can be added. `updatesUntil` is one of those: § Update window.
- **License types:** `commercial_subscription` | `commercial_perpetual`.
- **Short ids:** `generateShortId(prefix, len)` produces `ERR-A2345`-shaped ids from the same unambiguous alphabet
  (`23456789ABCDEFGHJKMNPQRSTUVWXYZ`), rejection-sampled. The error-report route consumes it (`../telemetry/`).

## Which key signs

`signing-keys.ts` maps each key id to its secret: `k1` is `ED25519_PRIVATE_KEY`, `k2` is `ED25519_PRIVATE_KEY_K2`.

- **Minting** uses the key `LICENSE_SIGNING_KID` names, and `k1` when it's unset. If that key's secret is missing, isn't
  32 bytes as hex, or is `k1`'s under another id, minting throws (Paddle redelivers the purchase) rather than using
  another key. A well-formed but wrong secret is what `scripts/check-signing-key.js` catches.
- **`/validate` answers** use the first of these the client trusts: the minting key, then any other we hold. A client
  that sent no `trustedKids`, or none we hold, gets the old format, signed with `k1`. With no `k1` either, the answer
  goes out unsigned, and the app keeps its cached status.
- **`trustedKids`** only picks a key, so a malformed one reads as absent, ❌ never as a reason to refuse. `/activate`
  takes it too but doesn't use it yet: it's there so a later server can tell which installs can read a re-signed
  license.

Making and rotating keys: `docs/guides/rotating-license-keys.md`.

## Fulfillment (exactly-once issuance, at-least-once delivery)

A purchase must yield ONE set of license codes, but the email carrying them is safe to repeat. `license-issuance.ts`
keeps those apart, on the D1 table `license_issuance` (migration `0012`), one row per Paddle transaction:

1. **Claim**: `INSERT ... ON CONFLICT(transaction_id) DO NOTHING RETURNING transaction_id`, before any side effect. Two
   concurrent deliveries race on one primary key and SQLite hands the row to exactly one of them. This is the whole
   atomicity guarantee, and the reason the record lives in D1 rather than KV: KV has no conditional write, and its reads
   are eventually consistent (a redelivery within the propagation window would read a stale "not processed yet").
2. **Mint**: one signed license per seat, each stored in KV under its short code, then `short_codes` + `issued_at` on
   the row. Storing before sending is what makes a later redelivery reuse the SAME codes.
3. **Deliver**: `sendLicenseEmail`, then `emailed_at`. Only now is the purchase fulfilled.

A delivery that loses the claim reads the row and classifies it (pure `classifyIssuance`, unit-tested):

- `revoked` (`revoked_at` set: refunded or charged back) → 200 `revoked`, nothing minted or mailed. Checked first, so a
  refund that lands while a stuck fulfillment is still being retried wins (§ Refunds).
- `delivered` (`emailed_at` set) → 200 `already_processed`, forever.
- `in_flight` (claimed under `issuanceStaleAfterMs`, 5 min) → **503**, so Paddle redelivers instead of us running a
  second issuance beside the first. Live retries are 60 attempts over 3 days (20 in the first hour), so a transient 503
  costs minutes, and the buyer's licenses are never at stake.
- `resend` (stale claim, codes stored) → take over and re-send those codes. A duplicate email is the worst case.
- `remint` (stale claim, no codes: the delivery died before minting) → take over and mint. Any codes a dead attempt
  wrote to KV before failing are orphaned, which is harmless: nobody has seen them.

Take-over is `UPDATE ... WHERE claimed_at = <the value we read>`, so when two deliveries both find a stale claim, only
one wins and the other gets the 503.

**Rows never expire.** "This purchase was fulfilled" has no useful end date, and an expiring marker is exactly how a
late redelivery or a replayed webhook mints a second set of usable perpetual licenses. The table also doubles as the
support/audit trail (who got which codes, when).

**Only a purchase fulfills, never a subscription's follow-up.** Paddle completes a NEW transaction (new `txn_` id) for
every renewal, one-off charge, plan or seat change, and payment-method update, with `origin` set to
`subscription_recurring` / `subscription_charge` / `subscription_update` / `subscription_payment_method_change`. The
buyer's key names the subscription's first transaction and keeps validating through the subscription's status, so those
are acknowledged and ignored before the claim (`isSubscriptionFollowUp`, `licensing.ts`); before this, every renewal
mailed a fresh set of keys. A missing or unknown origin still fulfills: a paying buyer without a key is the worse miss.
Gotcha: a seat INCREASE on a subscription is a `subscription_update` too, so extra seats are not issued automatically;
mint them by hand until that's built.

**Decision, why not the Paddle `event_id` as the key:** one purchase must yield one set of licenses however many events
carry it, so the transaction id is the unit of fulfillment. `event_id` is stored on the row for debugging only.

**Gotcha: SMTP2Go answers 200 OK for a failed send.** Every sender goes through `sendEmail` (`../email/send.ts`), which
turns a failure in the body into a thrown error. The app-wide rule is in `../../CLAUDE.md`; the money consequence is
here: an unchecked `await` marks the purchase delivered and stops Paddle retrying, so the buyer pays and gets nothing.

**Decision: a webhook's `ts` must sit within `PADDLE_TIMESTAMP_TOLERANCE_SECONDS` (300 s) of now, either way.** The
timestamp is inside the HMAC, so a captured webhook can't be freshened. Paddle defines `ts` as when the webhook was
SENT, and its SDKs default to a five-second window on every delivery of a three-day retry schedule, which only works if
each retry is re-signed (https://developer.paddle.com/webhooks/about/signature-verification, checked 2026-10-05). Five
minutes leaves room for clock skew and a slow hop. The fulfillment row still backs it: a replay inside the window finds
`emailed_at` and does nothing. If a live delivery is ever refused for its age, Paddle retries it, and the dashboard's
notification log shows it.

**`/activate` is rate-limited per IP** (`ACTIVATE_LIMITER`, 10/min): a short code is all it takes to fetch a full key.
**`/validate` is too, loosely** (`VALIDATE_LIMITER`, 60/min): each request costs a Paddle call, but a company's Macs
share one NAT address. A 429 is safe: the app reads any non-502 failure like a network error, keeps its cached status,
and retries after its cooldown (`apps/desktop/src-tauri/src/licensing/validation_client.rs`). Both limits and their
bindings: `../../DETAILS.md` § Configuration; pinned by `rate-limits.test.ts`.

## Update window

Until when a license gets updates. `license_issuance.updates_until` (migration `0037`) keeps it per license, `/validate`
sends it as `updatesUntil`, and `/admin/licenses` and the backup carry it. The app holds updates to it:
`apps/desktop/src-tauri/src/licensing/DETAILS.md` § Update window.

**In the column** (`resolveUpdatesUntil`):

- `YYYY-MM-DD`: the last UTC day covered.
- NULL: updates forever.
- `'unset'`: nobody wrote a window, so it's the default (`defaultUpdatesUntil`): a year from the issue date, or the
  license's whole term where `expires_at` is later. A missing column and garbage read the same way, and with no readable
  issue date either, the window is unknown.

**Decision: the default is `'unset'`, not NULL.** The migration runs before the deploy, so for a while an older Worker
inserts rows without naming the column (`../../DETAILS.md` § Migrations: rehearsal and rollback). With a NULL default, a
purchase in that gap would get updates forever, and nobody would notice.

**Who gets what**: a purchase gets a year from its issue date (Feb 29 ends on Mar 1). A hand-issued license gets what
minting asked for, or the default. The migration wrote the default on every issued row, and NULL on the exempt
hand-issued ones (why they're exempt: `docs/business/licensing.md`).

**Decision: the migration's exemption errs towards the customer, and David confirms it.** Handed out before 2026-12-15
(`claimed_at`) is certain. A later reissue shows only in its free-text note, so any mention of "grandfather" or
"forever" counts, even "not grandfathered", and a reissue whose note words it differently gets a year. So after the
migration, check every hand-issued license once:

```bash
node apps/api-server/scripts/license-windows.js                                                   # list, with what to check
node apps/api-server/scripts/license-windows.js --id manual-XXXXXXXXXXXX --updates-until forever  # set one
```

The list prints ids and dates, nothing personal. Setting goes through
`PUT /admin/licenses/:transactionId/updates-until`, which answers the window it replaced. It refuses purchases and any
day before the license's default window.

**Rehearse the migration** with `scripts/rehearse-update-windows.js`: it runs `0037` in memory on a copy you pipe in,
read with a SELECT that leaves out everything personal, and prints the counts per kind of license. It connects to
nothing itself.

**The code works before and after the migration**, whichever lands first:

- Reads select `*`, so a missing column is `undefined` rather than a refused statement. ❌ Never detect it by an error's
  message.
- Fulfillment writes the window in a statement of its own that logs and never throws. A purchase must not fail over it,
  and an unwritten window means the same year.
- Minting checks for the column first (`ledgerStoresUpdateWindows`). Without it, the default is minted as before, and
  any other window is refused with a 503 before anything is written, so a "forever" can't turn into a year.

`update-window-schemas.test.ts` runs every one of those paths against both schemas.

**In `/validate`'s answer** (the plain body and both signed formats), `updatesUntil` is a UTC date, `null` for forever,
or missing when we don't know it, and the app then takes nothing away. An `invalid` answer never has it. Apps from
before the field ignore it.

**A subscription has no window of its own** (`paddleValidationBody`). While it runs it answers `null`, and one canceled
for the end of its period still runs in Paddle until that day. Once it's over (canceled or paused), it answers the last
day it paid for, or nothing when Paddle no longer names the period. ❌ Never the ledger's window there: that's the first
year's, whatever was renewed since.

**A late renewal** costs $39 for each started year since the old window ended (`quoteLateRenewal`; nothing calls it
yet). At most two years are charged, and past that the new window runs a year from the day of renewal.

## Organization name

The name the app shows ("Licensed to") must be ONE name: the app reads it from the key until its first check-in, then
prefers `/validate`'s answer (`apps/desktop/src-tauri/src/licensing/app_status.rs`). So fulfillment decides it once,
signs it into every seat, and records it on the row (`organization_name`); `/validate` answers from there.

- **Which name**: the business the buyer entered in Paddle checkout's business form (name plus VAT id, the name on their
  invoice) wins; without one, `custom_data.organizationName` from our pricing page's modal. Truncated to
  `maxOrganizationNameLength` either way.
- **The modal's company field** (`apps/website/src/pages/pricing.astro`) carries `autocomplete="organization"` and
  `maxlength` = the cap, and holds checkout back on an email-shaped value: autofill once put an email address there, and
  it went into the key as the company name.
- **Where the business lives**: on the TRANSACTION (`business_id`; `GET /transactions/{id}?include=business` returns the
  snapshot that was invoiced), never on the customer: `GET /customers/{id}` has no business field
  (https://developer.paddle.com/api-reference/customers/get-customer, checked 2026-12-18). Gotcha: fulfillment used to
  read `business` off the customer, which always came back empty, so every key carried the modal's text.
  `getTransactionBusinessName` runs only when the webhook carries a `business_id`, and a failure answers 500 so Paddle
  redelivers, like a failed customer fetch.
- **Display only, never status.** The ledger's name rides on Paddle's verdict; status, type, and expiry still come from
  Paddle (`paddleValidationBody`).
- **Rows from before the ledger kept the name** hold NULL; `/validate` falls back to Paddle's `custom_data`, truncated
  the same way. That's exactly what those keys carry (the customer-business branch never fired), so no backfill is
  needed. A new row with NULL means no name was signed, and `custom_data` is empty there too.
- **Correcting a name means a new key** (a hand-minted replacement, § Manual licenses): the key's signed name is what an
  offline Mac shows, so editing the row alone would split the two again.

## Sale notices

Every completed purchase emails David (`humanReportRecipient`, the digest's address) so a sale is a moment, not a row he
finds in an analytics report weeks later (2026-11, two sales went unnoticed that way). The copy lives in
`../email/sale.ts`, pinned by `sale.test.ts`: amount and currency, what's left after Paddle's fee and tax, product and
price name, country, buyer name and email, company, date, the transaction linked to the Paddle dashboard, and the
running count ("That's sale #3!").

- **Best-effort, after fulfillment.** The webhook schedules `notifySale` via `waitUntil` only once the buyer's email is
  accepted and `emailed_at` is set. `notifySale` never throws, so the notice can't change the response or put a
  fulfilled purchase back up for Paddle to retry.
- **One sale, one email.** `claimSaleNotice` is `UPDATE ... SET sale_notified_at WHERE sale_notified_at IS NULL`
  (migration `0029`), so redeliveries and rerun backfills find it taken. A failed send (Paddle or SMTP2Go) releases the
  claim and writes a `sale-notice-failed` ops event, which the digest mails.
- **Details come from Paddle, not the webhook body**: `getSaleDetails` fetches the transaction with
  `include=customer,address,business`, so the live path and the backfill share one source.
- **Skipped**: any environment but `PADDLE_ENVIRONMENT = live` (a sandbox purchase is a test), a `grand_total` of 0 (a
  100% discount is a license handed out), a transaction Paddle doesn't call `completed`, and anything without a `paddle`
  ledger row. Hand-minted licenses never reach this path at all.
- **The running count** is the number of `paddle` rows claimed at or before this one. It counts refunded sales (they
  happened) and would count a $0 checkout, which hasn't occurred yet.

**Backfill or retry** (explicit ids only, so the sales David already knew about stay quiet; safe to rerun, a sent one
answers `already_sent`):

```bash
curl -s -X POST https://api.getcmdr.com/admin/sale-notices \
  -H "Authorization: Bearer $(secret CMDR_ADMIN_API_TOKEN)" -H 'Content-Type: application/json' \
  -d '{"transactionIds":["txn_..."]}'
```

Each id answers `sent`, `already_sent`, `not_live`, `no_recipient`, `not_found`, `not_completed`, `free`, or `failed`.

## Manual licenses

Licenses we hand out rather than sell: an evaluation for a prospect on a work machine, free seats for partner companies,
thank-yous for testimonials and bug reports, customer-service recovery. They're issued constantly, so the process is two
scripts rather than a runbook of `curl` calls.

**The ledger row IS the license.** There's no Paddle transaction to resolve against, so `license_issuance` carries
everything `/validate` needs: `source = 'manual'`, `license_type`, `organization_name`, `expires_at` (NULL = perpetual),
`revoked_at`, and `note`. Migration `0017` added those columns; existing rows backfilled to `source = 'paddle'`.

**Dispatch is by id namespace, in `handleValidation`.** Paddle ids start with `txn_` in both environments, so anything
else is one of ours. A manual id is `manual-` plus 12 unambiguous characters (`generateManualTransactionId`), random
rather than time-based because the id travels inside the signed payload and is what `/validate` looks up: a guessable
one invites probing for other people's licenses. Random also keeps it clear of the `-\d+$` seat suffix the Paddle path
strips.

`classifyManualLicense` (pure, unit-tested) decides: `revoked_at` set → `invalid`, `expires_at` past → `expired`,
otherwise `active`. A missing row is `invalid`; a ledger read that THROWS is 502 `upstream_error`, the same answer a
Paddle outage gets, so a D1 blip can't drop a working license to Personal.

**Minting** (`/admin/generate`) writes the ledger row before the KV entry, then emails only if asked:

```bash
node apps/api-server/scripts/mint-license.js --email test_user_13@example.com --org Acme \
  --note "Test Customer, Acme, evaluation" --expires 90d --send
```

`--expires` takes a date (`2027-01-31`, meaning through the end of that day) or a span (`30d`, `6m`, `1y`); omit it for
a perpetual license. `--dry-run` prints the request. Without `--send` the code is only printed, which is what you want
when you're pasting it into a reply yourself.

**Backdating (`--issued-at`, the route's `issuedAt`)**: `2026-03-14` (start of that day, UTC) or an exact timestamp. It
goes into the signed key's `issuedAt` and the row's `issued_at`; `claimed_at` stays the moment we wrote the row, so the
listing's order and the audit trail stay true. Use it for a replacement, with the ORIGINAL purchase date (Paddle's
`billed_at`): a purchase-anchored term like "updates for a year" will read the key's `issuedAt`, and a replacement must
not restart it.

- **Refused in the future**, by the script and by the route. There's no floor, so the script echoes the date back to
  catch a typo'd year.
- **Decision: an `--expires` span counts from the issue date** (`scripts/license-dates.js`): "bought 2026-03-14 for a
  year" ends 2027-03-14, not a year after the reissue. A bare `--expires` date is an end date and ignores the issue
  date. The route still refuses an expiry already past, so a replacement whose term ran out is refused rather than born
  expired.
- **Replacing a purchase's key** (for example, the wrong company name): mint with `--org`, `--issued-at` the purchase's
  `billed_at`, the purchase's `--expires` shape (none for perpetual), and a note naming the `txn_` it replaces. The
  original key keeps validating: `/admin/revoke` refuses `txn_` ids (refund it in Paddle to kill it).

**The update window (`--updates-until`, the route's `updatesUntil`)**: a day (`2029-12-31`) or `forever` (`null` in the
route). Left out, it's a year from the issue date, or the whole term where `--expires` is later. A day before the issue
date is refused.

- **The answer echoes the window**, and the script warns loudly when it isn't the one asked for: an older server drops
  the field without a word.
- **The license email names the window**, and says "one year of updates" only for the year that starts that day. A
  backdated replacement gets its last day instead. A dated license's email brings up updates only when they stop before
  the license does.
- **Reissuing an exempt license**: pass `--updates-until forever`. The note alone changes nothing.

- **A note is required**, in the script and in the route. A free license nobody can explain later is worse than no
  record, and this table is the only place that explanation can live.
- **The type follows the expiry**, exactly as it does for a purchase: dated → `commercial_subscription`, undated →
  `commercial_perpetual`. An explicit `type` is accepted only when it agrees, so "perpetual until March" is
  unrepresentable.
- **A rejected email answers 502 with the code in the body.** The license exists and works; only delivery failed, so the
  script prints the code to hand over rather than inviting a second mint.
- **The email says what's true of THIS license.** `sendLicenseEmail` takes `expiresAt` and `issuedManually`, which pick
  between three validity sentences (perpetual, dated, renewing) and drop the thanks-for-your-purchase opener for a
  license nobody bought. ❌ Never let the subscription wording reach a dated license: a prospect forwards this mail to
  their IT department, and "will auto-renew" on an evaluation that simply stops is the sentence that ends a deal. Pinned
  by `../email/license.test.ts`.
- **Every license email carries each seat's full key** ("Offline key") under its short code, and `/admin/generate`
  returns `fullKey` (the mint script prints it). A Paddle resend reads the keys back from KV (`readStoredLicenses`); a
  code missing there still goes out alone rather than holding the email back.

**Revoking** (`/admin/revoke`) sets `revoked_at` and deletes the short codes from KV:

```bash
node apps/api-server/scripts/revoke-license.js --code CMDR-XXXX-XXXX-XXXX
```

The code stops activating immediately; machines already running on it fall back to Personal at their next successful
check (within seven days when online). The full key from the email still verifies offline, so a Mac that never reaches
the server keeps the license: the app drops a license only on a signed `invalid`, never on silence. Reinstating means
minting a new license, there's no un-revoke. It takes `--transaction-id` too, and ❌ refuses a `txn_` id: refund or
cancel a real purchase in Paddle instead, so Paddle's books and our ledger never disagree. A full refund revokes the
license on its own (§ Refunds).

**Both scripts read `ADMIN_API_TOKEN`** from sops (`secret CMDR_ADMIN_API_TOKEN`) or the env var of the same name, never
from an argument, so the credential stays out of shell history.

**Gotcha: device tracking doesn't run on the manual path.** The fair-use alert resolves the customer through the Paddle
API, and a manual license has no Paddle customer. A shared hand-issued key is therefore invisible to the 6-device alert;
revocation is the lever.

## The licenses listing (`GET /admin/licenses`)

What the private dashboard's Licenses page reads, and the only place any question about license codes can be answered:
Paddle's dashboard knows about money, not about codes, activations, or anything we handed out by hand. One call returns
every row of the ledger (`listLedger`, newest claim first, capped at `ledgerListLimit` = 1000) with its columns mapped
to camelCase, plus a computed `state`.

`classifyLedgerEntry` (pure, unit-tested) decides the state, in this order:

- `revoked`: `revokedAt` set, by `/admin/revoke` or by a refund (§ Refunds). Its codes are gone from KV by design.
- `expired`: past `expiresAt` (or an unreadable one, the same call `classifyManualLicense` makes, so the page and the
  app never disagree in front of the same person). Only a hand-issued license carries an expiry.
- `unfinished`: claimed, never minted. A delivery that died, or one in flight this second.
- `undelivered`: minted but never emailed, and only for a `paddle` row: someone paid and is waiting. A manual license is
  often deliberately not emailed (the code goes into a reply by hand), so the same shape there is normal.
- `active`: everything else.

**`active` on a Paddle row means "we fulfilled this purchase", never "the subscription is still running."** Only Paddle
knows the latter, and asking it per row would cost one API call per license on every page load. The vocabulary is
therefore deliberately NOT `/validate`'s (`active` / `expired` / `invalid`); for a manual row the two agree, except that
`/validate` calls a revoked license `invalid`.

**The orphan check is the point of reading KV at all.** The endpoint scans the `LICENSE_CODES` namespace (paging through
`list`, keeping only keys that match the short-code format, since device sets and the activation counter share the
namespace) and reconciles it against the ledger both ways:

- `orphanCodes`: in KV, explained by no row. A license handed out before the ledger existed, or minted by a delivery
  that died before recording it. Someone may be holding one, and nothing in our records says whether it ever worked.
- `missingCodes`: on a row, absent from KV, so it can't be activated. Revoked rows are excluded, since revoking deletes
  their codes on purpose.

Both are read-only observations. ❌ Don't make this endpoint repair what it finds: an orphan needs a human to decide
whether to honor, ledger, or ignore it.

### Editing a note (`PUT /admin/licenses/:transactionId/note`)

The dashboard's edit dialog, and the only write on the listing side. It takes the WHOLE note rather than appending: the
dialog opens holding what's already there, so the person edits in place and saves the result.

Any row, either source. A purchase starts with no note at all, and this is the only way one gets there, which matters
because a fact about a sale ("first purchase ever", "asked about SFTP on 2026-09-16") has nowhere else to live beside
the license it's about. Paddle holds the money and knows nothing else.

- A blank or whitespace-only note clears a `paddle` row's note, so the dialog needs no separate clear control.
- The same blank on a `manual` row is refused (`manual_needs_note`). Minting refuses without a note for a reason, and an
  edit that could blank it would walk straight around that guardrail.
- The cap is `maxLicenseNoteLength` (`types.ts`), shared with minting so a note written at mint time can always be
  edited back to its own length.

**The dashboard's copy of the note belongs to the LICENSE, not the person.** Who someone is, what they said, and what
they're worth commercially live in David's vault; a second home for the same material gives two half-complete records
and no rule for which one to trust.

## License backups

`handleLicenseBackup` (cron, 00:00 UTC, first in the daily block) writes one R2 object per day under
`backups/licenses/YYYY-MM-DD.json`. `license-backup.ts` owns it.

**Why it exists is the asymmetry between the two stores.** D1 carries 30 days of Time Travel, so the ledger survives a
mistake on its own. KV carries no point-in-time recovery at all, so losing `LICENSE_CODES` loses every signed key while
the rows describing them stay. Reconstructing a key from a row is not reliable either: it needs the signing key, and
older rows lack fields the payload carries (the signed name, and on purchases before the two were aligned, the exact
`issuedAt`). The snapshot therefore holds BOTH halves and is restorable on its own, with no signing key and nothing
re-minted:

- `licenses`: every ledger row, oldest first, through `readWholeLedger` (uncapped, unlike `listLedger`: a listing that
  truncates costs a scroll, a backup that truncates loses a license).
- `keys`: every short code in KV with the record stored under it, **including codes no ledger row explains**. Those are
  the ones nothing else could restore.

A restore writes each `keys` entry back under its code and each `licenses` row back into `license_issuance`. A row
without `updatesUntil` goes back as `'unset'`, ❌ never as NULL, which would mean updates forever. There is no restore
script: doing it by hand from a known-good day is the point, and a script would be the more dangerous half.

- **The prefix is load-bearing.** `backups/` sits outside `error-reports/`, which the eviction sweep, both size
  watermarks, and the bucket's 90-day lifecycle rule are scoped to, so nothing here is swept, counted, or expired.
- **Append-only, deliberately.** Nothing prunes these; each day is a few kilobytes. Add a rule when there are enough
  objects for one to be worth writing.
- A second run on the same day overwrites that day's object, so a retried tick can't leave two versions of one day.
- A key that vanishes between the KV list and the read is left out rather than stored as null: the snapshot says what
  existed, and a null would read as a license with no key.

## Webhook verification

`verifyPaddleWebhookMulti` tries both `PADDLE_WEBHOOK_SECRET_LIVE` and `PADDLE_WEBHOOK_SECRET_SANDBOX` when verifying
incoming webhooks. This is a safety net; in practice the sandbox dashboard sends webhooks only to the sandbox
destination (ngrok for local dev), and the live dashboard only to `api.getcmdr.com`. If a sandbox webhook somehow
reaches the production endpoint (or vice versa), it still verifies rather than silently failing. Costs one extra HMAC
check on mismatch.

**Price ID → license type mapping:** `getLicenseTypeFromPriceId()` (`paddle-api.ts`) maps Paddle price IDs (from
`PRICE_ID_*` env vars) to license types. Unknown price IDs fall back to `commercial_subscription` for backwards
compatibility.

## Refunds

**Why a webhook:** a refund in Paddle is an adjustment that leaves the transaction itself `completed`, so
`getSubscriptionStatus` keeps answering `active` for a refunded one-time purchase. Only our own record can say
otherwise. `refunds.ts` handles `adjustment.created` and `adjustment.updated` on the same `/webhook/paddle` route,
behind the same HMAC check and 300 s replay window (§ Fulfillment).

**How it reaches the Mac:** the webhook sets `revoked_at` on the purchase's `license_issuance` row (and deletes its
codes from KV, so they stop activating). The `txn_` path of `/validate` reads that column BEFORE asking Paddle, strips
the seat suffix first so every seat of the purchase goes together, and answers a signed `invalid`. That's the one answer
the app drops a perpetual license on (`apps/desktop/src-tauri/src/licensing/DETAILS.md` § Signed validation answers),
within its seven-day check. A ledger read that throws answers 502, like a Paddle outage. Whether a license is active,
expired, or which type it is comes from Paddle, with the one exception in § Refused lookups.

**What revokes** (pure `classifyAdjustment`, unit-tested):

- **Approved full refund: revokes.** `type: full`, or (with no `type`, which Paddle's schema allows) every line item
  `full`. Pending refunds wait: most live refunds need Paddle's approval, which arrives as `adjustment.updated`. A
  rejected one never moved money.
- **Partial refund: records only.** Decision: in practice it's a goodwill amount or a price correction, and which seat
  of a multi-seat purchase an amount stands for is unknowable. A human who reads it as "two of five seats returned" has
  no per-seat revoke today; that'd be new work.
- **Approved chargeback, full or partial: revokes.** Decision: the buyer took the money back through their bank instead
  of asking, which isn't the goodwill case.
- **`chargeback_warning`, credits, and every `_reverse`: record only.** A warning moves no money yet. A
  `chargeback_reverse` (Paddle won the dispute) does NOT reinstate: revocation is one-way everywhere, reinstating means
  minting a new license by hand. Paddle then marks the original chargeback `reversed`, so the listing shows it with
  `revokes: false` beside a revoked license, which is the cue for that human.

**Idempotent by construction:** the adjustment is upserted on its `adj_` id and only moves forward in Paddle's own
`updated_at` order (retries are independent, so `created` can land after `updated`); `revokePaddleLicense` keeps the
first `revoked_at`; the KV deletes run on every delivery, so a retry finishes a delivery that died between the two.

**A refund can beat its own fulfillment.** If the purchase has no ledger row yet (its `transaction.completed` still
being retried), the revocation inserts one, born revoked. The late fulfillment then classifies it `revoked` and mails
nothing. An adjustment that doesn't revoke never creates a row.

**Admin-visible record:** `license_adjustments` (migration `0021`) keeps every adjustment at its latest status, with
Paddle's reason and amount. `GET /admin/licenses` returns each beside its license (`adjustments`, with a computed
`revokes`), plus `unmatchedAdjustments` for transactions no row describes (a pre-ledger purchase). Paddle's dashboard
stays the source for the money itself.

**Paddle setup:** both notification destinations (live and sandbox) must subscribe to `adjustment.created` and
`adjustment.updated` next to `transaction.completed`. Without them nothing arrives, and only the daily comparison (§
Comparing with Paddle) says so.

**Validation error granularity:** `paddle-api.ts` throws `PaddleApiError` on everything but a verdict (§ Trusting
Paddle's answer) and returns `null` when Paddle says there's no such transaction. That's what lets `/validate` answer
200-invalid versus 502-upstream, and the desktop app keep a valid cached "active" through a transient Paddle outage
instead of overwriting it with "invalid".

**Activation counter:** `/activate` increments a KV counter at `_meta:activation_count` on each successful activation,
read by `/admin/stats`. Read-then-write, so it races under concurrent activations (KV has no atomic increment); the
count is approximate by design. It starts from zero when deployed; initialize via the CF API if a historical count is
needed.

## Trusting Paddle's answer

**Rule: `/validate` signs a verdict only on an answer that is surely Paddle's about this purchase.** Anything else is a
temporary upstream problem: 502, so the app keeps the license it had. A signed `invalid` or `expired` drops a paid
license to Personal, and a wrong `active` gives one away, so a garbled 200 may cause neither. `paddle-api.ts`:

- **`invalid` needs a 404 with Paddle's `error.code: "not_found"`.** A proxy's 404 page and `invalid_url` (what a moved
  endpoint would answer for everyone) say nothing about the purchase. Paddle answers `invalid_url` for a malformed
  `txn_` id too (verified 2027-01-02, a GET): that's 502 as well, and only a key we never minted carries one.
- **A 200 needs, for both lookups**: complete JSON, a `data` object, and `data.id` equal to the id we asked for.
- **A transaction also needs** a status Paddle documents, and `subscription_id` as a string or an explicit `null`: it
  decides one-time or subscription, so a missing one would turn a subscription into a license forever.
- **A subscription also needs** a status Paddle documents (an unknown one used to count as `expired`), and a billing
  period with a readable end. Paddle leaves the period `null` only for a paused or canceled one.
- **A new Paddle status means 502s, not lost licenses**: add it to `transactionStatuses` or `subscriptionStatuses`.
- **The log names the lookup and what was missing** (`UnreadableReason`), ❌ never a value from the body.

Tests: `refused-lookup.test.ts`.

## Refused lookups

**Rule: the ledger never grants a Paddle license, except where Paddle refuses the lookup.** When Paddle answers 403 for
the transaction, `answerForRefusedLookup` (`licensing.ts`) answers `active` from the ledger, signed as usual, with the
ledger's name and end of updates. Decision (David, 2027-01-02).

- **Why**: a refusal says nothing about the purchase, and it can last. Without an answer, the license keeps working on
  its own signature, but the app never learns until when its updates run, and asks again at every trigger.
- **Why a one-time purchase is safe to answer**: it never ends, so the only thing that can change it is a refund or a
  chargeback, and those reach the ledger. A subscription's state is known only to Paddle, so it's never answered.
- **What qualifies**: a `paddle` row whose stored type is `commercial_perpetual` (written once the keys are minted), no
  `revoked_at`, and no recorded adjustment that revokes (`hasRevokingAdjustment`, for a delivery that died between
  recording the refund and revoking). Everything else stays 502, so the app keeps what it had.
- **❌ A 403 never becomes `invalid`.** Paddle also answers 403 to an API key it doesn't accept (a sandbox key on the
  live API: verified 2027-01-02, a GET with each), so that would revoke every Paddle license over a bad key.
- **Only a 403 on the transaction lookup** (`PaddleTransactionRefusedError`). Paddle's `not_found` is still `invalid`;
  any other status, a timeout, or a refused subscription lookup is still 502.
- **No device tracking** on this path: the fair-use alert names the customer from Paddle's answer, and there is none.
- **The log line** carries the status and Paddle's error code, or `not JSON` (a block page, not Paddle's API). ❌ Never
  Paddle's `detail`, which quotes the transaction id.

**So tracking refunds matters more.** A missed refund webhook always left a refunded one-time license `active`, because
Paddle keeps its transaction `completed`; here we sign that `active` from our own record, so the ledger is the only
check left. What would show a missed one today: Paddle's own delivery log, or an ops alert once three webhooks in a
digest window fail their signature (`../report-digest.ts`), and, within a day, § Comparing with Paddle.

## Comparing with Paddle

`refund-comparison.ts` compares the ledger with Paddle once a day and tells David about every mismatch. It's what
notices a refund webhook that never arrived: a missing event subscription, or a delivery that ran out of retries.

**❗ It only alerts. ❌ Never make it revoke, reinstate, or edit a license or an adjustment** (David, 2027-01-02): it
writes its own position (`refund_comparison`, migration `0040`) and `license-mismatch` ops events, nothing else. A test
compares both ledger tables before and after.

**What it reports** (`MismatchKind`), each naming the transaction, like a `sale-notice-failed` alert does, and the
adjustment:

- `refunded-but-active`: an approved full refund or a chargeback in Paddle (`classifyAdjustment`, the webhook's own
  rule), and a license nobody revoked. The one that costs money.
- `adjustment-missing`, `adjustment-outdated`: Paddle has an adjustment, or a newer status, that we never heard of. The
  license may be fine; the webhook isn't.
- `purchase-not-paid`: a working license whose purchase Paddle canceled, never got paid for, or doesn't know.
- `purchase-is-subscription`: a one-time license in the ledger that's a subscription in Paddle. Where Paddle refuses the
  lookup, we'd sign it `active` after a cancellation.
- `revoked-without-refund`: a revoked purchase with no approved full refund or chargeback on record.

**A canceled subscription isn't a mismatch**: the ledger doesn't say whether one runs, `/validate` asks Paddle each
time, and a refused lookup never answers for a subscription.

**What to do about one**: check the purchase in Paddle's dashboard first. If its webhook is at fault, replay the
notification (Paddle's `POST /notifications/{id}/replay`, for 90 days), which runs the usual `processAdjustment`, and
check that the destination subscribes to both `adjustment.*` events (§ Refunds, Paddle setup). With no notification to
replay there's no tool: `/admin/revoke` refuses `txn_` ids, so changing the ledger by hand is David's call.

**How often**: an unfixed mismatch alerts again after a week, except the kinds that leave no paid-back license working
(`alertsOnlyOnce`), which may have no fix. A run sends at most `maxAlertsPerRun`, then says how many wait for the next
pass; `refunded-but-active` always goes.

**How it runs:**

- **On the three-hour tick, before the digest**, so a mismatch is in that tick's email. It does its work on the first
  tick of the UTC day; the later ones retry after a failure or go on with a long pass.
- **Every pass reads everything, oldest first**: all of Paddle's adjustments, then all our purchases. That's the overlap
  between two passes, and it's whole on purpose. Paddle can only sort adjustments by id, so a window by date would miss
  a refund approved, or a chargeback decided, long after it was created.
- **Bounded**: `maxRequestsPerRun` requests of 50 adjustments or 30 purchases. A longer pass saves its place after each
  page and goes on at the next tick.
- **A change from the last hour waits for the next pass**, since its webhook may be on the way.
- **Alerts are stored before the place is saved**, with `insertOpsEvent`, which throws: a run that dies in between
  repeats a page, never skips one.
- **An answer it can't read throws**, ❌ never counts as "no refunds".

**When it stops working**: a failed run alerts on its first failure (`cron-failure`, and healthchecks.io). On the 12:00
UTC tick, `checkRefundComparisonFreshness` throws when today's pass hasn't finished, for a run that was stopped halfway
or a pass that can't keep up (then raise `maxRequestsPerRun`). A tick that never ran is healthchecks.io's
(`../../DETAILS.md` § Cron alarms).

**The Paddle key** needs `adjustment.read` and `transaction.read`. Without one, Paddle answers 403 and the alert names
it.

## Device tracking (fair use)

On each `/validate` call with a `deviceId`, the server tracks the device in KV (`devices:{seatTransactionId}`) and logs
to Analytics Engine (binding `DEVICE_COUNTS`, dataset `cmdr_device_counts`). Devices older than 90 days are pruned on
each write. If 6+ devices are active and no alert was sent in the past 30 days, an internal email goes to
`legal@getcmdr.com` via SMTP2Go. The KV value stores a `DeviceSet` of device hashes → last-seen timestamps plus an
optional `lastAlertedAt`. Tracking is per SEAT: each seat in a multi-seat purchase has its own transaction id and its
own 6-device allowance.

**Decision: no hard enforcement of device limits.** The server never rejects a validation because of device count.
Suspension is a manual decision after human review; the goal is detecting obvious key sharing (one key on 6+ devices),
not restricting legitimate power users. The threshold is 6 because 3-4 Macs is normal, 5 is plausible, 6 is hard to
explain as one person, and it isn't published in the ToS to avoid gaming.

## Decisions

**`PADDLE_ENVIRONMENT` controls sandbox versus live routing**, rather than inferring from transaction ids. Both
environments use the same `txn_` prefix, so an explicit env var is the only unambiguous signal. `wrangler.toml` defaults
to `"sandbox"` for local dev; the deployed worker overrides to `"live"` via a wrangler secret.

**Price IDs live in env vars (`PRICE_ID_*`)**, not code: sandbox and live Paddle accounts have different ids for the
same products. `.dev.vars` carries sandbox ids, wrangler secrets carry live ids.

**Paddle as Merchant of Record** (not Stripe, Gumroad, LemonSqueezy, or Polar): all-inclusive pricing (5% + $0.50, no
hidden non-US or EU payout fees), aggregate monthly payouts (one invoice for the accountant instead of per-transaction),
global VAT/GST calculation and remittance, established reputation (Sketch, etc.). On a $29 sale: $1.95 fee → $27.05 net.
At 30k sales that saves ~$7k/year versus LemonSqueezy. Stripe was rejected because a solo dev handling VAT in 27+ EU
countries is impractical (Stripe is a payment processor, not an MoR).

**Commercial prices use `external` tax mode**, so commercial customers pay tax on top of the listed price. Configured
per-price in the Paddle dashboard (both sandbox and live).

## Sandbox runbooks

**Expose the local worker via ngrok** (for Paddle sandbox webhooks):

```bash
ngrok http 8787 --url unsickerly-acclivitous-lala.ngrok-free.dev
```

The ngrok domain is stable across restarts, and the Paddle sandbox notification destination already points to
`https://unsickerly-acclivitous-lala.ngrok-free.dev/webhook/paddle`.

**Generate a test license key.** Point the mint script at the local worker:

```bash
node apps/api-server/scripts/mint-license.js --email test@example.com --org "Test Corp" \
  --note "local testing" --api http://localhost:8787
```

It returns a short code like `CMDR-ABCD-EFGH-1234`. Local `/validate` needs the local D1 to have the table, so run
`wrangler d1 migrations apply TELEMETRY_DB --local` once. These keys validate for real (against the local ledger),
unlike a Paddle purchase; for an end-to-end run through Paddle itself, use the sandbox checkout flow described in
[testing Paddle checkout](../../README.md#testing-paddle-checkout).

Frontend counterpart: `apps/desktop/src/lib/licensing/CLAUDE.md`.
