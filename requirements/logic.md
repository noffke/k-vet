# Business Logic, Functionality and UI/UX considerations
## Selecting Drug Packagings or Services
There are various places in the UI where Drug Packagings or Services have to be selected. This needs a unified
select box component. Maybe we should mark drugs and services with a different icon for visual separation? The select
has to be a full text search on drug name or service. Search results should be weighted by how often the drug
or service was used in a treatment. It's sufficient to update weights once at night.

A drug is offered once, as its original packaging — never its Teilmengen. The vet enters what was dispensed, in the
pack's unit (Tabletten, ml): 12 tablets from a pack of 10, 150 ml from a 100 ml bottle. k-vet bills the whole packs at the
pack price and the rest as a Teilmenge with Anbruchaufschlag, and the invoice prints the two as two rows
(requirements/prices.md). The quantity starts at 0,1 for a drug marked "Beliebig teilbar" (decided 2026-11-21: starting at 1 ml, the last 0,4 ml of a bottle could not be dispensed), else at 1 where one unit can be dispensed, else at the smallest Teilmenge,
else at one pack. A rest that is not a multiple of the drug's smallest Teilmenge is refused ("nur in Schritten von
10 ml"); a drug without a Teilmenge goes in whole packs; a drug marked "Beliebig teilbar" takes any amount and has no
Teilmengen — the mark is set once they are deleted, and none can be added while it is set. A Teilmenge is deleted
from the drug's page (asked first); one that lines billed before migration 0039 still name is archived instead, so
those lines and their invoices keep it. This holds
wherever a drug quantity is typed: treatment lines, Behandlungsgruppen, Preisauskunft and Mitbringen. The field shows
its steps beside it, and a treatment line shows how it is billed ("1 × 100 ml à 17,61 € + 50 ml Teilmenge à
0,238 €/ml"), with the pack price and the Teilmenge price per unit editable. Lines billed before this (migration 0039)
keep counting packagings.

A drug's unit is one of a fixed list (decided 2026-12-16, migration 0051): ml, g, Tablette, Kapsel, Dosis, Ampulle,
Applikator, Flasche, Stück, Originalpackung — as free text it had drifted ("Dosis", "Dosen" and "ID" for one unit) and
could not agree with its number. Every amount takes the singular for exactly one and the plural otherwise, decimals
included ("1 Tablette", "2 Tabletten", "1,5 Tabletten"; a price is per one: "0,30 €/Tablette"), in both languages, on
the invoice PDF and in the phone's calendar too. A new unit is a code change.

## Pharmacy (Apotheke)
For drugs and packagings, we need normal CRUD functionality. After selecting VAT and entering the list price, price calculation logic should be used to calculate the sales gross price.

A drug's "Hersteller" select ends in "Neuer Hersteller …", and the original packaging's "Lieferant" in "Neuer Lieferant …": a small dialog asks for the name, the new entry is created complete, set on the drug or packaging, and opened for its address; "Zurück" leads back to the drug, which shows it chosen. Cancelling creates nothing. Incomplete manufacturers and suppliers are no choice in these selects, unless already set.

A drug lists the codes on its packs (EAN, PZN) at the bottom of its page; a code is scanned or typed into it, and removed again (asked first). A code belongs to one drug; one another drug has is named rather than taken. A whole Data Matrix may be scanned: only its product code is kept. A code typed into the Apotheke's search finds its drug.

Recording a stock intake (Wareneingang) creates a new lot for an original packaging: date of arrival (default today), packages received, batch number and expiration date (both optional). The initial quantity is snapshotted from the packaging definition (packages received × packaging quantity). The expiration date can be typed as month and year (`03.2027`, as packages print it), which means that month's last day; a full date is taken as typed, since a lot can expire on another day. Every Wareneingang confirms the list price — a changed wholesaler price is a common, easily missed error. The price sits in an always-editable field showing the current one; a new price is typed over it and shows the sales price it leads to before anything is booked. One button confirms the price and books: "Preis korrekt – hinzufügen" (decided 2026-12-15 — the earlier "Stimmt", then "Hinzufügen" was two steps, and the second was forgotten). Booking needs packages received and a list price; the page names what is missing. Nothing entered is lost (decided 2026-12-15): from the first field typed or code scanned, the Wareneingang is kept as an unbooked intake. Left without booking, it waits on the drug's page above the lots — "Wareneingang unvollständig" with what is missing, or "nicht gebucht" — to be resumed ("Fortsetzen") or deleted (asked first); "Verwerfen" on the page deletes it, asked first once something was kept. It is not stock until booked, and nothing deletes it by itself. A new list price is stored together with the lot, and the AMPreisV prices of the original and its subsets follow (a sales price set by hand stays); lines already billed keep theirs. Scanning the pack's Data Matrix fills batch and expiry; a code the drug does not know yet can be added to it from there, and a code of another drug is named instead.

A wholesaler's box is booked on "Lieferung einbuchen" (from the Apotheke), pack by pack with a USB barcode scanner, which types what it reads and presses Enter — one page, no wizard: the scan field keeps the focus, the pack in hand sits below it, what is booked below that. A scan finds the drug by its code; a Data Matrix brings batch and expiry. The pack's second code (its Data Matrix after its EAN, while batch and expiry are still empty) fills them in; every further scan of the same drug is one more pack, counted up; another batch or another drug waits until the pack in hand is booked or discarded. The list price stands in its field as on a Wareneingang, and "Preis korrekt – einbuchen" books; a drug booked earlier in the same delivery says its price was confirmed already, and the button just "Einbuchen". Enter on the empty scan field books. The pack in hand is kept as an unbooked Wareneingang from its scan on: a pack never booked — the tab closed, the delivery finished with it in hand — waits on its drug's page; "Verwerfen" deletes it. A code no drug has is added to an existing drug, or a new drug is made for it, whose "Zurück" leads back to the delivery (kept in the tab's session storage). A pack booked in the delivery can be taken back ("Rückgängig", asked first) while nothing was dispensed from its lot or corrected. Codes the scanner cannot read — a Data Matrix printed white on black — are read with the camera (decided 2026-12-01): the camera button beside every scan field opens a live picture of the laptop's or the phone's camera that reads the code as soon as it is held up, or takes a photo with the phone's camera app; the code is read in the browser (nothing is uploaded) and handed over exactly as the scanner would have typed it. The live picture needs k-vet on https.

