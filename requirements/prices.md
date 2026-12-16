# Drug Price Calculation
Sale prices of drugs are calculated based on the list price and the rules given in AMPreisV https://www.gesetze-im-internet.de/ampreisv/BJNR021470980.html .
Only the part about veterinarians (Tierärzte) is relevant. §4 also gives the surcharge for non original packaging units (Teilmengenzuschlag).

## Design
Decision: v1 calculates per AMPreisV only (veterinarian part, incl. §4 Teilmengenzuschlag for subsets); the computed gross price remains manually overridable per packaging. A configurable "list price + VAT" mode is deferred.
## The AMPreisV basis is a listed price

Drug surcharges are levied on the **Listenpreis**, not on what the practice actually paid. § 3
Abs. 2 AMPreisV names the "Abgabepreis des pharmazeutischen Unternehmers ohne die Umsatzsteuer"
plus the § 2 wholesale surcharge, and § 10 Abs. 2 refers back to exactly that figure — it never
says *Einkaufspreis*. A negotiated rebate therefore does not lower what may be charged on.

The practice buys from a wholesaler, so the § 2 surcharge is already inside every price it sees:
`drug_packaging.list_price_net` holds the wholesaler's listed net price and nothing has to be
computed on top. Note that veterinary price lists (Barsoi among them) label this same figure
"Einkaufspreis" — in AMPreisV usage that word means the *listed* purchase price, which is why the
column is named `list_price_net` instead.

## Two AMPreisV rules, chosen per drug

§ 3 Abs. 1 AMPreisV has one Satz per case, and § 10 Abs. 1 lets a vet use both:

* **Satz 3 — veterinary medicine.** The percentage bands of Abs. 3 and the fixed amounts of Abs. 4,
  capped for expensive preparations by § 10 Abs. 2. This is the default.
* **Satz 2 — human medicine used on an animal ("Umwidmung").** "höchstens ein Zuschlag von
  3 Prozent zuzüglich 8,10 Euro". Flat where the bands are proportional, so it is far more than the
  bands on a cheap preparation and far less on a dear one; the two cross around 20–30 € of listed
  price. § 10 Abs. 2 cannot bind on top, because 3 % never reaches its 25 %/20 % ceiling.

`drug.human_drug` selects the rule. Everything before migration `0011` used the bands for every
drug, which undercharged a preparation listed at 1,00 € (0,68 € instead of 8,13 €) and overcharged
one at 100,00 € (27,56 € instead of 11,10 €).

## § 10 Abs. 2 caps, it never raises

§ 10 Abs. 1 allows a vet at most the § 3 surcharge; § 10 Abs. 2 limits the part of the listed price
above 51,13 € further (25 % up to 127,82 €, 20 % above). Both are read as ceilings, so the lower one
wins. Below about 931,18 € the staging is always the lower; above it, it would not be: from
543,92 € § 3 Abs. 3 grows by 8,263 % plus 118,24 €, the staging by 20 %. At a listed price of
1.000 € the staging would allow 208,95 €, § 3 Abs. 3 allows 200,87 € — and that is what k-vet
charges. § 10 Abs. 2 exists to lower a vet's margin on dear drugs, not to lift it above the
pharmacy's (decided 2026-11-13; the vet confirms it under AMP-03 in `review.md`).

## The Teilmengenzuschlag rests on an analogy, not on the statute

§ 4 AMPreisV governs a *Stoff*, which AMG § 3 defines as a chemical element or compound, a plant,
animal material or a microorganism — table salt, not a pack of Carprofen. A part-pack taken from a
finished medicine is a Fertigarzneimittel (AMG § 4 Abs. 1), so § 4 does not literally reach it.

What settles it is practice, not text. The Bundestierärztekammer wrote to the BMG on 2018-12-14
that "die Preisberechnung für aus Fertigarzneimitteln entnommene Teilmengen erfolgt derzeit **in
Anlehnung an § 4 AMPreisV** … ein Festzuschlag von 100 Prozent sowie die Umsatzsteuer", while
stating that the regulation "ist in diesem Punkt **lückenhaft**" and asking for the gap to be
closed. § 10 Abs. 1's "entsprechend" is what carries the analogy across.

Two consequences. First, do not rewrite this rule from the statute alone — the statute does not
contain it. Second, § 1 Abs. 3 Nr. 7 exempts Teilmengen dispensed on a *human* prescription from
the Apotheken price spans entirely, but per the BMWi that exemption does **not** extend to
tierärztliche Hausapotheken, so a vet stays bound by the maxima.

## A drug line is what was dispensed: whole packs plus a Teilmenge

The vet picks a drug (only its original packaging is offered) and enters what was dispensed, in
the original's base unit — 12 Tabletten, 150 ml, 2,7 ml. k-vet bills ⌊q / Q⌋ whole packs at the pack
price and the rest as a Teilmenge, and prints the two as **two invoice rows**, each with its own
unit price, total and VAT (decided 2026-11-15; `money::dispense_rows`, `review.md` AMP-06).

* **The rest's price** is the drug's **smallest Teilmenge**, pro rata — its stored price, computed
  by § 4 analogy or set by hand. Every Teilmenge price is linear in its size, so a share of it is
  exact. The rest's unit price is printed per base unit to four decimals; the row total is in cents.
