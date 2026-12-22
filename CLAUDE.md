# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## What this is

Practice management for a **single-vet German veterinary practice**, deployed as **one container
image plus PostgreSQL** on a Raspberry Pi (the image is built on the Pi itself; no registry).
Single user, no multi-tenancy, no runtime services beyond Postgres. The vet works on a laptop
*and* on a Pixel 9a during house calls — both viewports are first-class.

**One person, one thing at a time** (decided 2026-12-22): k-vet is not built for several users
working at once. Races between two requests of different people are not a defect here — no locks
and no concurrency tests for them. What one person can cause alone still counts: a double click, a
slow request overtaken by the next, the mail job running while they work.

Three documents outrank your judgement and each other in this order:

1. `.specify/memory/constitution.md` — hard rules (no `unwrap`/`expect` in Rust library code,
   tests mandatory, auto-save everywhere, responsive both viewports, invariants in the database,
   de-DE default with locale-aware formatting *and* parsing).
2. `requirements/*.md` — domain truth (`logic.md`, `prices.md`, `datamodel.md`,
   `global settings.md`, `testing.md`, `vet-practice-webapp-tech-decisions.md`). A conflict with
   the constitution is resolved by amending one of the two, never by ignoring it.
3. `specs/001-vet-practice-app/` — the spec, plan, data model, research and the task list this
   implementation followed (all 85 tasks complete). `spec.md` FR-xxx / SC-xxx numbers are cited
   in code comments and tests; keep citing them.

`README.md`, `docs/installation.md` and `docs/templates.md` are the user-facing docs — update
them when behaviour they describe changes.

## Commands

Postgres for development and tests:

```bash
docker compose -f docker-compose.dev.yml up -d db      # postgres://kvet:kvet@localhost:5432/kvet
export DATABASE_URL=postgres://kvet:kvet@localhost:5432/kvet
docker compose -f docker-compose.dev.yml exec db createdb -U kvet kvet_e2e   # once; E2E connects through it to make its own
```

Backend (`k-vet-backend/`), the same gates CI runs:

```bash
cargo fmt --check
cargo clippy --all-targets --all-features -- -D warnings
cargo sqlx prepare --check -- --all-targets     # committed .sqlx/ must match the queries
cargo test                                      # unit + integration, real Postgres
cargo run                                       # API on :8080 (KVET_CONFIG or ./config.toml)
cargo run -- --hash-password                    # argon2id hash for [auth] password_hash
# no reset flag: drop and recreate the database in Postgres, migrations run at start

cargo test --test api                                       # all integration tests (one binary)
cargo test --test api invoices::                            # one area (a module per former file)
cargo test --test api invoices::creating_an_invoice_allocates   # one test
cargo test --lib money::                                    # unit tests of one module
```

Frontend (`k-vet-web/`):

```bash
npm run dev            # :5173, proxies /api to :8080
npx tsc --noEmit && npx biome check && npx knip && npm test
npx biome check --write src                       # format + autofix
npx vitest run tests/format.test.ts -t "en-US"    # one test file / one case
```

End to end (`e2e/`) — runs the **real binary** against a real database:

```bash
cd k-vet-web && npm run build                        # the binary serves dist/ from disk
cd ../k-vet-backend && cargo build
cd ../e2e && DATABASE_URL=postgres://kvet:kvet@localhost:5432/kvet_e2e npx playwright test
npx playwright test core-loop --project=desktop      # one spec, one viewport
npx biome check --write && npx tsc --noEmit && npx knip   # lint, format, typecheck, unused code
E2E_WORKERS=1 npx playwright test                    # one worker (default 4, CI 2) — for debugging
KVET_BINARY=../k-vet-backend/target/release/k-vet-backend npx playwright test   # release check
```

`e2e/biome.json` extends `k-vet-web/biome.json`, so the specs follow the app's style, and
`e2e/knip.json` finds unused code there (its Playwright plugin knows the specs); CI runs
`npx biome ci` and `npx knip` in `e2e/` too.