For a drug stock lot, we need the option to do a correction movement. The default quantity should be the remainder of the stock of the lot. The reason should be an editable
select that gives previous reasons (alphabetically sorted) with the option to clear and add a new reason.
A correction is entered either as the counted remainder or as the change itself (decided 2026-11-18): a broken bottle is −1 pack — one press of "−" on "Änderung" steps one pack, any amount can be typed, positive too. The two fields follow each other; the one typed last is booked as such. "Ablauf" and "Verlust" are always among the reasons offered.

Decision (revised): a lot's remaining stock must never go below zero, and no movement may take it there — neither a correction nor a dispense. Earlier this held only for what was
counted: a dispense that exceeded the books was recorded in full and the lot's derived stock went negative, on the grounds that the physical shelf is the truth. In practice a negative
remainder is not a record of reality, it is a record that the books were already wrong, and it propagates silently — FEFO then picks lots that hold nothing. So a dispense that a lot
cannot cover is refused and the vet is pointed at the remedy: the stocktake correction that already exists, entered against what is physically on the shelf. The message names the
remedy rather than the shortfall — field errors carry no interpolated values, and the numbers are on the lot page she is being sent to anyway; the shortfall is logged. The cost is
an interruption mid-consultation, accepted deliberately: it lands at the moment the discrepancy is discovered, which is when it can still be counted.

For batch traceability, a lot detail view must show all movements of the lot chronologically, each linking to the corresponding treatment/invoice/customer (dispenses) or showing the reason (corrections).

A drug may have a **Mindestbestand** (decided 2026-11-18, migration 0044): optional, an amount in the drug's own unit (since 2026-12-15, migration 0050; before, whole original packs), typed like a dispensed quantity, with the hint saying what it is in the smallest Teilmenge ("= 15 × 10 ml"). A changed pack size does not move it. While its stock (the Bestand the Apotheke shows, expired lots included until corrected) is below it, the dashboard lists it under "Unter Mindestbestand", the furthest below first, each leading to the drug. A consumable "Ohne Bestand" has none.

