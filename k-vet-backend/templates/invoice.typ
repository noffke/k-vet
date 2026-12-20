// Default invoice template (Typst).
//
// The document is always German (spec FR-030): every number, date and amount arrives
// pre-formatted de-DE from the application, so this template only places text. It never
// computes — in particular it never adds VAT. The gross amounts it prints already reconcile with
// the VAT summary, because VAT is rounded per line and summed (see `money::vat_summary`).
//
// Override it with `[invoice] typst_template = "/path/to/invoice.typ"` in the config.
// See docs/templates.md for the full data reference.

#import sys: inputs

#let data = json(bytes(inputs.data))
#let practice = data.practice
#let invoice = data.invoice

// Colours lifted from the practice's website.
#let rust = rgb("#9b5023")
#let muted = rgb("#52658a")
#let rule = rgb("#cdbf9f")
#let band = rgb("#f4eedf")

// Joins the parts that are actually filled — empty settings must not leave stray separators.
#let joined(parts, sep: " · ") = parts.filter(part => part != none and part != "").join(sep)

// The vet's formatted text — the reason and the finding of each animal — arrives as blocks
// (`report.treatment_reason_blocks`, `report.finding_blocks`): paragraphs, and lists whose items
// are runs of spans with their bold, italic and underline spelt out (docs/templates.md). The
// text is placed as content, never evaluated, so nothing the vet writes can act as markup.
#let span-content(span) = {
  let body = span.text.split("\n").map(part => [#part]).join(linebreak())
  if span.underline { body = underline(body) }
  if span.italic { body = emph(body) }
  if span.bold { body = strong(body) }
  body
}
#let spans-content(spans) = spans.map(span-content).join()

// `label` leads the first paragraph, the way the plain text always followed it; a text that
// opens with a list puts the label on a line of its own above it — `sticky`, so a page break
// never comes between the label and its list. An empty paragraph is a blank line the vet left:
// exactly one empty line, as in the editor — a paragraph holding only a zero-width space.
#let formatted(label, blocks) = for (index, part) in blocks.enumerate() {
  if part.kind == "paragraph" {
    if part.spans.len() == 0 {
      par(sym.zws)
    } else if index == 0 {
      par[#label #spans-content(part.spans)]
    } else {
      par(spans-content(part.spans))
    }
  } else if part.kind == "list" {
    if index == 0 { block(sticky: true, par(label)) }
    let items = part.items.map(spans-content)
    if part.numbered { enum(start: part.start, ..items) } else { list(..items) }
  }
}

// One empty line of the report's text, between an animal's two texts: exactly what a blank
// paragraph the vet types takes — the empty line and the spacing on both sides of it, which
// weak spacing replaces rather than adds to. Weak, too, so that at the top of a page it is
// dropped and a text carried over never starts with a gap.
#let blank-line = context {
  let line = measure(par(sym.zws)).height
  v(line + 2 * par.spacing, weak: true)
}

// The header band is `margin.top - header-ascent` tall, so a page with a letterhead needs a
// deeper top margin than one without — at 15mm the logo was taller than the band it sat in and
// ran off the top of the sheet, which is how it came to print cut in half (issues.md 9). A
// page with no logo keeps the tighter margin rather than carrying an empty strip around.
//
// The logo is at most `logo-height` tall and `logo-max-width` wide, `logo-top` below the edge of
// the sheet, and flush with the right edge of the text. With these the address block starts
// about 47mm down, inside the window of a DIN 5008 envelope (address field from 45mm).
#let logo-height = 32mm
#let logo-max-width = 70mm
#let logo-top = 9mm
#let logo-band = logo-height + logo-top
#let header-gap = 6mm

#set page(
  paper: "a4",
  margin: (
    left: 25mm,
    right: 20mm,
    top: if practice.logo_present { logo-band + header-gap } else { 15mm },
    bottom: 32mm,
  ),
  header: [
    #if practice.logo_present [
      // Scaled to its own shape rather than fitted into a fixed box: a box wider than the logo
      // centred it, so its right edge stood well inside the text's. Bounded on both axes — the
      // practice uploads whatever shape it has, and a tall or very wide one must still land
      // inside the band.
      #context {
        let logo = bytes(inputs.logo)
        let natural = measure(image(logo))
        let scale = if natural.width > 0pt and natural.height > 0pt {
          calc.min(logo-max-width / natural.width, logo-height / natural.height)
        } else { 1 }
        align(right, image(logo, width: natural.width * scale))
      }
    ]
  ],
  header-ascent: header-gap,
  footer: context [
    #set text(7.5pt, fill: muted)
    #align(center)[
      #joined((practice.name, practice.address_line, practice.email)) \
      #joined((
        practice.bank_name,
        if practice.iban != "" { "IBAN: " + practice.iban },
        if practice.bic != "" { "BIC: " + practice.bic },
      )) \
      #joined((
        if practice.ustid != "" { "USt-IdNr: " + practice.ustid },
        "Seite " + str(counter(page).display()) + " von "
          + str(counter(page).final().first()),
      ))
    ]
  ],
  footer-descent: 8mm,
)
// Source Sans 3 travels in the binary (see `pdf::SANS_FACES`); the serif faces
// typst-assets bundles stay available to a custom template.
#set text(font: ("Source Sans 3",), size: 10pt, lang: "de")

