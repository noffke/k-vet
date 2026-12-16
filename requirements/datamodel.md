# The Datamodel
Generally, all entities should have a created and updated timestamp.

## Modeling Conventions
* Entities with variants get an explicit discriminator column (enum type) — the variant is declared, never inferred from which columns happen to be NULL. CHECK constraints tie variant-specific columns to the declared type.
* XOR relations ("1 A XOR 1 B") follow the same convention: one table, a kind enum column, two nullable FKs, CHECK constraints binding each FK to its kind.
* In the application, variants map to a Rust enum and are exposed in the API as a discriminated (tagged) union.
* Master data (Customer, Patient, Drug, Drug Packaging, Service, Supplier, Manufacturer, Treatment Template) is archived (soft delete via Archived flag), never hard-deleted once referenced by invoiced treatments. Patients with a Date of Death are archived automatically. The one exception is an incomplete record (a draft, see below): it can be deleted — with what only it owns: a customer's e-mail addresses, an animal's files, a template's positions, a drug's packagings — while nothing else refers to it. A complete record is archived, never deleted.
* Addresses are structured per German conventions, stored as a column group on the owning entity: Addon (Adresszusatz, optional, e.g. "c/o Fr. Müller"), Street incl. house number (not split out), ZIP (PLZ), City. An optional address is all-or-none (CHECK): street/ZIP/city set together or not at all.
* Contact data is validated: e-mail addresses get standard syntax validation; phone numbers are parsed libphonenumber-style in the customer's country, falling back to the configured default country (international input allowed), stored normalized as E.164, and displayed in national format only when the number and the customer both belong to the default country — otherwise internationally, so the displayed form always reads back as the same number. Validation is defined once in the backend and mirrored into the UI via the generated schemas.
* Person names are structured: Salutation (enum: Frau | Herr | Familie), First Name (optional), Last Name. en-US term is last_name (not surname).
* Formatted text: the two free texts of a Patientenbehandlung and the content of a Text Block carry bold, italic, underline and bullet or numbered lists one level deep — nothing more (no headings, links or nested lists). Stored as the editor's document (ProseMirror JSON, JSONB), not as Markdown, so the editor and the invoice read one structure and nothing typed turns into formatting when read back. The server accepts only that shape. An emptied text is NULL, never a document without text (CHECK, via `rich_text_plain()`), so "has content" stays `IS NOT NULL`. `rich_text_from_plain(text)` turns plain text into such a document, one paragraph per line — how pre-existing text was converted, and how anything holding only plain text writes these columns. Typography is applied while typing, set for German (`->` → `→`, „…“, `--` → `–`, `...` → `…`, ½, ×, ±, ²); the invoice prints the formatting.
* Draft rows (auto-save): entities edited via forms are created immediately as draft = true so every keystroke has an ID to save against. Mandatory fields are enforced as CHECK "draft OR field IS NOT NULL" instead of plain NOT NULL; the server recomputes the flag on every write and flips it to false automatically with the write that completes the mandatory set — there is no save button. The transition is one-way: clearing a mandatory field on a complete record is rejected as a validation error. Drafts are hidden from pickers and billing, shown as "incomplete" in lists (resumable); abandoned all-empty drafts are cleaned up automatically. An undated appointment counts as abandoned only when nothing at all was entered — no note, no customer, nothing to bring, nothing on its treatment: the vet keeps stub appointments as a to-do list and dates them later (decided 2026-11-30). Applies to master data and appointments; treatments, treatment items, stock movements, and invoices are born complete.

## Entities
### Pharmacy (Apotheke)
* Supplier (Lieferant)
  * Name
  * Address (structured, optional, see Modeling Conventions)
  * Relation: n Drug Packaging (original packagings)
* Manufacturer (Hersteller)
  * Name
  * Address (structured, optional, see Modeling Conventions)
  * Relation: n Drug