Consumables — syringes, needles, bandages — are drugs marked **"Ohne Bestand"** (decided 2026-11-18, migration 0043): they go on the invoice like any drug, but no stock is kept for them. No lot, no Wareneingang (a delivery scan says so and books nothing), no stock correction (the lot page offers none), no stock movement, never refused or marked as short (picker, Mitbringen, Packliste). They are billed in whole packs — no Teilmenge, never "Beliebig teilbar"; for a price per piece the pack is set up as 1 Stück — and the invoice counts them in "Stück", not "Originalpackungen": "3 Stück" for a syringe set up as one piece, "2 Stück à 5 m" for a larger pack. The flag waits for what it excludes: stock left on the shelf (correct it to 0 first) and Teilmengen; the database holds all of it. "Ohne Bestand" only says that no stock is kept; whether the AMPreisV prices it is decided by **"Kein Medikament"** (decided 2026-11-21, migration 0045): a product that is not an Arzneimittel — food, shampoo, a consumable — has its net sales price typed by the vet, with or without stock, Teilmengen or "Beliebig teilbar"; a Teilmenge is proposed as its share of the pack (see prices.md). Every consumable from before 0045 became "Kein Medikament" too. Turned off, "Ohne Bestand" makes it a drug with stock again.

Decision: in v1 the Narcotic (BTM), Submission Receipt (Abgabebeleg) and Antibiotic (Antibiotikum) flags are informational only — no reminders, no receipt generation, no BTM ledger; the existing paper processes continue. Revisit after v1.

## Services (Leistungen)
For both self defined and GOT services we need normal CRUD functionality. Hidden GOT services should be hidden by default.
For the GOT services, we need a one-time import derived from GOT_2022.pdf. This should be a set of SQL inserts
that should be added as a migration. If possible, mark all GOT positions for surgical services as hidden (no surgery offered for the time being).

Decision: for services flagged Travel Expenses, the vet enters the kilometers driven; the price is computed per the GOT Wegegeld rule (rate per double kilometer with the legal minimum; rates live in the config file) and appears as a normal invoice line.