// ── Anschriftenfeld (DIN 5008) ────────────────────────────────────────────────
#v(4mm)
#text(7.5pt, fill: muted)[#invoice.sender_line]
#v(2mm)
#block[
  #set par(leading: 0.55em)
  #for line in invoice.recipient [#line \ ]
]

#v(10mm)

// ── Rechnungskopf ─────────────────────────────────────────────────────────────
#text(15pt, weight: "bold", fill: rust)[Rechnung]
#v(3mm)
#block[
  #set text(10pt)
  #set par(leading: 0.65em)
  Rechnungs-Nr: #invoice.number \
  Rechnungsdatum: #invoice.date
  // Its own labelled line, next to the other dates: this is the form the bookkeeping software's
  // document recognition reads, so the vet stops typing the due date in by hand.
  #if invoice.due_date != "" [\ Fälligkeitsdatum: #invoice.due_date]
]
// A correction names the invoice it replaces (§ 31 Abs. 5 UStDV): the customer may hold both.
#if invoice.replaces_number != "" [
  #v(2mm)
  #text(10pt)[Diese Rechnung ersetzt die Rechnung Nr. #invoice.replaces_number vom #invoice.replaces_date.]
]

#v(8mm)

#if invoice.greeting != "" [
  #invoice.greeting,
  #v(3mm)
]

Vielen Dank für Ihr Vertrauen!
// "Bereits bezahlt": nothing to ask for.
#if not invoice.paid [
  #if invoice.due_date != "" [
    Bitte überweisen Sie den Rechnungsbetrag bis zum #invoice.due_date.
  ] else [
    Bitte überweisen Sie den Rechnungsbetrag ohne Abzug.
  ]
]

#v(6mm)