* Drug (Medikament)
  * Name
  * Submission Receipt (Abgabebeleg) (bool)
  * Narcotic (Betäubungsmittel, BTM) (bool)
  * Vaccine (Impfstoff) (bool)
  * Antibiotic (Antibiotikum) (bool) — informational for now (migration 0040)
  * Refrigerate (Kühlware) (bool)
  * VAT Percent (selector)
  * Approval Number (Zulassungsnummer) (optional)
  * Redesignation (Umwidmung) (bool)
  * Human Drug (Humanpräparat) (bool) — selects the AMPreisV rule, see `prices.md`
  * Euthanasia (bool) — a euthanasia preparation: releasing an invoice with it on a line sets
    that line's animal's date of death to the appointment's day and archives the animal,
    unless a date of death is already entered. Pre-set (migration 0025) for every drug whose
    name contains "release" (pentobarbital), case-insensitive.
  * Freely Divisible ("Beliebig teilbar") (bool) — any amount can be dispensed (2,7 ml from a
    100 ml bottle), not only whole packs and multiples of the smallest Teilmenge. For injection
    liquids. Without a Teilmenge of its own, the rest is priced as its share of the whole pack
    priced as a Teilmenge (`prices.md`).
  * Without Stock ("Ohne Bestand") (bool) — a consumable (syringe, bandage): billed in whole
    packs; no lots, no stock movements, no Teilmengen, never Freely Divisible. Set only while no
    lot holds stock (migration 0043). How it is priced is Not a Medicine's call.
  * Not a Medicine ("Kein Medikament") (bool) — not an Arzneimittel (food, shampoo, consumables):
    outside the AMPreisV. The pack's net sales price is typed by the vet; a Teilmenge is proposed
    as its share of that price, without the § 4 mark-up (`prices.md`, migration 0045).
    Independent of Without Stock and Freely Divisible.
  * Minimum Stock ("Mindestbestand") (decimal, optional, > 0) — in the drug's unit (base units,
    like the stock; migration 0050, before in whole original packs); below it the dashboard
    lists the drug to reorder. None for a drug Without Stock (migration 0044).
  * Relation: 1 Manufacturer
  * Relation: n Drug Packaging (exactly one of them has Kind = original)
  * Decision: the original packaging is modeled as a Drug Packaging (Kind = original), so invoice positions uniformly reference packagings and the subset price formula stays within one entity
  * Relation: n Drug Code
* Drug Code (EAN, PZN) — a code printed on the drug's packs, by which a barcode scanner finds the drug at the Wareneingang
  * GTIN (14 digits, unique: a code names one drug). Every product code is kept in this one form: an EAN-13 with a leading zero; a PZN — from its Code 39 barcode, or inside the PPN of an IFA Data Matrix — as its NTIN (`04150` + PZN + check digit, per the securPharm coding rules). Shown as "PZN 12345678" or as the EAN-13.
  * Only the product code is kept: batch, expiry and serial of a scanned Data Matrix change with every delivery and belong to the Drug Stock Lot.
  * Relation: 1 Drug (deleted with it)
* Drug Packaging (Verpackungseinheit, Teilmenge)
  * Kind (enum: original | subset) (see Modeling Conventions)
  * Unit (enum, migration 0051): ml | g | Tablette | Kapsel | Dosis | Ampulle | Applikator |
    Flasche | Stück | Originalpackung — each with its singular and plural in both languages; a new unit is a
    code change (decided 2026-12-16)
  * Quantity
  * List Price Net (Listenpreis Netto) (entered for original packaging; for subsets there is a formula, see AMPreisV)
  * Human Preparation (Humanpräparat, bool) — a medicine approved for humans, dispensed for use in
    an animal. Selects AMPreisV § 3 Abs. 1 Satz 2 (3 % + 8,10 €) instead of the veterinary bands of
    Abs. 3/4; see prices.md.
  * Sales Price Gross (Verkaufspreis Brutto) (formula for original packaging; for subsets: surcharge)
  * Relation: 1 Drug (at most one original packaging per drug: partial unique index on `(drug_id) WHERE kind = 'original'`)
  * Relation: 1 Supplier (original packaging only, CHECK-enforced; subsets have no supplier)
  * Relation: n Drug Stock Lot (original packaging only)
* Drug Stock Lot (Wareneingang) - one delivery of one batch
  * Date of arrival
  * Packages received (number of original packagings)
  * Initial Quantity (base units; snapshot at arrival: packages received × packaging quantity at that time)
  * Batch Number (Chargennummer) (optional)
  * Expiration Date (Verfallsdatum) (optional)
  * Relation: 1 Drug Packaging (Kind = original, enforced via composite FK on `(packaging_id, kind)` + CHECK)
  * Relation: n Drug Stock Movement
  * A lot booked by mistake can be taken back (deleted) while untouched — no movement refers to it; after that it is stock history, put right by a correction.