Decision: a new Wegegeld line fills in its kilometres (one way), and they stay the vet's to change:
* first the kilometres of the customer's most recent Wegegeld line on another visit, so a correction she made carries forward;
* else, with a Google Maps key configured, Google's shortest driving route (not the most fuel-efficient: the vet's choice) from the practice address to the customer's home address, without live traffic so the same addresses give the same distance, in whole kilometres (a half to the even one: 12.5 km is 12, 13.5 km is 14); kilometres typed or taken over from a previous visit stay as they are;
* once the customer's home address or the practice address changes, the customer is marked and the next new line asks Google again; lines and invoices already written keep their kilometres. The mark clears when new kilometres come in, from Google or typed;
* a Behandlungsgruppe with a Wegegeld line fills it in the same way;
* the toast says where the kilometres came from (the visit's date, or Google), or why there are none — a line without them keeps an empty field;
* an icon beside the field asks Google again for that line (only with a key).

No invoice is created, updated or released while a Wegegeld line has no kilometres: it would bill the bare catalogue price. Zero counts as entered.

## Treatment Templates (Behandlungsgruppen)
For treatment templates, we need normal CRUD functionality. Additionally, functionality for changing the position ordering
of the items within a group is needed: move one step up or down, move to top or bottom. 

## Master Data (Stammdaten)
For master data, we need normal CRUD functionality. Master data is archived instead of deleted (soft delete): archived customers and patients are hidden from search and select boxes by default (with the option to show them); patients with a date of death are archived automatically. A customer whose animals have all died is archived automatically too, at night, a set number of days after the last death (2026-12-20; `[customers] archive_after_death_days` in the operator configuration — left out or 0, nobody is): it then drops out of the pickers and off the phone's address book. An animal archived alive (given away) keeps its customer, and so does having no animals at all. Each death is acted on once: a customer the vet takes out of the archive again stays out until another of their animals dies. Data referenced by invoiced treatments is never hard-deleted. An incomplete record — the one a stray "Neu" left behind — is deleted instead: while a record is incomplete its page offers "Löschen" (asked first) in place of "Archivieren", for customers, animals, drugs and their packagings, services, manufacturers, suppliers, templates and text blocks. It is refused, and says so, while something else still refers to the record (a drug naming the manufacturer, an animal on the customer).

If a warning remark has been set for a customer, it must be prominently displayed when "opening" the customer data.

A customer's home and invoice addresses are checked against Google (Address Validation) once the vet has typed one and moved on — with a key configured, and never merely by opening the customer. It is a hint, never a block, but a strict one: "Adresse gefunden" only when Google confirms every part down to the house; an address Google writes differently in any part (a spelling, a postcode) offered as Google has it, the differing part in bold, to take over; a part Google cannot confirm named ("Nicht sicher bestätigt: PLZ — bitte prüfen"); or "nicht gefunden — bitte prüfen". Nothing of the answer is stored.

The customer page and the appointment link the customer's home address to Google Maps, opening the drive there (on the phone, the Maps app with the route from where the vet is). The links need no key.
The customer page lists the customer's animals and all of the customer's appointments, newest first, each opening the appointment.

Contacts on the phone (decided 2026-10-28): the vet keeps her customers in the phone's address book, so a call shows who it is and a name is found for calling. Kept in her Google account they would be Google's, so k-vet serves them itself as a CardDAV address book at `/dav`, beside the calendar — same sync app, same VPN, same k-vet login. Every customer that is not archived and has a name or a company is a contact, drafts included. The displayed name carries the living animals: "Erika Mustermann (Bello, Minka)" — shown on an incoming call, and found by an animal's name too. The contact has the phone number and the mobile number, the e-mail addresses, the home address, and a note with the second name, how to get there ("Anfahrt: …", the Anmerkung Adresse), the animals with their species (never the breed) and a link to the customer. A contact made on the phone becomes a customer, a draft ("Vom Handy") until the vet completes it; the nightly clean-up never removes one. An edit on the phone changes name, numbers, e-mail addresses and address; the "(Bello, Minka)" is not read back into the name, a number that is not one keeps the stored one, and what makes a customer complete is changed but never emptied. What a *new* contact says that has no field — its note, a third number, a number or an e-mail address that is not one — goes into the customer's Warnhinweis under "Vom Telefon übernommen:" (decided 2026-12-22), for the vet to move where it belongs. Anything else on the card (photo, birthday; on an edit also a third number and the note) is not taken and disappears from the phone at the next sync. A contact deleted on the phone is not a customer deleted: it comes back at the next sync — archive the customer in k-vet to take it off the phone.

Every list loads page by page: the first fifty rows, then "Mehr laden" for the next fifty while there are more — a list that ends without the button is complete.
In a table view, maybe add a warning icon with a tooltip containing the text. Same for warning remarks on patients.

For patients, show the patient photo (if set) in a circle on top. Species should be a select box with Cat and Dog as default, but with the option to clear and enter freetext.

## Appointments (Termine)
For appointments, we need normal CRUD functionality. When creating a new appointment, the date should be set to today by default, and the time must always be filled by the user. A new appointment is also started from a customer's page — theirs, with their only animal on it — and for one animal, from that animal's row on the customer's page or from the animal's own page; then that animal alone is on it. An incomplete or archived customer or animal (a dead one is archived) gets no new appointment this way.
A caller who is not a customer yet is made from the appointment: "Neuer Kunde …" at the foot of the customer search asks Anrede and name (taken from what was typed), sets the new customer on the appointment and opens their page for the address and the animals; "Zurück" leads back to the appointment. As any new customer, they are incomplete until the address is in.
The customer comes first (decided 2026-11-17): an animal is only made for, or moved to, a complete customer — on their page "Neuer Patient" waits for it, and the server refuses it otherwise.
An animal the practice has not seen yet is made on the visit it came to: "Neues Tier …" at the foot of the visit's animal search asks name (taken from what was typed), Tierart and Geschlecht — what makes an animal complete — and puts it on the visit at once, its tab open. For a customer still without an address the search says so instead and links to their page ("Adresse eintragen"). The search ("+ Tier") is offered while the visit can still change, not only while a known animal is left to add.
The appointments page has two tabs: "Anstehend" — from today on, earliest first, under a heading per day ("Heute", "Morgen", then the date), appointments without a date on top — and "Vergangen", newest first. The search works within the open tab. Each upcoming appointment shows where it goes — the customer's home address — with a "Route" link that opens the drive there in Google Maps (the Maps app on the phone); a link needs no Maps key and sends nothing until tapped.
Calendar on the phone (decided 2026-10-28): k-vet serves its appointments as a CalDAV calendar at `/dav`, synced by a sync app on the vet's phone over the practice's VPN, signed in with the k-vet login. No Google Workspace or other third party: customer data does not leave the practice. Each entry shows the customer's name, the animals with their species (never the breed), the home address, the phone number, how to get there (the customer's Anmerkung Adresse, "Anfahrt: …"), the note, the drugs to bring and a link to the appointment; it lasts a fixed time from the configuration, since k-vet keeps only a start. Entries made on the phone become appointments without a customer; customers whose name — or an animal's — appears in the title are suggested, never assigned. A moved entry moves its appointment unless the invoice is written; a deleted one deletes an empty appointment and only hides one with something recorded on it — a customer or a note written in k-vet counts (decided 2026-12-22). All-day and recurring entries are kept as sent, not turned into appointments; given a time on the phone, one becomes an appointment.
"Mitbringen": a customer phones for more of a regular medication (painkillers, …), and the vet notes it on the future appointment — a drug from the pharmacy, the quantity in its unit (as a line counts it), an optional note. Such a reminder dispenses nothing and names no animal. At the visit, "Als Position übernehmen" makes it a line of the treatment for the animal (chosen when there are several), priced and dispensed FEFO like a picked drug, refused like one when the lots cannot cover it; removing that line makes it a reminder again. The **Packliste** shows a day's open reminders, added up per drug in its unit with the drug's stock checked against the day's whole need, and appointment by appointment in time order; each item is ticked off ("gepackt") and that is saved at once. The Mitbringen card shows only where it can still matter (decided 2026-11-30): on an appointment without a date or from today on, or on any that already has a reminder — not on a visit that is over with nothing to bring. Its search is folded away until "Medikament hinzufügen" opens it. What is to be brought is counted across the coming visits (decided 2026-12-14): a reminder is short when the drug's lots together hold less than what the visits from today on want of it up to and including this one — the earliest visit first, undated stubs last; a visit that is over takes nothing any more, and a reminder taken into a position counts as that position's dispense. The card then says how much is there and how much is wanted up to this visit, and the Mitbringen chip in the Termine list (and on the Übersicht's today card) turns red, naming the drugs not covered and their quantities in its tooltip. The Übersicht then lists them under "Für Mitbringen bestellen" — per drug, highlighted, how much is missing in all and from when (the nearest visit the stock does not cover), then how much is there and is needed, and every coming visit that wants it, with its customer, animals and quantity (one the stock still covers says "gedeckt"); the most urgent drug first — and shows the tile only while something is missing: a Wareneingang or a delivery that covers it makes both the tile and the chip's warning disappear. The Packliste keeps checking one day at a time.
An appointment has exactly one treatment, created with it; appointment and treatment are edited on one screen. A second invoice for the same visit is a second appointment for the same date, time and customer.
Below the appointment's own fields, each animal of the visit is a tab: its warning, its reason and finding, its files and its lines. The open animal's tab is also the way to its record — a press on it opens the animal, a press on another tab only switches (decided 2026-12-14; its name is not repeated under the tab). A second animal is a second tab, not a different layout. Under each animal's lines, every tab also lists the visit's own positions ("pro Termin": house-call fee, Wegegeld) — the same lines in every tab, billed once. They are picked in an animal's tab like any other position and go there by themselves, because their service is marked "pro Termin"; before any animal is on the visit, only they can be added.
A customer's only animal is on their visit by itself, as soon as the customer is picked — and also when it becomes their only animal afterwards (completed, say, on the page of a customer just made from the appointment): it then goes onto each of their visits that has no animal and no invoice yet. With two or more animals the vet picks.
An animal can come off the visit until the invoice is released — not the customer's only animal. Asked first, with what goes named (positions, texts, files): removed, everything recorded for it on this visit goes too, draft dispenses back on the shelf. Or, when another animal stays, it moves to an appointment of its own — same customer and time, its own invoice — with its record, lines and files; the visit's own positions stay.
For appointments, we also need the option to duplicate an existing one, which copies its treatment along. The duplicated appointment should then have the date set to today by default.
Additionally, when duplicating an appointment, there must be the option to select if prices
should be copied verbatim or updated from drugs and services data.