// ── Positionen, nach Tier gruppiert ───────────────────────────────────────────
// An animal's rows above its positions are a subheader: a page never ends on them, they move
// to the next page together with the first position.
#{
  let rows = ()
  for group in invoice.patient_groups {
    let heading = ()
    if group.patient != "" {
      heading.push(table.cell(colspan: 5, inset: (top: 8pt, bottom: 2pt))[
        #text(weight: "bold")[Tier: #group.patient]
      ])
      if group.description != "" {
        heading.push(table.cell(colspan: 5, inset: (top: 0pt, bottom: 2pt))[
          #text(9pt, fill: muted)[#group.description]
        ])
      }
    }
    if group.service_date != "" {
      heading.push(table.cell(colspan: 5, inset: (top: 2pt, bottom: 3pt))[
        #text(9pt, style: "italic")[Leistungsdatum: #group.service_date]
      ])
    }
    if heading.len() > 0 {
      rows.push(table.header(level: 2, repeat: false, ..heading))
    }
    for item in group.items {
      rows.push([
        // A drug used outside its approval says so (Humanpräparat, or "Umwidmung" on the drug
        // or the position).
        #item.name#if item.redesignation [ (Umwidmung)]
        #if item.detail != "" [\ #text(8pt, fill: muted)[#item.detail]]
        #if item.km != "" [\ #text(8pt, fill: muted)[#item.km km]]
      ])
      rows.push([#item.quantity])
      rows.push([#item.vat])
      rows.push([#item.price])
      rows.push([#item.total])
    }
  }

  table(
    columns: (1fr, auto, auto, auto, auto),
    align: (left, right, right, right, right),
    stroke: none,
    inset: (x: 4pt, y: 4pt),
    fill: (_, row) => if row == 0 { band },
    table.header(
      [*Artikel/Leistung*], [*Menge*], [*MwSt*], [*Einzelpreis*], [*Gesamt*],
    ),
    ..rows,
  )
}

#line(length: 100%, stroke: 0.5pt + rule)
#v(3mm)

// ── Steuerübersicht und Summe ─────────────────────────────────────────────────
#grid(
  columns: (auto, 1fr),
  align: (left + top, right + top),
  [
    #set text(9pt)
    #table(
      columns: 4,
      stroke: none,
      inset: (x: 5pt, y: 2pt),
      align: (right, right, right, right),
      [*%*], [*Netto*], [*MwSt*], [*Brutto*],
      ..invoice.vat_groups.map(group => (
        [#group.rate], [#group.net], [#group.vat], [#group.gross],
      )).flatten(),
    )
  ],
  [
    #table(
      columns: 2,
      stroke: none,
      inset: (x: 5pt, y: 3pt),
      align: (left, right),
      [*Gesamtsumme*], [*#invoice.total*],
    )
  ],
)

// ── Behandlungsbericht ────────────────────────────────────────────────────────
// One block per animal. Animals with neither a reason nor a finding are not in `reports`.
#if invoice.reports.len() > 0 [
  #v(8mm)
  // `sticky`: a heading goes to the next page together with what it heads, never ends one.
  #if invoice.treatment_heading != "" [
    #block(sticky: true)[#text(10pt, weight: "bold")[#invoice.treatment_heading]]
    #v(2mm)
  ]
  #set text(9.5pt)
  // Paragraphs and lists follow one another like lines in a paragraph — no extra space between
  // them, as the vet writes them in the editor (`.rich-text` in the app's index.css).
  #set par(leading: 0.65em, spacing: 0.65em)
  #set block(spacing: 0.65em)
  #for report in invoice.reports [
    // Each animal opens with its name on a band, set like the positions' table heading, so the
    // animals and what was written for each stand apart. The texts are indented as the band's
    // text is, the way the positions line up under theirs.
    #block(sticky: true, width: 100%, fill: band, inset: (x: 4pt, y: 4pt))[
      #text(weight: "bold")[#report.patient]
      #if report.description != "" [ #text(fill: muted)[(#report.description)]]
    ]
    #v(1mm)
    #pad(x: 4pt)[
      #if report.treatment_reason_blocks.len() > 0 [
        #formatted([*Vorbericht und Untersuchung:*], report.treatment_reason_blocks)
        // A blank line before what follows; the label leads the finding's first line, so a
        // page break can come before it but never between the label and its text.
        #if report.finding_blocks.len() > 0 [#blank-line] else [#v(1mm)]
      ]
      #if report.finding_blocks.len() > 0 [
        #formatted([*Therapie und weiteres Vorgehen:*], report.finding_blocks)
      ]
    ]
    #v(3mm)
  ]
]

// ── Zahlung ───────────────────────────────────────────────────────────────────
// Last in the document: the report is what the customer reads through, the payment details are
// what they act on once they have. The IBAN is set large and in groups of four (`pdf::iban_de`)
// so it can be read off the sheet and typed without a slip — the footer's is too small for
// that. A GiroCode, where there is one (euro invoices), stands to the left. `breakable: false`
// keeps the block together and moves it to the next page only when it does not fit on this one
// — no explicit page break, which would strand it on a sheet of its own every time.
// An invoice paid on the spot ("Bereits bezahlt") says so in the block's place instead; the
// footer keeps the bank details as on every invoice.
#if invoice.paid [
  #v(8mm)
  #block(breakable: false)[
    #text(11pt, weight: "bold")[Diese Rechnung wurde bereits beglichen.]
  ]
] else if practice.iban != "" [
  #v(8mm)
  #let bank = joined((
    if practice.bic != "" { "BIC " + practice.bic },
    practice.bank_name,
  ))
  #let details = [
    #set text(9.5pt)
    #set par(leading: 0.55em)
    #text(weight: "bold")[Bankverbindung] \
    // The name on the account, which need not be the practice's (Einstellungen → Bankverbindung).
    #if practice.account_holder != "" [Kontoinhaber: #practice.account_holder \ ]
    #text(12pt, weight: "bold")[IBAN #practice.iban] \
    #if bank != "" [#bank \ ]
    Betrag #invoice.total · Verwendungszweck: Rechnung #invoice.number
    #if invoice.qr_present [
      \ #text(8.5pt, fill: muted)[
        Oder bequem per GiroCode: Code mit der Banking-App scannen — Empfänger, IBAN, Betrag und
        Verwendungszweck sind dann bereits ausgefüllt.
      ]
    ]
  ]
  #block(breakable: false)[
    #if invoice.qr_present {
      grid(
        columns: (auto, 1fr),
        column-gutter: 4mm,
        align: (left + horizon, left + horizon),
        image(bytes(inputs.qr), format: "svg", width: 23mm),
        details,
      )
    } else {
      details
    }
  ]
]