* Stock Intake Draft (unbooked Wareneingang, migration 0049, 2026-12-15) - a Wareneingang as it is being entered, kept from the first field typed or pack scanned so nothing is lost
  * Date of arrival, packages received, batch number, expiration date — all optional while unbooked
  * List Price Net as typed (optional; empty confirms the packaging's current one when booked)
  * Relation: 1 Drug Packaging (Kind = original, composite FK + CHECK as for lots; deleted with the packaging)
  * Not stock: no lot, no movement, never in the derived stock. Booking needs packages received and a list price, makes the lot exactly as a direct Wareneingang does and deletes the draft, in one transaction. Never deleted automatically — only by the vet.
* Drug Stock Movement (Bestandsbewegung)
  * Kind (enum: dispense | correction) (see Modeling Conventions)
  * Quantity (base units, signed; CHECK: dispense < 0, correction may be positive or negative)
  * Date
  * in case of dispense:
    * Relation: 1 Treatment Item (one Treatment Item line maps to n movements when it spans several lots)
  * in case of correction (expired drugs, broken packaging, inventory differences, ...):
    * Reason (optional)
    * Relation: 0..1 Drug Stock Movement (reverses — the movement this correction compensates, e.g. on invoice cancellation)
  * Relation: 1 Drug Stock Lot

#### Stock Bookkeeping (Bestandsführung)
* Current stock is always derived, never stored: per lot = Initial Quantity + Σ movement quantities; per drug = Σ over the lots of its original packaging
* Traceability: batch → lot → movements → treatment item → treatment/invoice/customer, so "where did this batch go" is one chronological query over movements
* On dispense the system suggests the lot by FEFO (earliest expiry first); the user confirms or overrides so the recorded batch matches the physically used package — this writes draft dispense movements
* Dispense movements are drafts while the treatment's invoice is not yet Accepted (freely recalculated on edit); they are frozen when the invoice is Accepted
* Movements are append-only once the invoice is Accepted ("Storno statt Löschen"): cancelling an invoice produces compensating corrections, each linked to the dispense it reverses
* Prices are unaffected by stock reversals: movements carry no money, all prices are pinned on Treatment Item at line entry

### Services (Leistungen)
There are two types of services: self defined (like lab costs) and schedule of fees (GOT, Gebührenordnung für Tierärzte). Decision: single entity with an explicit type discriminator (see Modeling Conventions); a CHECK constraint ties GOT Number and Factor presence to the type: `type <> 'got' OR (got_number IS NOT NULL AND factor IS NOT NULL)`. A self-defined service may name the GOT position it is charged analogously to (§ 8 GOT); that number is optional and is what marks it as such — no second flag — and the invoice prints it as `GOT-Nr. <number> (§8)`.
Fields:
* Type (enum: GOT | self-defined)
* Name
* GOT Number (mandatory for a GOT service; optional on a self-defined one, naming the position it follows under § 8 GOT)
* Factor (default 100%, mandatory for GOT, optional for non-GOT)
* VAT Percent (selector)
* Gross Price
* Travel Expenses (bool)
* Per Visit (bool, "pro Termin") — the service's lines belong to the whole visit, never to an
  animal: the house-call fee (Hausbesuchsgebühr), Wegegeld. Always set for a travel-expense
  service, which GOT § 10 charges per visit (CHECK `NOT travel_expenses OR per_visit`). Pre-set
  for every travel-expense service and GOT 40 (Hausbesuch), nothing else.
* Hidden (bool)

### Treatment Templates (Behandlungsgruppen)
A template set of Drugs and services for Treatment Items / Invoices
* Treatment Template
  * Name
  * Relation: n Treatment Template Item
* Treatment Template Item
  * Position (for ordering within the group)
  * Relation: 1 Service XOR 1 Drug Packaging incl. unit, amount (XOR: see Modeling Conventions)
  * Relation: 1 Treatment Template

### Text Blocks (Textbausteine)
A library of reusable snippets for the two free texts of a Patientenbehandlung (Vorbericht und Untersuchung, Therapie und weiteres Vorgehen). Inserted at the cursor, or appended when the field was never focused. Deliberately **no** relation back to where a block was used: once inserted the text belongs to that animal's record and is edited there — a link would suggest that editing the block changes what was already written. Searched by name *and* by content, because the wording is remembered before the name is — by the content's words, not its formatting (a plain-text copy the database derives). Archived like other master data. A block keeps its formatting when it is inserted.
Fields:
* Name
* Content (formatted text, see Modeling Conventions)

### Master Data (Stammdaten)
* Customer
  * Name (structured, see Modeling Conventions: salutation, optional first name, last name)
  * Company (optional) — some customers are businesses. It prints as the *first* line of the
    invoice address, above the name. First and last name stay mandatory, so there is never a
    company-only recipient and the salutation is unaffected.
  * Second Name (optional, same structure — both persons are addressed on the invoice, e.g. non-married couples)
  * Home Address (structured, see Modeling Conventions; mandatory — the place to drive to)
  * Address Note (Anmerkung Adresse) (optional) — how to get there: parking, the gate, where the flat is. Shown with the address on the appointment (an icon, opened with a tap), in the Termine list (the icon) and on the phone, in the event and the contact ("Anfahrt: …"). Not an address change: it does not set Travel Distance Outdated (decided 2026-12-01)
  * Travel Distance Outdated (bool) — set by the database when the home address (or the practice address) changes, so the next new Wegegeld line asks Google instead of taking over the previous visit's kilometres; cleared by the application once new kilometres are in
  * Invoice Address (structured, optional) with its own recipient name (optional company, salutation, optional first name, last name); when set, invoices use it — otherwise invoices use the customer name(s) and home address. The company belongs to the recipient, so the invoice address has its own and never borrows the home one.
  * E-Mail Address (multiple, with type)
  * Phone Number (single, optional; validated, see Modeling Conventions)
  * Mobile Number (single, optional; validated the same way) — the second number, so one a contact on the phone carries is not lost
  * Contact origin (`kvet` | `phone`) with the phone's own UID and file name for a customer created as a contact on the phone (see logic.md, "Contacts on the phone")
  * Warning Remark (Warnhinweis) (e.g. dangerous animal etc., prominently displayed) (optional)
  * Relation: n Patients
* Patient (Tier)
  * Name
  * Sex
  * Species
  * Race (optional)
  * Colour (optional)
  * Weight in kg (optional, at most one fractional digit — the form rounds as you type, so 4,25
    is stored as 4,3). A single **current** value, deliberately not a per-visit history: each
    weighing replaces the last. If the weight at the time of a treatment is ever needed, it moves
    onto Treatment and the patient shows the most recent one.
  * Date of Birth (optional)
  * Photo (optional, references an Attachment)
  * Date of Death (optional)
  * Chip Number (optional)
  * EU Vaccination Passport Number (EU-Pass-Nr.) (optional)
  * Warning Remark (Warnhinweis) (optional)
  * Neutered (bool)
  * Insured (bool)
  * Relation: n Attachment (customer provided files, with Reference Date and Note)
  * Relation: n Treatment

### Appointments (Termine)
* Appointment
  * Date + Time (minute resolution)
  * Note (optional)
  * Relation: 1 Customer (optional while the appointment is still a draft; required before an
    animal or a line goes onto its treatment). Whose visit it is, chosen rather than inferred —
    it is what the animal picker is filtered by, so it has to be known before the first animal is
    attached. It can change until something is entered on the treatment (a line, an invoice, a
    reason or finding, a file); until then the treatment's animals are only the default and are
    replaced with the change.
  * Relation: exactly 1 Treatment, created with the appointment and deleted with it. A second
    invoice for the same visit means a second appointment with the same date, time and customer.
* Treatment
  * Relation: 1 Appointment (unique: one treatment per appointment). The UI shows both as one
    screen; the tables stay separate because the treatment is the billing record (invoices, stock
    movements) and is born complete, while the appointment carries the draft lifecycle.
  * Relation: 1 Customer, inherited from the appointment — the invoice's customer
  * Relation: n Patient (all patients of a treatment belong to that customer; enforced by
    composite foreign keys, so no code path can write a mixed treatment). A customer with exactly one
    eligible animal (complete, not archived, alive) has it attached automatically, and it cannot
    be removed; with several, the vet adds them through "+ Tier", which disappears once all are attached
  * Treatment Reason (Vorstellungsgrund) (optional)
  * Finding (Diagnosis) (optional)
  * Relation: n Attachment (treatment files)
  * Relation: n Treatment Item (with explicit ordering)
  * Relation: n Invoice (at most one not Cancelled; cancelled invoices are retained for bookkeeping)
* Treatment Item (Behandlungsposition) - either a Drug Packaging or a Service (XOR: see Modeling Conventions). This is the basis for invoice generation so all values must be copied so that later on changing a price, name, etc doesn't change existing invoices. Values are copied when the line is added to the treatment (pinned to the time of treatment), not at invoice generation
  * in case of Drug Packaging — always the drug's original packaging (migration 0039):
    * Quantity — what was dispensed, in the pack's base unit (Tabletten, ml)
    * Unit (the packaging's, copied)
    * Pack Size, Teilmenge Size, Teilmenge Price Net, Freely Divisible (copied, like the price):
      how the quantity is billed — whole packs at the pack price, the rest at the Teilmenge's
      price pro rata — and in which steps it may be typed. No Teilmenge: whole packs only.
      A line billed before migration 0039 has none of these; its quantity counts packagings of
      the packaging it references, original or Teilmenge.
    * allow to override Name
    * Relation: n Drug Stock Movement (dispense; one per lot used)
    * Relation: 1 Patient (mandatory — which patient received the drug, dispensing documentation; CHECK-enforced per Modeling Conventions)
  * in case of Service:
    * Quantity
    * Factor
    * GOT Number (copied, for GOT services)
    * allow to override Name
    * Relation: 0..1 Patient, decided by the service: a line of a service marked "pro Termin"
      has no animal, every other line — drug or service — has exactly one. The reason: drug
      dispensing and treatment are attributed to a single animal, while the house-call fee
      (Hausbesuchsgebühr) and Wegegeld are independent of any individual animal. The line keeps
      the decision as a snapshot (`per_visit`, like the price), tied to its attribution by a
      CHECK — so it moves between animals, never between an animal and the visit, and changing
      the service later moves no line. The visit's lines come last, after the animals, in the
      position list and on the invoice. Lines from before the flag (migration 0024) stay where
      they were entered.
  * Position (for ordering)
  * Price (copied from the current sales price; allow to override) — on a drug line, one pack
  * VAT Percent (copied)

### Preisauskunft (Price Quote)
* Customer (optional while open; a quote with a customer is complete — one way)
* Name (optional), Note (optional)
* Address (street, postcode, city; optional) — a new caller's, for the Wegegeld, until they are a customer
* Lines, ordered: a drug (its original packaging, quantity in its unit) or a service, quantity, factor (services), kilometres and travel multiplier (Wegegeld), and as quoted: name, net price, VAT, and for a drug the pack size, unit and Teilmenge price
* An open quote (no customer) is removed 28 days after its last change

### Invoice (Rechnung)
Status is the lifecycle; the timestamps are the audit record (e.g. Timestamp Cancelled records when cancellation happened). Listings exclude Cancelled invoices unless stated otherwise.
Fields:
* PDF File (references an Attachment)
* Invoice Number (string!)
* Invoice Date
* Email Recipients (optional) — the addresses last asked for; what a retry uses
* Timestamp Sent by Email (optional)
* Sent To / CC / BCC (optional) — the addresses the email actually went to, recorded together
  with the timestamp once the mail server accepted it; shown on the invoice as "sent to"
* Sent With Template (optional) — the email template that delivery was written with, recorded
  with the timestamp; empty for invoices emailed before templates could be chosen
* Timestamp Sent by Post (optional)
* Relation: 0..1 Mail Queue entry — the mail waiting to go out, or failing
* Timestamp Submitted to Bookkeeping (optional)
* Timestamp Cancelled (optional)
* Includes Finding (bool)
* Note (Anmerkung) (optional)
* Status (enum: Created, Accepted, Sent, Submitted to Bookkeeping, Cancelled) — Sent is a precondition of Submitted
* Relation: 1 Treatment

### Mail Queue (E-Mail-Warteschlange)
An invoice mail that has not gone out yet. Requests only queue; an in-process job works through
the queue every five minutes. A delivered mail's entry is deleted — the delivery is recorded on
the invoice — so the queue holds only what is waiting or failed.
Fields:
* Relation: 1 Invoice (unique: one waiting mail per invoice; sending again replaces it)
* Recipients (at least one)
* Send After — not sent before this; "Gleich versenden" is the time of the request
* Template — the email template's configured name; empty (queued before the choice) = the first
* Queued At, Attempts, Last Attempt At
* First Failure At, Last Error (the transport's own words) — both set together
* Refused (bool) — the last failure was final (a 5xx answer, or a mail that cannot be built)
* Gave Up At — refused, or still failing six hours after the first failure; no more attempts

### Invoice Number Sequence (Rechnungsnummernkreis)
DB state for invoice number allocation (the pattern itself lives in global settings):
* Scope (e.g. year, depending on the pattern)
* Counter (monotonic, never decremented)
* Numbers are never reused: Created invoices keep their number on update; numbers of Accepted invoices are burned on cancellation

### Attachment (Datei)
Content-addressed file storage on the filesystem (see tech decisions doc), metadata in the DB:
* SHA-256
* MIME Type
* Size (bytes)
* Original Name
* Kind (enum: patient file | treatment file | referenced) (see Modeling Conventions)
* in case of patient file (customer provided):
  * Reference Date (not upload date or creation date) (optional)
  * Note (optional)
  * Relation: 1 Patient
* in case of treatment file:
  * Relation: 1 Treatment
* referenced: no owner relation — the owning entity points at the attachment (Patient Photo, Invoice PDF, practice logo)

### Global Settings (Einstellungen)
Single row, editable on the settings page (see global settings doc for the DB-vs-config split):
* Practice Name
* Practice Address
* IBAN
* UStID
* Logo (optional, references an Attachment)
* Global CC/BCC E-Mail Addresses