For treatment items, functionality for changing the position ordering
is needed: move one step up or down, move to top or bottom.

The price of a GOT position is the fee schedule's and cannot be changed on the line — the factor (Steigerungssatz) is how it is adjusted. A self-defined service, including one charged by analogy (§ 8 GOT), and a drug line may have their price overridden.

On the Treatment page, a treatment template can be applied: its items are appended (in item order) as treatment items with the current prices and names copied.

Each treatment item line is attributed to exactly one patient of the treatment — unless its service is marked "pro Termin", in which case it belongs to the whole visit and to no patient, also when there is just one animal. The service decides, once, in the catalogue; a line cannot be moved between a patient and the visit. When the treatment has exactly one patient, it is preselected. The reason: drug dispensing and treatment are attributed to a single animal, while the house-call fee and Wegegeld are independent of any individual animal — those stand without an animal, last in the position list and on the invoice.

On an individual treatment, we need the option to create or update the invoice. When
creating the invoice, we need the option to select a checkbox for Includes Finding. An optional note
can also already be entered. A second checkbox, "Bereits bezahlt" (2026-12-20), is for a customer who paid on the spot, in cash: they still get an invoice, but one with no due date and no payment request — no transfer sentence, no bank block, no GiroCode — saying instead "Diese Rechnung wurde bereits beglichen." where the bank block stands; the footer stays as on every invoice. The invoice is then in Created state. The generated PDF should then
be presented to the user for inspection. If ok, we need the option to Accept the invoice. This should
also give the option to select one or more email addresses from master data and then email the invoice PDF to the
customer. Documents uploaded to the visit's animal records — lab results, say — can go with that mail (2026-12-20): releasing and sending again list them, none ticked, and the ones ticked are attached beside the invoice PDF and named with the delivery ("Anhänge: …"). Only a file of that appointment can be attached. A file attached to an animal or to an animal's visit can be deleted (2026-12-20), after a question naming it; a mail still waiting with it goes without it, and its stored content goes unless the same bytes are attached elsewhere. What the app keeps for itself — an invoice PDF, the logo, a photo — cannot be deleted this way. Dispense movements remain drafts while the treatment is edited and are frozen (booked) when the invoice is Accepted. There should also
be the possibility to update an invoice (e.g. finding changed, etc.). If the invoice was already Accepted, it
has to be automatically canceled first. Created invoices can keep their invoice number on update, Accepted invoice
numbers are "burned".