* **Which quantities go through:** the rest has to be a multiple of the smallest Teilmenge ("nur in
  Schritten von 5 Tabletten"); a drug without any Teilmenge goes in whole packs only.
* **"Beliebig teilbar"** (`drug.freely_divisible`) is for injection liquids: any rest, to two
  decimals, priced as its share of the whole pack priced as a Teilmenge
  (`money::whole_pack_as_subset`) — the same 100 % and, if switched on, the same floor. Such a drug
  has **no Teilmengen**: the mark waits until they are deleted, and while it is set none can be
  added (migration 0041, held by the database). Without a listed price there is no such price, and
  it goes in whole packs only.
* **A new line starts at 1** base unit where 1 can be dispensed, otherwise at the smallest
  Teilmenge, otherwise at one pack.
* **Everything is pinned** when the line is added — pack size, pack price, Teilmenge size and price,
  and the flag — so a later change to the drug moves neither price nor the allowed steps of a line
  already entered. On a line, the vet may type a gross pack price and a gross price per base unit
  for the rest (`net_for_gross`, as for any position).
* Lines billed before this change keep their old form (quantity counts packagings; one row).

## The Teilmengen floor is a deliberate deviation

For a human preparation the whole pack carries the flat 8,10 € while a § 4 Teilmenge carries only a
percentage, so a cheap one comes out below its share of the pack: a 10 ml pack listed at 1,00 €
sells for 9,13 € net, yet 5 ml of it is 1,00 € against 4,57 € for half the pack.

`[pharmacy] subset_never_below_proportional` lifts the Teilmenge to that share. It is **off by
default and exceeds the statutory maximum**: § 10 Abs. 1 permits *höchstens* the § 4 surcharge of
100 %, and 4,57 € on a basis of 0,50 € is 357 %. It is a decision for the practice, confirmed with
the vet, not a default of this application. It never bites on veterinary medicines, whose bands stay
below 100 %.

## "Kein Medikament" is not priced by the AMPreisV

A product marked **"Kein Medikament"** — food, shampoo, a supplement, a consumable — is not an
Arzneimittel, so the AMPreisV does not apply to it (decided 2026-11-21, migration 0045; until then
"Ohne Bestand" carried this meaning, from 2026-11-18). The vet types the pack's **net** sales
price and the gross follows from the VAT rate; nothing computes it, and a changed list price moves
nothing — the list price stays on record for reference only.

A Teilmenge stays possible, and so do "Beliebig teilbar" and "Ohne Bestand" (each with its own
rules, logic.md). A Teilmenge the vet did not price is proposed as its **share of the pack's net
price**, without the § 4 mark-up (`money::subset_share`: 10 ml of a 100 ml bottle at 10,00 € net
are 1,00 € net); she may type another and go back to the share. A "beliebig teilbar" product
without a Teilmenge bills its rest pro rata of the pack price. Its invoice rows say "Teilmenge
50 ml" without "mit Anbruchaufschlag", since there is none.

The flag turned off, the AMPreisV applies again to every price the vet did not type. "Ohne
Bestand" on its own only says that no stock is kept: a medicine without stock is priced by the
AMPreisV like any other. Every drug that was "Ohne Bestand" before 0045 became "Kein Medikament"
as well and kept its typed price.

## Net is the stored unit

Prices are stored and edited **net**; the gross is derived. This follows the law rather than
convenience: the GOT publishes net fees, AMPreisV § 3(2) levies its surcharges on the net purchase
price, and § 14 UStG states an invoice as Entgelt plus Steuerbetrag. Storing gross also lets a VAT
rate change silently move the practice's margin, because the old rate stays baked into the figure.

It was the other way round until migration `0009`. Because the GOT catalogue had been imported with
its (net) published fees into a column named `gross_price`, every GOT position was billed roughly
16 % too low — GOT 16 at 23,62 € where 28,11 € is correct. See `review.md`, item `GOT-01`.

A private customer reads gross amounts, so the invoice prints gross columns. To keep that column
honest, VAT is rounded **per line** and summed — the *horizontale Berechnung*, one of the two
roundings German practice accepts under § 14 UStG; the other sums the raw amounts and rounds the
total. Rounding per line makes a line's gross exactly `net + vat`, so the column adds up to the
group's gross by construction. The price is that a group's VAT is the sum of its lines' VAT rather
than the rate applied to the group's net, which can differ by a cent on a long invoice — inherent
to the method and accepted. § 14 Abs. 4 UStG requires the Entgelt per rate (Nr. 7) and the
Steuerbetrag on it (Nr. 8); it prescribes neither rounding, and it does not require a per-line
gross at all.

On a position — not a GOT one, whose price is the schedule's — the vet types the **gross** unit
price, after the factor, because that is what the customer is quoted. It is stored as the net
that comes closest (`money::net_for_gross`): with net in whole cents and VAT rounded per line,
not every gross amount has a net behind it (at 19 % none gives 15,00 €), and then the nearest
below is taken. Quantities above one can move the line total by a cent the same way
(2 × 10,00 € gross is 19,99 €). The vet accepted both (2026-10-18; `review.md`, item `MWS-05`).