Each Playwright worker starts its own backend on its own database (`fixtures/backend.ts`):
`kvet_e2e_w<n>`, dropped and created fresh on the server `DATABASE_URL` names, a config of its own
with `server.web_dir` pointing at `k-vet-web/dist` (`KVET_WEB_DIR` overrides it). `global-setup.ts`
only fails fast when the binary or `dist/index.html` is missing — so a stale or missing frontend
build is reported instead of serving 404s — and starts the one fake Google all workers share.

The deployment image (`Dockerfile`, `deploy/`) is a separate path: three stages
(node → rust → `ubuntu:noble`), built on the Pi, with `config.toml`, the templates dir and the
attachments dir bind-mounted. It runs as uid/gid 1000 (noble's own `ubuntu` user), and
`docker-entrypoint.sh` only seeds missing templates and execs the binary. Every startup check
(config present and readable, attachments dir writable) lives in the binary, with the real
config parser — keep it that way; a shell copy of those checks drifted once already.
`docker-compose.dev.yml` is for development only — nothing deploys with Compose. `up -d db` starts
the development database alone; a plain `up` also builds the image and runs it against it on
`127.0.0.1:8080` (root `config.toml`, named volumes for templates and attachments).

## The contract pipeline (never edit generated files)

`src/api/*` handlers with `#[utoipa::path]` → `cargo run --bin export-openapi > openapi.json` →
`npm run generate:api` (orval) → `k-vet-web/src/api/generated/`. Both artefacts are committed and
`scripts/check-codegen-drift.sh` fails CI on any diff. After touching a handler signature,
request body or response type:

```bash
cd k-vet-backend && cargo run --quiet --bin export-openapi > openapi.json \
  && cargo sqlx prepare -- --all-targets
cd ../k-vet-web && npm run generate:api
```

A new endpoint needs three registrations: the route in `src/api/<module>.rs::routes()`, the
module merged in `src/api/mod.rs`, and the handler listed in the `paths(...)` block in
`src/lib.rs`. Every `#[utoipa::path]` **must** carry an explicit `operation_id` — orval derives
hook names from it and silently collides otherwise.

## Backend architecture

`src/main.rs` is a thin wrapper; the whole application lives in `src/lib.rs::build_app()` so
integration tests drive the real router in-process. Layers, outermost first: request body limit →
session (`tower-sessions` with a hand-written `PostgresSessionStore` — the upstream store pins
sqlx 0.8) → metrics → tracing, and around all of them `x-kvet-version: <version()>` on every
response (the update notice reads it). `/api/*` is behind `auth::require_auth`; `/healthz` and `/metrics`
are open; everything else falls through to `static_assets::handler`, which serves
`server.web_dir` from disk with an `index.html` fallback for client-side routes (its `resolve()`
is pure and unit-tested, including path-traversal refusal).

- `src/domain/money.rs` — the money law: AMPreisV § 3/§ 4/§ 10 drug pricing bands, GOT § 10
  Wegegeld `max(km × rate, minimum) × multiplier(1–3)`, VAT per rate, rounding. Pure functions,
  worked-example tests carrying `⚠ FOR VET REVIEW` comments — those are answered by **`review.md`**
  at the repository root, a German, code-free checklist for the vet; keep it in step when the
  worked examples change. **Do not compute money anywhere else** — templates and the frontend only
  place pre-formatted strings.
  Which AMPreisV rule applies is chosen per drug by `drug.human_drug`: § 3 Abs. 1 Satz 3 (the
  Abs. 3/4 bands) for a veterinary medicine, Satz 2 (3 % + 8,10 €) for a human one used on an
  animal. `drug.not_a_medicine` ("Kein Medikament", migration 0045) takes a drug out of the
  AMPreisV altogether: the vet types the pack's net price, a Teilmenge is proposed pro rata
  (`money::subset_share`, `drugs::recompute_prices`), independent of "Ohne Bestand".
  `[pharmacy] subset_never_below_proportional` is a deliberate, off-by-default deviation
  that can exceed the statutory maximum — see `requirements/prices.md`.
  **Prices are net**, the gross is derived (`add_vat`). This is what the fee schedules compute in,
  and it is why migration `0009` exists: the GOT catalogue's published *net* fees had been imported
  into a column called `gross_price`, so every GOT position was billed ~16 % too low. The invoice
  still prints gross columns: VAT is rounded **per line** and summed (*horizontale Berechnung*, one
  of the two roundings § 14 UStG practice accepts), so a line's gross is `net + vat` exactly and the
  column adds up to its VAT group by construction — never re-derive a gross amount by multiplying.
  The one way back is `net_for_gross`: a position's price is typed gross (after the factor) and
  stored as the net that comes closest — the nearest below when no net in cents gives it exactly.
- `src/domain/stock.rs` — FEFO allocation and the append-only movement ledger. A dispense is a
  *draft* until an invoice with it is accepted (`freeze_treatment` sets `frozen_at`, migration
  0046), then *frozen* and never deleted. Positions stay editable after the release: a changed
  line reverses its frozen dispenses with linked corrections (`reverse_line`) and books new
  drafts (`rewrite_draft_dispenses`); a deleted line's frozen dispenses are reversed and kept,
  detached, by the trigger `treatment_item_keeps_frozen_dispenses`. Only the animals are fixed
  while the invoice is released (`ensure_animals_editable`). A drug line counts
  **base units dispensed** from the drug's **original** packaging (migration 0039) and takes them
  off that packaging's lots; a line billed before 0039 (`pack_size` NULL) still counts
  packagings, `quantity × packaging.quantity` (`stock::Dispensed`, `stock::stock_target`).
- `src/api/dispense.rs` + `money::dispense_rows` — how a drug line is billed: whole packs at the
  pack price, the rest at the smallest Teilmenge's price pro rata, two invoice rows each with its
  own VAT. The line pins pack size, Teilmenge size and price and `drug.freely_divisible`
  ("Beliebig teilbar"); `dispense::check` refuses a rest off the Teilmenge's steps wherever a
  quantity is typed (line, Behandlungsgruppe, Preisauskunft, Mitbringen), and each of those
  reports the drug's `DispenseRule` so the page can say "in Schritten von 10 ml". The picker
  offers a drug once, as its original packaging.
- `src/api/invoices/` — `lifecycle.rs` (the steps), `document.rs` (what the PDF says), `files.rs`
  (downloads), `delivery.rs` (the mail), `mod.rs` (one invoice, the list). Lifecycle
  `created → accepted → sent → submitted`, or `cancelled`.
  Releasing is refused while the PDF is missing or out of date (`invoice.pdfStale`), and
  `total_gross` is stored with the PDF — an invoice's total is never read off today's lines.
  Updating a created invoice keeps its number; updating a released one cancels it and burns the
  number (`domain/invoice_number.rs` allocates from the configured pattern, counter scoped by the
  pattern's date parts, never reused) — **keeping the stock**: the lines still hold what was
  dispensed, so an invoice can be corrected any number of times. Only a Storno (`cancel`) gives
  the dispenses back — also of the unreleased correction of a released invoice, which leaves none
  to hold them — and accepting the invoice issued after it books them again
  (`stock::book_given_back`, refused with `invoice.stockShort` when the lots are empty). Every
  step is timestamped. A cancelled invoice's PDF is stamped "Storniert" once (`pdf::stamp_cancelled`,
  `cancelled_pdf`, migration 0055) and kept; the correcting invoice names it (`replaces_invoice_id`)
  and can mail it along (`with_replaced`), else `send-cancellation` mails it on its own with the
  `[invoice.cancellation_email]` template — a file the practice supplies, not in the repository.
- `src/api/treatment_items.rs` — which animal a line belongs to is its *service's* call:
  `service.per_visit` ("pro Termin": house call, Wegegeld) puts the line on the visit, every
  other line names an animal. The line keeps a `per_visit` snapshot that a CHECK ties to
  `patient_treatment_id IS NULL`, so it moves between animals but never to or from the visit.
- `src/pdf/` (Typst) and `src/mail/` (minijinja + lettre) — see `docs/templates.md`. Only the
  fonts embedded in the binary are available; an email template's subject is configured beside
  it in `config.toml` (`subject`, required), and the file is the body.
  Email templates are listed in `config.toml` (`[[invoice.email_templates]]`, name + file, the
  first the default) and live in the templates folder (`KVET_TEMPLATES_DIR`, the container's
  `/etc/k-vet/templates`); files are read when a mail is rendered, and a missing one is shown in
  the app rather than stopping the start.
- `src/jobs/mod.rs` — in-process scheduler: nightly at 03:00 rebuild picker weights and delete
  abandoned drafts (an undated appointment only when nothing at all was entered: stubs are the
  vet's to-do list), archive customers whose animals have all died (`[customers]
  archive_after_death_days`, off unless set; `customer.archived_for_death` makes each death
  count once), monthly sweep of unreferenced attachments and of
  stored files no row knows (`sweep_stray_files`; deleting a record with files calls
  `attachments::remove_unused_files` itself); every five minutes the invoice
  mail queue (`send_queued_mail`). Each job is a plain async function so tests call it directly
  (`TestApp::state`; `common::MailServer` is a fake SMTP server that can refuse).
- `src/api/price_quotes.rs` — Preisauskünfte (migration `0032`): a quote is a draft until it has
  a customer; its lines are priced with `catalog_line`, `travel_price` and `money::price_line`
  (as `load_items` does) and keep those prices as quoted, while `GET` reports today's
  beside them. `apply-quote` inserts through `treatment_items::insert_item` with
  `LineValues::Pinned`, carrying the quoted price. Open quotes are cleaned up 28 days after their last change
  (`jobs::cleanup_abandoned_drafts`); `/price-quote/distance` is read-only.
- `src/dav/` — the appointments as a CalDAV calendar and the customers as a CardDAV address
  book for the vet's phone (`[dav] enabled`, migrations `0036`/`0037`), routed at `/dav` outside
  `/api` with HTTP Basic against the `[auth]` login (`auth::check_login`, the login form's
  throttle). `mod.rs` serves both collections through one `Resource`/`Collection` model;
  events (`calendar.rs`) and vCard 3.0 contacts (`contacts.rs`, read with `calcard`) are
  generated on every request from the database; ETags hash that text (`object.rs`), so there is
  no sync state. What the phone writes is taken narrowly (`put`/`delete` per module): all-day and
  recurring entries go verbatim to `calendar_extra_event`; a new contact becomes a draft customer
  with `dav_origin = 'phone'` (what has no field goes into `warning_remark`); a deleted event only
  hides an appointment k-vet added anything to (`calendar_note` is its note as it arrived), and a
  deleted contact is not deleted. Only the subset a sync app
  uses: PROPFIND depth 0/1, the multiget/query reports, GET/PUT/DELETE — no `sync-collection`.
- `src/api/mail_queue.rs` — **no request sends mail.** Releasing or "E-Mail senden" queues it;
  the job delivers through `invoices::deliver`, keeps failures on the row, retries for six hours
  and stops at once on a refusal (5xx). Cancel and mark-posted drop the waiting mail.
- `src/maps/` — Google Maps (Routes, Address Validation), **the only outbound HTTP**, built only
  with `[maps] api_key` (`AppState::maps`): `hyper-util` + `hyper-rustls` on ring/webpki-roots,
  the TLS stack lettre and sqlx already use. Only addresses are sent. `src/api/travel_distance.rs`
  prefills a Wegegeld line's km — the customer's previous visit, else Google's shortest route,
  asked before any transaction opens — and `customer.travel_distance_outdated` (migration `0031`,
  set by triggers) sends a moved customer back to Google. Tests point `KVET_MAPS_ENDPOINT` at a
  fake: `common::FakeGoogle`, and `e2e/fixtures/fakeGoogle.ts` for the suite.

### Database and sqlx

Migrations in `k-vet-backend/migrations/` are the specification of the invariants: CHECK
constraints (`draft OR (…)` completeness sets), partial unique indexes, composite FKs, deferrable
position uniques, the `lot_remaining` view. Push new invariants down there and test them through
the API rather than guarding only in Rust.

sqlx 0.9 specifics that will bite you:

- Query macros are compile-time checked against `DATABASE_URL`; the committed `.sqlx/` metadata
  must be refreshed with `cargo sqlx prepare -- --all-targets` (CI runs with `SQLX_OFFLINE=true`).
  Bumping the `sqlx` crate means bumping `cargo install sqlx-cli --version …` in
  `.github/workflows/ci.yml` in the same commit — Dependabot cannot see that pin, and a mismatch
  shows up as `prepare --check` drift.
- Dynamic SQL strings are rejected. Static SQL per case; in tests wrap deliberate interpolation
  in `sqlx::AssertSqlSafe`.
- Override inferred nullability with `AS "col!"` / `AS "col?"` — `AS "col: Option<T>"` yields
  `Option<Option<T>>`, and views make every column nullable.
- `FOR UPDATE` cannot touch the nullable side of an outer join; read that column separately.

Lists load their page with one query per kind of thing (`load_many(ids)`, `= ANY($1)`, put back in
order by `common::in_order`), not one `load` per row. With `ANY` Postgres may plan an outer join the
other way round, and sqlx then takes NOT NULL columns for nullable: mark them `AS "col!"`.

### Draft rows and auto-save

There is no save button anywhere. `POST /api/<resource>` creates a `draft` row immediately so
field-level `PATCH` has something to write to; responses carry `draft` and `missing_fields`, and a
row completes itself (one-way) once its completeness set is satisfied. `PATCH` bodies use
`api::common::double_option` to distinguish "field absent" from "explicitly null".
Nothing the vet enters may live only in page state (2026-12-15): what is not finished is an
incomplete record that says what is missing, can be deleted, and is shown where it belongs. A
Wareneingang is the one record kept as a draft in a table of its own (`stock_intake_draft`,
`api/intake_drafts.rs`, `features/pharmacy/useIntakeDraft.ts`), because a lot is stock and must
never be half a lot; booking it goes through `lots::book_intake`, as a direct intake does.

Rust library code must not `unwrap`, `expect` or `panic` (denied in `Cargo.toml [lints.clippy]`);
tests may, via `clippy.toml` plus a per-file `#![allow(...)]`. `rustfmt.toml` is only `edition` +
`max_width` — run `cargo fmt`, never hand-format.

## Frontend architecture

Code-based TanStack Router (`src/router.tsx`): routes hang off an `app` layout route whose
`beforeLoad` resolves the session once and redirects to `/login`. TanStack Query is the only
server-state store — no Redux, no context for server data. Adding a page means a route in
`router.tsx` and an entry in `NAV` in `components/AppLayout.tsx` (desktop rail, phone tab bar,
overflow sheet). Pages load on demand (`page(() => import(…), 'Name')` in `router.tsx`), all but the
Übersicht and the login; one whose script is missing shows `PageError`. A page without its record
shows `RecordState` (loading / not found / not loaded, with a retry). After a write,
`lib/refresh.ts` (`treatmentChanged`, `invoiceChanged`) and `lib/stock.ts` (`stockChanged`) say
which queries to read again.

- `components/ui/richtext.tsx` + `lib/richText.ts` — the formatted texts (reason, finding, text
  blocks): TipTap with exactly the schema `domain/rich_text.rs` accepts (bold/italic/underline,
  one level of list), German typography input rules, `null` for an emptied editor. Stored as
  JSONB documents (migration `0030`); the PDF gets them as `*_blocks` plus a plain-text copy for
  older templates.
- `features/quote/` — the Preisauskunft edits a local copy (`quoteState.ts`) that `useQuoteDraft`
  saves with `useAutoSave` through `PATCH /api/quotes/{id}`, and only displays the amounts the server returns.
  Leaving an open quote is guarded with `useBlocker` (keep / discard / cancel).
- `components/PositionRow.tsx` + `ValueCell.tsx` — the positions of an appointment and a
  Preisauskunft as one ruled list (`PositionList`, a `subgrid` so columns line up and a long
  unit widens its column). A row is name · quantity (a Wegegeld line: km) · factor (services
  only) · amount · bin; everything else opens behind the name. A `ValueCell` is the whole cell
  as one button that opens a typed `NumberInput` — no −/+ steps — at least as wide as its digits
  and unit. A drug just picked keeps its quantity open and takes the focus unless the vet is
  already typing elsewhere; Enter returns to the picker, which sits *under* the list. A service
  just picked comes in closed and the picker keeps the focus: most stay 1 × at 100 %. What
  closes on blur and shrinks the page (an open value, the picker's results) waits for the press
  to be released (`lib/pointer.ts::closeWhenReleased`), or the click it was blurred by is lost.
  A missing km, a changed quote price and "Seit dem PDF geändert" stay visible while closed.
  e2e: `positions`, `position`, `openPosition`, `editValue` in `tests/helpers.ts`.
- `lib/autosave.ts` — `useAutoSave` debounces 600 ms and flushes on blur, `visibilitychange`,
  `pagehide` and unmount; it surfaces per-field server errors. Use it for every editable record.
  One save runs at a time; what failed stays queued under newer edits and is retried (network,
  5xx), a field refused with 422 keeps its error while the others are sent again, and `flush()`
  says whether everything is stored — ask it before acting on what was typed. A single number in a
  list is a `SavedNumberInput` / `SavedValueCell` (`components/SavedNumber.tsx`), which saves once
  typed, never per keystroke.
- `lib/version.ts` + `components/UpdateBanner.tsx` — the update notice. The page takes the first
  `x-kvet-version` it hears (`apiFetch` notes it on every answer) as its own release; a different
  one later shows the banner. An idle tab asks `HEAD /healthz` when shown again and every five
  minutes (`useVersionWatch`, in `AppLayout`). "Neu laden" blurs the focused field and waits for
  `writesSettled()` (no write in flight or started for 800 ms) before reloading — a write that
  does not go through `apiFetch` is invisible to it.
- `components/DataList.tsx` — one column definition renders a real table on desktop and cards on
  a phone. The card *is* a `<button>`, so per-row buttons/links go through `rowActions`, never
  into a `cell`. Row clicks ignore events from interactive elements; Enter opens a focused row.
  An `error` with rows on screen is said under them, the rows stay. Lists read through
  `lib/paging.ts::usePagedList` (fifty rows a page) with `LoadMore` under them — never a bare
  list hook, whose server default silently ends at 100.
- `components/BackLink.tsx` + `lib/trail.ts` — "Zurück" goes back through the history to the
  page the vet came from, named by that page's `PageHeader` title (remembered per history
  entry in `sessionStorage`); the `to`/`label` a page passes is only the fallback for a page
  opened from nowhere in this tab. Wizard pages leave with `useGoBack`, not a pushing navigate.
- `lib/format.ts` + `useLocaleFormat` — all user-facing numbers, dates and money go through
  these, in both directions (de-DE `1.234,56 €` / `dd.MM.yyyy`, en-US equivalents). The wire
  format is always dot-decimal strings via `toWire`; never `toFixed`/`toLocaleString` in a
  component.
- i18n: no hardcoded user-facing strings — `src/i18n/de.json` and `en.json` must stay key-for-key
  identical, de-DE is the default. `k-vet-web/tests/i18n.test.ts` is what holds that: the two
  files must match key for key and placeholder for placeholder with no empty values, and every
  key the code asks for must exist. That includes the ones the *backend* returns — it greps the
  Rust source for `AppError::field(…, "key")`, so a new field error needs its entry in both
  files or the frontend suite fails.
- Visual identity is extracted from the practice's website into CSS custom properties in
  `src/index.css` (paper/cream/ink/rust/sage/blush/line, `.numeric` tabular figures, `.eyebrow`).
  Use the tokens, not raw hex. Touch targets stay ≥ 44 px on phones.

## Testing conventions

- Integration tests are **one binary**, `k-vet-backend/tests/api/` — `main.rs` declares a module
  per area (`invoices.rs`, `stock.rs`, …); a new area is a file there plus its `mod` line. One
  binary instead of one per file cut the clean build from 283 s to 171 s and the target
  directory from 31 GB to 8 GB. The tests are `#[tokio::test]` and start with
  `let db = common::database().await; let pool = db.pool();` — each test's own database, a clone
  of a template the migrations built once (`tests/api/common/db.rs`, named after the migrations'
  checksums, so a new migration builds a new one by itself). A passed test's database is
  dropped, a failed one's kept for inspection and swept by the next run. Only the tests of the
  migrations themselves stay `#[sqlx::test(migrations = false)]`, on an empty database. They
  drive the real router through `tests/api/common/mod.rs::TestApp` (`get`/`post`/`patch`/
  `post_multipart`, cookie jar, `seed_*` helpers). Prefer these over mocking anything.
- Specs import `test` and `expect` from `fixtures/test.ts`, never from `@playwright/test` — that
  is what gives them a backend. Its worker-scoped `backend` fixture starts the binary on a fresh
  database once per worker and keeps it for every spec the worker runs, across files and both
  viewport projects; a worker replaced after a failure starts afresh. The specs of one worker
  therefore still share a database, and which specs share it changes from run to run: fixtures
  generate unique names (`fixtures/seed.ts` suffixes with a timestamp) and assertions must not
  assume global counts — `clearPendingInvoices()` is how a spec establishes a known slate. Scope
  text assertions with `.filter({ visible: true })`, because both DataList layouts are in the DOM.
- `tests/helpers.ts::navigate()` clicks the right chrome for the viewport and asserts the page
  does not scroll sideways; horizontal overflow on a phone also shrinks Chrome's page scale and
  makes fixed-tab-bar clicks miss, so keep that assertion.
- **No screen may scroll sideways** (2026-11-21). `no-sideways-scroll.spec.ts` seeds long data
  (a double-barrelled name, a long e-mail address, a long drug name with "Tablette", a long SMTP
  error) and measures every route of `src/router.tsx` on both viewports; it fails when the
  router gains a path it has no entry for — add one. Fix an overflow where it starts
  (`min-w-0`, wrapping, a box that may grow), never with a page-wide `overflow-x` clip, which
  would hide it from this check.
- `signIn(page, path?)` logs in through the API (the page's requests share its cookies) and
  opens `path`, else the Übersicht — pass the page a test starts on rather than `signIn` then
  `goto`, which loaded the app twice. The login form itself is `signInThroughForm`, used by
  `session.spec.ts`.
- The GOT 2022 catalogue (1006 positions, surgical ones hidden) is imported by migration `0008`
  and corrected by `0021`, so every test database has it — pick fixtures that cannot collide
  with it. `scripts/extract-got.py` checks the catalogue against the published schedule and
  writes such corrections; migrations only go forward, so it never rewrites `0008`.
- `docs`/spec claims are verified, not assumed: the settings E2E reads the generated invoice PDF
  back with `pdftotext` (needs `poppler-utils`).

Dependency bumps arrive as Dependabot pull requests (`.github/dependabot.yml`: cargo, both npm
directories, actions, Docker base images, compose images — patch/minor grouped, majors on their
own). orval also comes on its own: when its output changes, run `npm run generate:api` on the pull
request's branch and commit the client, or the drift check keeps it from merging. Pins stay exact; the one Dependabot cannot reach is the `sqlx-cli` version above. Node is
the `node:` tag in the `Dockerfile` — the LTS line, which Dependabot moves within its major only —
and CI reads its version from there. `@types/node` (both npm directories) and `.nvmrc` follow the
same major; moving to the next LTS changes all three together. `engines` in both `package.json`
files is the lowest Node the toolchain runs on.

## Release

A release is a pushed `v*` tag (`scripts/cut-release.sh`): CI re-runs every gate on the tagged
commit, verifies the image builds and publishes the GitHub release — nothing is pushed to a
registry. The Pi builds that tag once and `deploy/promote.sh` puts it on `k-vet@staging`, then
the identical image on `k-vet@prod`; `KVET_VERSION` in `/etc/k-vet/<instance>.env` is the only
thing that decides what an instance runs. Migrations are forward-only, so rollback is a restore,
not a restart — see [docs/releasing.md](docs/releasing.md). Practice name, structured
address, e-mail, account holder, IBAN, BIC, bank name, VAT ID, logo and CC/BCC live in the database (settings page);
mail server, invoice number pattern, currency, VAT choices, default country, payment term, `web_dir`,
the PDF template path, the email template list and the Google Maps key are operator configuration in `config.toml` (`config.example.toml` is
commented in both languages — keep it that way).