The invoice prints a GOT position's unit price with its factor applied, and not the factor itself (decided
2026-12-01): § 7 Abs. 4 GOT lists what an invoice must contain — date, species, diagnosis or reason, the service with
its GOT number, the amount, the VAT — and the factor is not among it.

The positions stay editable after the invoice is released — accepted, sent by email or post, handed over to bookkeeping
(decided 2026-11-22). A change then reverses the frozen dispense with a linked counter-movement and books the new
quantity; the appointment says "PDF veraltet", and "Rechnung aktualisieren" issues the corrected invoice with a new
number. The update replaces the invoice without undoing the treatment, so the stock stays as the lines hold it, and it
can be repeated any number of times. The animals of a released visit stay fixed until the invoice is updated.

A Storno is different: it cancels the invoice and gives its drugs back to the shelf, while the positions stay. A new
invoice for those positions bills the same drugs, so accepting it takes them off the shelf again (decided 2026-11-22);
when the lots no longer hold them, accepting is refused until the goods receipt or a stocktake is entered, or the
quantity changed. Lines that never held stock (a drug without lots) are not booked by it. A drug added after the
release is given back and booked again like the rest. Cancelling the correction of a released invoice before it is
released itself leaves no invoice, so it gives the stock back too (decided 2026-12-22).

A cancelled invoice the customer got by e-mail reaches them once more, stamped "Storniert" across every page
(2026-12-20), so that a customer holding several invoice mails can tell which one counts. The stamped copy is made
once, from the PDF that went out, when the invoice is cancelled, and kept: what is downloaded, what is mailed and what
can be looked at later are one file; the original stays available. A cancellation is mostly a correction, so the copy
travels with the correcting invoice: that invoice names the one it replaces on its PDF ("Diese Rechnung ersetzt die
Rechnung Nr. … vom …", § 31 Abs. 5 UStDV), and its release offers the stamped copy as an attachment, ticked when the
old one went out by e-mail and its Storno has not. A Storno with nothing after it offers "Stornierung per E-Mail
senden", with a template of its own that the practice keeps in the templates folder. Either way the cancelled invoice
records when its Storno went out and where. An invoice cancelled before it went out corrects nothing; the next one
replaces the one the customer has.

The PDF is made once, with the invoice; the treatment can change after. When what the PDF prints no longer matches —
a line new, changed, removed or moved, an animal's report changed (the finding only when it is printed) — the treatment
says so first on its page ("PDF veraltet", with what changed and "Rechnung aktualisieren"), the changed lines and
reports are marked, and the appointment carries a "PDF veraltet" chip in the lists. A change taken back is no change.
An invoice whose PDF is out of date or missing cannot be released (decided 2026-12-22): the PDF is what goes out, and
what is on the lines but not on it would leave the shelf unbilled. An invoice's total is the one on its PDF, whatever
becomes of the lines afterwards.

The hand-over to the bookkeeper takes the invoices the page shows, not whatever is waiting by then: the mail queue may
have sent another one since. One without a PDF stays waiting, and is named.

Where the invoice stands is on the appointment too (2026-12-15), in the lists and on its page: **"Freigegeben"**
(outlined) once it is released but has not gone out yet — its mail waiting or failed, or still to be posted — and
**"Erledigt"** (solid) once it went out, e-mailed or marked posted, and after the hand-off to bookkeeping. With an
out-of-date PDF neither shows: "PDF veraltet" says what is to be done.

Accepting an invoice with a euthanasia drug on a line ends that animal's record: its date of death becomes the appointment's day and it is archived, as entering a date of death by hand does. A date already entered stays; accepting again after an update changes nothing, and cancelling does not undo it. The accept page says so before the button.

The lifecycle is `Created → Accepted → Sent → Submitted`, or `Cancelled` from any of them. An
invoice must have reached the customer before it can be handed to bookkeeping — Sent is a
precondition of Submitted, which is why one status column suffices.

An invoice reaches the customer by one of two routes, and both are recorded with their own
timestamp. Releasing it says which (2026-12-18): "Per E-Mail" to at least one address, or "Per
Post" — the default when the customer has no address. There is no release that goes nowhere.

* by email — the timestamp is written only after the mail server accepted the message. No
  request talks to the mail server: accepting the invoice with addresses ticked, or sending it
  again from the treatment page (to addresses chosen at that moment — the last send may have gone
  to the wrong one, or to none at all; the customer's addresses as they are now start ticked, so
  an address corrected after a bounce is the one used, while the last one stays listed,
  unticked — 2026-12-18), puts the mail in a queue. Every five minutes the queue is
  worked through; a failure is kept with the mail server's own words and tried again on every
  run until six hours after the first failure, then given up — at once when the mail server
  refused for good (a 5xx answer, an address it does not take). One waiting mail per invoice:
  sending again replaces it. Cancelling the invoice, or marking it as posted, drops the waiting
  mail. Until it is delivered the invoice stays Accepted, and the treatment page says where the
  mail is.

  Releasing or sending also says which email template the mail is written with — one of those
  listed in the operator configuration, the first preselected; one whose file is missing is
  offered disabled, naming the file; the delivery records which one it went out with, next to
  its addresses — and when the mail may go out: "Später versenden" (the default) at a chosen
  day and hour, offered as tomorrow at 08:00 local time, or "Gleich versenden" with the next
  run. A scheduled mail shows its time on the treatment page, in the invoices list and in the
  dashboard's "not sent" list, so it does not look forgotten. The send page reopens on what was
  chosen for a mail already waiting — its schedule, or "Gleich" when it is due with the next
  run. Every request carries the time — "Gleich" is now — and a time already past simply means
  the next run.
* by post — nothing else can observe a letter going into a postbox, so the vet says so. "Per
  Post" on release releases the invoice and marks it posted in one step. An invoice released by
  email that has not gone out (its mail waiting or failed) can still be marked posted: the
  treatment page's "Versenden" offers mail or post, and the invoices list keeps its own
  button. Only an Accepted invoice can be marked as posted.

## Preisauskunft (price quote)
A caller asks what a treatment would cost. The Preisauskunft page puts the positions together — drugs, services, Behandlungsgruppen (expanded into their positions) — with quantity, factor and, for Wegegeld, kilometres, and shows the gross total to tell the caller, with net and VAT per rate underneath.

Decisions:
* A quote is saved as it is put together, like every record, and can carry a name and a note. With a customer it is kept and listed on the customer's page ("Preisauskünfte": name, date, gross), from where it opens again. Without one it is open: leaving it asks "Behalten" (attach a customer — an existing one, or a new one made from the caller's name and the typed address), "Verwerfen" or "Abbrechen". Open quotes are listed as "Offene Preisauskünfte" and removed 28 days after their last change.
* It is priced on the server exactly as a treatment's lines are, so the total is what the invoice would show at those factors. The page never computes an amount. While a quote is being changed it is priced at today's catalogue; left alone it keeps what it was quoted at, and where the catalogue has moved since, the line and the total say so ("heute … statt …").
* On a visit of the customer, a kept quote can be taken over into an animal's tab like a Behandlungsgruppe ("Aus Preisauskunft übernehmen"): its positions, quantities, factors and kilometres, at the prices quoted — or at today's, which the dialog offers where they differ. For a GOT position the schedule's current fee binds, and the dialog says so beside a changed one. Per-visit positions go to the visit. It can be undone like a group.
* One total at each position's usual factor; the vet can change quantity, factor and kilometres per line. No "von – bis" range.
* For Wegegeld, the caller is either an existing customer — kilometres as for a new line: their last visit's, unless their address changed since, else Google's shortest route — or a new caller, for whom an address can be typed: it is checked like a customer's address and asked of Google for the route. Asking never clears a customer's "address changed" mark. Kilometres the vet typed are never overwritten; without kilometres the line costs the catalogue price.
* On the phone it is on the tab bar, beside Termine (decided 2026-11-30): the tab bar holds Übersicht, Termine, Preisauskunft, Packliste and Kunden — the Übersicht first again since 2026-12-14; everything else is under "Öffnen". The laptop's rail lists the sections in the same order.

## Invoice (Rechnung)
Invoices can only be created or updated from a treatment. On the invoices page, it should be possible to view and
download an invoice PDF and cancel an invoice. Additionally, it should be possible to mark invoices
as submitted to bookkeeping, and to mark an Accepted one as sent by post. Sent but not Submitted
to Bookkeeping invoices should be listed on top of the page.
There should be the option to bulk-download all PDFs not submitted for bookkeeping, and bulk-mark them as submitted.

## Dashboard
On the dashboard, we should give the number of invoices not yet submitted to bookkeeping and allow to directly jump to the corresponding page.

Drugs below their Mindestbestand are listed under "Unter Mindestbestand" (see the pharmacy section), each leading to the drug.

First on the dashboard: **today's appointments** (2026-11-18) — on a day without any, no box at all (2026-12-18) — in time order, the ones already over included. Each opens its appointment and carries its chips as in Termine — so today's work not yet billed shows here, while "not billed" below counts from yesterday back — and the customer's address with a "Route" link that opens the drive there in Google Maps (the Maps app on the phone).

There are two ways the practice loses money, and the dashboard tracks both — as three lists,
because each has its own remedy. Each shows the oldest few cases with the customer, the animals,
the date and the amount, links each row to the treatment it is settled on, and says how many
more there are:

* **not billed** — treatments that carry positions and have no live invoice. Only visits before
  today count: a treatment being written up during the visit has positions and no invoice by
  definition, and a dashboard that shouts about the work in hand teaches the vet to ignore it.
* **not released** — invoices in Created.
* **not sent** — invoices in Accepted. Each row says where its mail is: scheduled (with the time it goes out), about to go with the queue's next run, failed (highlighted, with the mail server's error — first in the list), or none queued. No blanket explanation: "released, but never reached the customer" was untrue of a mail merely scheduled for later (2026-11-18).

Above them, every invoice not yet at the customer (Created or Accepted) whose PDF is out of date — all of them, since
each has to be updated before it goes out. Above that, every invoice mail that failed — still being retried or given up — with the mail
server's answer, to be tried again (from the start, with six fresh hours) or removed from the
queue, which leaves the invoice Accepted for the vet to send again or post.

The same two cases are marked on the records themselves: appointments and treatments carrying
unbilled work, and released invoices that never went anywhere.

Also, the top 5 drug lots that will expire next (but still have stock) should be listed and be allowed to directly navigate to. 

Decision: no special marking for used-up lots; remaining stock stays derived (a SUM per lot is trivial at this scale). A remaining-quantity view plus a partial index on expiration date serves this widget.