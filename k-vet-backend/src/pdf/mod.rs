//! Invoice PDF rendering with an embedded Typst template (T034).
//!
//! Invoices are always German (FR-030), so every value is formatted de-DE **here** and the
//! template only places strings. That keeps locale handling in one place and makes the
//! formatting unit-testable without compiling a PDF.

use chrono::NaiveDate;
use rust_decimal::Decimal;
use serde::Serialize;
use typst::foundations::{Bytes, Dict, IntoValue, Str};
use typst_as_lib::TypstEngine;
use typst_as_lib::typst_kit_options::TypstKitFontOptions;
use typst_layout::PagedDocument;

use crate::config::Config;
use crate::domain::enums::Salutation;
use crate::domain::money::VatGroup;
use crate::domain::rich_text::PrintBlock;
use crate::error::{AppError, AppResult};

/// The template compiled into the binary; the config may point at a file instead.
const DEFAULT_TEMPLATE: &str = include_str!("../../templates/invoice.typ");

/// Source Sans 3 (SIL Open Font License 1.1, `fonts/LICENSE.txt`) — regular, bold, italic and
/// bold italic, the four the default template asks for.
const SANS_FACES: [&[u8]; 4] = [
    include_bytes!("../../fonts/SourceSans3-Regular.otf"),
    include_bytes!("../../fonts/SourceSans3-Bold.otf"),
    include_bytes!("../../fonts/SourceSans3-Italic.otf"),
    include_bytes!("../../fonts/SourceSans3-BoldItalic.otf"),
];

/// Everything the template needs, pre-formatted in German conventions.
#[derive(Debug, Serialize)]
pub struct InvoiceDocument {
    pub practice: PracticeBlock,
    pub invoice: InvoiceBlock,
}

#[derive(Debug, Serialize)]
pub struct PracticeBlock {
    pub name: String,
    /// Street and town on separate lines, for the letterhead.
    pub address: String,
    /// The same address comma-joined, for the one-line footer and the sender line.
    pub address_line: String,
    pub email: String,
    /// Whom a transfer goes to — the account holder from Einstellungen, else the practice's
    /// name. The GiroCode names the same.
    pub account_holder: String,
    pub iban: String,
    pub bic: String,
    pub bank_name: String,
    pub ustid: String,
    pub logo_present: bool,
}

#[derive(Debug, Serialize)]
pub struct InvoiceBlock {
    pub number: String,
    pub date: String,
    /// The cancelled invoice this one corrects (2026-12-20), and its date: printed as "Diese
    /// Rechnung ersetzt die Rechnung Nr. … vom …" (§ 31 Abs. 5 UStDV). Empty when it corrects
    /// none.
    pub replaces_number: String,
    pub replaces_date: String,
    /// Printed as its own labelled line so document recognition can pick it up.
    pub due_date: String,
    pub treatment_date: String,
    /// Address block lines: recipient name(s) followed by the address.
    pub recipient: Vec<String>,
    /// The practice on one line, above the recipient block (DIN 5008 Rücksendeangabe).
    pub sender_line: String,
    /// Ready-made salutation, e.g. `Sehr geehrter Herr Mustermann`.
    pub greeting: String,
    pub patients: Vec<String>,
    /// e.g. `Behandlung/Konsultation Eddie (Hund – Havaneser) am 28.07.2026`.
    pub treatment_heading: String,
    /// The clinical report, one block per animal — the reason and, when the invoice was
    /// created with "includes finding", the finding. Animals with neither are left out.
    pub reports: Vec<PatientReport>,
    /// Lines grouped per animal, the way the invoice prints them.
    pub patient_groups: Vec<PatientGroup>,
    /// Every line in one flat list, kept so templates written before grouping still work.
    pub items: Vec<InvoiceLine>,
    pub vat_groups: Vec<InvoiceVatGroup>,
    pub total: String,
    pub note: String,
    /// "Bereits bezahlt": the invoice says it was settled, in place of the payment request. The
    /// due date is then empty and there is no GiroCode, so a template that does not know this
    /// field still asks for nothing.
    pub paid: bool,
    pub qr_present: bool,
    /// The GiroCode payload, kept out of the template data: the template places the picture,
    /// it has no use for the bytes behind it.
    #[serde(skip)]
    pub qr_payload: Option<String>,
}

/// What was treated on one animal, and what was found.
///
/// Each text comes twice: formatted (`*_blocks`, what the default template prints) and as
/// plain text, which is all a template written before formatting existed knows to print.
#[derive(Debug, Serialize)]
pub struct PatientReport {
    pub patient: String,
    /// e.g. `Hund, Havaneser, Geburtsdatum: 01.01.2021`.
    pub description: String,
    pub treatment_reason: String,
    /// Empty unless the invoice was created with "Befund aufführen".
    pub finding: String,
    pub treatment_reason_blocks: Vec<PrintBlock>,
    /// Empty unless the invoice was created with "Befund aufführen".
    pub finding_blocks: Vec<PrintBlock>,
}

/// The billing lines of one animal, under a heading that identifies it.
#[derive(Debug, Serialize)]
pub struct PatientGroup {
    /// Empty for lines the vet did not attribute to an animal; the template then omits the
    /// `Tier:` heading and simply lists them.
    pub patient: String,
    /// e.g. `Hund, Havaneser, Geburtsdatum: 01.01.2021`.
    pub description: String,
    pub service_date: String,
    pub items: Vec<InvoiceLine>,
}

#[derive(Debug, Serialize, Clone)]
pub struct InvoiceLine {
    pub position: i32,
    pub name: String,
    pub patient: String,
    pub quantity: String,
    pub unit: String,
    pub factor: String,
    pub got_number: String,
    pub km: String,
    /// VAT rate of this line, e.g. `19 %`.
    pub vat: String,
    /// The small grey second line: `GOT-Nr. 16`, `GOT-Nr. 16 (§8)`, `1 Stück`, or
    /// `1 Originalpackung, Zulassungsnr: 402485.00.00`.
    pub detail: String,
    /// Gross unit price and gross line total — what a private customer expects to read.
    pub price: String,
    pub total: String,
    /// A drug used outside its approval ("Umwidmung"): a Humanpräparat, or flagged so on the
    /// drug or on this position. The default template writes "(Umwidmung)" after the name.
    pub redesignation: bool,
}

#[derive(Debug, Serialize)]
pub struct InvoiceVatGroup {
    pub rate: String,
    pub net: String,
    pub vat: String,
    pub gross: String,
}

/// Renders the invoice to PDF bytes.
pub fn render_invoice(
    config: &Config,
    document: &InvoiceDocument,
    logo: Option<Vec<u8>>,
    qr: Option<String>,
) -> AppResult<Vec<u8>> {
    let paged = layout_invoice(config, document, logo, qr)?;
    typst_pdf::pdf(&paged, &typst_pdf::PdfOptions::default())
        .map_err(|errors| AppError::internal("writing the invoice PDF", format!("{errors:?}")))
}

/// The "Storniert" stamp (2026-12-20): every page of the PDF that went out, placed as it is, on a
/// page of its own size — an A4 invoice stays A4 — with the word across it, large, turned and
/// half-transparent in the invoice's rust, so the invoice stays readable and cannot be taken for
/// the one that counts.
const STAMP_TEMPLATE: &str = r##"#import sys: inputs
#set page(
  width: auto,
  height: auto,
  margin: 0pt,
  foreground: place(center + horizon, rotate(-35deg, reflow: false, text(
    font: "Source Sans 3",
    weight: "bold",
    size: 110pt,
    tracking: 4pt,
    fill: rgb("#9b5023").transparentize(62%),
  )[STORNIERT])),
)
#for n in range(1, inputs.pages + 1) {
  if n > 1 { pagebreak() }
  block(image(inputs.original, format: "pdf", page: n))
}
"##;

/// The "Storniert" copy of an invoice PDF: each page of `original`, unchanged, with
/// "STORNIERT" across it. Text stays text — the pages are placed, not rasterised.
pub fn stamp_cancelled(original: &[u8]) -> AppResult<Vec<u8>> {
    let paged = layout_stamped(original)?;
    typst_pdf::pdf(&paged, &typst_pdf::PdfOptions::default()).map_err(|errors| {
        AppError::internal("writing the cancelled invoice PDF", format!("{errors:?}"))
    })
}

fn layout_stamped(original: &[u8]) -> AppResult<PagedDocument> {
    let pages = hayro_syntax::Pdf::new(original.to_vec())
        .map_err(|error| AppError::internal("reading the invoice PDF", format!("{error:?}")))?
        .pages()
        .len();
    if pages == 0 {
        return Err(AppError::internal(
            "reading the invoice PDF",
            "it has no pages",
        ));
    }

    let engine = TypstEngine::builder()
        .main_file(STAMP_TEMPLATE)
        .fonts(SANS_FACES)
        .build();
    let mut inputs = Dict::new();
    inputs.insert(
        Str::from("original"),
        Bytes::new(original.to_vec()).into_value(),
    );
    inputs.insert(
        Str::from("pages"),
        i64::try_from(pages).unwrap_or(i64::MAX).into_value(),
    );
    let compiled = engine.compile_with_input::<_, PagedDocument>(inputs);
    for warning in &compiled.warnings {
        tracing::warn!(message = %warning.message, "typst warning while stamping an invoice");
    }
    compiled
        .output
        .map_err(|error| AppError::internal("stamping the cancelled invoice", error))
}

/// Lays the invoice out in pages — what the PDF is written from, and what a test can read the
/// page breaks off.
fn layout_invoice(
    config: &Config,
    document: &InvoiceDocument,
    logo: Option<Vec<u8>>,
    qr: Option<String>,
) -> AppResult<PagedDocument> {
    let template = load_template(config)?;
    let data = serde_json::to_string(document)
        .map_err(|error| AppError::internal("serializing invoice data", error))?;

    let engine = TypstEngine::builder()
        .main_file(template)
        // The invoice sets in Source Sans 3, which typst-assets does not carry: its embedded
        // text faces are all serif (Libertinus Serif, New Computer Modern) and its only sans is
        // DejaVu Sans *Mono*. So the four faces the template needs travel in the binary.
        .fonts(SANS_FACES)
        // Everything else stays bundled too — the Pi has no font packages installed, and a
        // custom template may still want the serif faces.
        .search_fonts_with(
            TypstKitFontOptions::new()
                .include_system_fonts(false)
                .include_embedded_fonts(true),
        )
        .build();

    let mut inputs = Dict::new();
    inputs.insert(Str::from("data"), data.into_value());
    inputs.insert(
        Str::from("logo"),
        Bytes::new(logo.unwrap_or_default()).into_value(),
    );
    // An SVG rather than a bitmap: a QR is pure rectangles, so it stays sharp at any print size
    // and needs none of the fonts the binary does not carry.
    inputs.insert(
        Str::from("qr"),
        Bytes::new(qr.unwrap_or_default().into_bytes()).into_value(),
    );

    let compiled = engine.compile_with_input::<_, PagedDocument>(inputs);
    for warning in &compiled.warnings {
        tracing::warn!(message = %warning.message, "typst warning while rendering the invoice");
    }
    compiled
        .output
        .map_err(|error| AppError::internal("compiling the invoice template", error))
}

fn load_template(config: &Config) -> AppResult<String> {
    match &config.invoice.typst_template {
        Some(path) => std::fs::read_to_string(path).map_err(|error| {
            AppError::internal(
                format!("reading the invoice template {}", path.display()),
                error,
            )
        }),
        None => Ok(DEFAULT_TEMPLATE.to_owned()),
    }
}

// ---------------------------------------------------------------------------
// German formatting helpers — the single place where money and dates become text.
// ---------------------------------------------------------------------------

/// An IBAN as it is printed for a person to read and type: upper case, in groups of four —
/// `DE02 1203 0000 0000 2020 51` — whatever spacing it was typed with. The GiroCode takes the
/// raw value (`giro::epc_payload` strips the spaces itself).
pub fn iban_de(iban: &str) -> String {
    let compact: Vec<char> = iban
        .chars()
        .filter(|character| !character.is_whitespace())
        .flat_map(char::to_uppercase)
        .collect();
    compact
        .chunks(4)
        .map(|group| group.iter().collect::<String>())
        .collect::<Vec<_>>()
        .join(" ")
}

/// `1234.5` → `"1.234,50 €"`.
pub fn money_de(value: Decimal, currency: &str) -> String {
    let symbol = match currency {
        "EUR" => "€",
        other => other,
    };
    format!("{} {symbol}", group_de(value, 2))
}

/// A unit price that may need more than cents — a millilitre of a Teilmenge at 0,238 € — with two
/// to four decimals: `0,238 €`, `2,38 €`.
pub fn unit_price_de(value: Decimal, currency: &str) -> String {
    let symbol = match currency {
        "EUR" => "€",
        other => other,
    };
    let decimals = value.normalize().scale().clamp(2, 4);
    format!("{} {symbol}", group_de(value, decimals))
}

/// Quantities and factors: German decimal comma, trailing zeros trimmed.
pub fn number_de(value: Decimal) -> String {
    let normalized = value.normalize();
    let decimals = normalized.scale().min(3);
    group_de(normalized, decimals)
}

/// Percentages as `"19 %"`.
pub fn percent_de(value: Decimal) -> String {
    format!("{} %", number_de(value))
}

/// `2026-05-04` → `"04.05.2026"`.
pub fn date_de(date: NaiveDate) -> String {
    date.format("%d.%m.%Y").to_string()
}

/// Thousands separated by `.`, decimals by `,`.
fn group_de(value: Decimal, decimals: u32) -> String {
    let rounded = value.round_dp(decimals);
    let text = format!("{:.*}", decimals as usize, rounded);
    let (sign, digits) = match text.strip_prefix('-') {
        Some(rest) => ("-", rest),
        None => ("", text.as_str()),
    };
    let (integer, fraction) = match digits.split_once('.') {
        Some((integer, fraction)) => (integer, Some(fraction)),
        None => (digits, None),
    };

    let mut grouped = String::new();
    for (index, character) in integer.chars().enumerate() {
        if index > 0 && (integer.len() - index) % 3 == 0 {
            grouped.push('.');
        }
        grouped.push(character);
    }
    match fraction {
        Some(fraction) => format!("{sign}{grouped},{fraction}"),
        None => format!("{sign}{grouped}"),
    }
}

/// The customer columns the invoice address block is built from.
#[derive(Debug, Default, Clone)]
pub struct CustomerAddress {
    /// Optional company; printed above the name, never instead of it.
    pub company: Option<String>,
    pub salutation: Option<Salutation>,
    pub first_name: Option<String>,
    pub last_name: Option<String>,
    pub second_salutation: Option<Salutation>,
    pub second_first_name: Option<String>,
    pub second_last_name: Option<String>,
    /// Database-generated: both second-name parts are present.
    pub has_second_name: bool,
    pub home_addon: Option<String>,
    pub home_street: Option<String>,
    pub home_zip: Option<String>,
    pub home_city: Option<String>,
    pub invoice_company: Option<String>,
    pub invoice_salutation: Option<Salutation>,
    pub invoice_first_name: Option<String>,
    pub invoice_last_name: Option<String>,
    pub invoice_addon: Option<String>,
    pub invoice_street: Option<String>,
    pub invoice_zip: Option<String>,
    pub invoice_city: Option<String>,
    /// Database-generated: the invoice address group is complete.
    pub has_invoice_address: bool,
}

/// Builds the invoice address block (FR-030).
///
/// With an invoice address set, the PDF shows only that recipient at that address.
/// Without one it shows the customer name, the second name as its own line when present,
/// and the home address.
///
/// A company, where there is one, goes **above** the name — DIN 5008 order, and the reason it is
/// its own column rather than something typed into `*_addon`, which prints below.
pub fn address_block(customer: &CustomerAddress) -> Vec<String> {
    let name_line =
        |salutation: Option<Salutation>, first: &Option<String>, last: &Option<String>| {
            [
                salutation.map(|value| value.to_string()),
                first.clone().filter(|value| !value.trim().is_empty()),
                last.clone().filter(|value| !value.trim().is_empty()),
            ]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" ")
        };

    let mut lines = Vec::new();
    if customer.has_invoice_address {
        lines.extend(customer.invoice_company.clone());
        lines.push(name_line(
            customer.invoice_salutation,
            &customer.invoice_first_name,
            &customer.invoice_last_name,
        ));
        lines.extend(customer.invoice_addon.clone());
        lines.extend(customer.invoice_street.clone());
        lines.push(zip_city(&customer.invoice_zip, &customer.invoice_city));
    } else {
        lines.extend(customer.company.clone());
        lines.push(name_line(
            customer.salutation,
            &customer.first_name,
            &customer.last_name,
        ));
        if customer.has_second_name {
            lines.push(name_line(
                customer.second_salutation,
                &customer.second_first_name,
                &customer.second_last_name,
            ));
        }
        lines.extend(customer.home_addon.clone());
        lines.extend(customer.home_street.clone());
        lines.push(zip_city(&customer.home_zip, &customer.home_city));
    }
    lines
        .into_iter()
        .filter(|line| !line.trim().is_empty())
        .collect()
}

fn zip_city(zip: &Option<String>, city: &Option<String>) -> String {
    [zip.clone(), city.clone()]
        .into_iter()
        .flatten()
        .filter(|value| !value.trim().is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Formats the VAT summary for the template.
pub fn vat_groups_de(groups: &[VatGroup], currency: &str) -> Vec<InvoiceVatGroup> {
    groups
        .iter()
        .map(|group| InvoiceVatGroup {
            rate: percent_de(group.vat_percent),
            net: money_de(group.net, currency),
            vat: money_de(group.vat, currency),
            gross: money_de(group.gross, currency),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::rich_text::RichText;

    fn dec(value: &str) -> Decimal {
        Decimal::from_str_exact(value).expect("test literal is a decimal")
    }

    #[test]
    fn an_iban_is_printed_in_groups_of_four() {
        assert_eq!(
            iban_de("DE02120300000000202051"),
            "DE02 1203 0000 0000 2020 51"
        );
        assert_eq!(
            iban_de("de02 1203 0000 0000 2020 51"),
            "DE02 1203 0000 0000 2020 51"
        );
        assert_eq!(
            iban_de(" DE02  1203\t0000 0000202051 "),
            "DE02 1203 0000 0000 2020 51"
        );
        assert_eq!(iban_de("AT61"), "AT61");
        assert_eq!(iban_de(""), "");
    }

    #[test]
    fn money_uses_german_conventions() {
        assert_eq!(money_de(dec("1234.5"), "EUR"), "1.234,50 €");
        // A Teilmenge's price per ml may need more than cents, never fewer than two decimals.
        assert_eq!(unit_price_de(dec("0.238"), "EUR"), "0,238 €");
        assert_eq!(unit_price_de(dec("0.30"), "EUR"), "0,30 €");
        assert_eq!(unit_price_de(dec("2.8251"), "EUR"), "2,8251 €");
        assert_eq!(unit_price_de(dec("1234.5"), "EUR"), "1.234,50 €");
        assert_eq!(money_de(dec("0.5"), "EUR"), "0,50 €");
        assert_eq!(money_de(dec("1234567.89"), "EUR"), "1.234.567,89 €");
        assert_eq!(money_de(dec("-12.30"), "EUR"), "-12,30 €");
        assert_eq!(money_de(dec("42"), "CHF"), "42,00 CHF");
    }

    #[test]
    fn numbers_trim_trailing_zeros() {
        assert_eq!(number_de(dec("1.50")), "1,5");
        assert_eq!(number_de(dec("100.00")), "100");
        assert_eq!(number_de(dec("0.125")), "0,125");
    }

    fn customer() -> CustomerAddress {
        CustomerAddress {
            salutation: Some(Salutation::Frau),
            first_name: Some("Erika".to_owned()),
            last_name: Some("Mustermann".to_owned()),
            home_street: Some("Musterweg 5".to_owned()),
            home_zip: Some("12345".to_owned()),
            home_city: Some("Musterstadt".to_owned()),
            ..CustomerAddress::default()
        }
    }

    #[test]
    fn address_block_uses_the_home_address_by_default() {
        assert_eq!(
            address_block(&customer()),
            vec!["Frau Erika Mustermann", "Musterweg 5", "12345 Musterstadt"]
        );
    }

    #[test]
    fn address_block_adds_the_second_name_on_its_own_line() {
        let mut with_second = customer();
        with_second.has_second_name = true;
        with_second.second_salutation = Some(Salutation::Herr);
        with_second.second_first_name = Some("Max".to_owned());
        with_second.second_last_name = Some("Mustermann".to_owned());

        assert_eq!(
            address_block(&with_second),
            vec![
                "Frau Erika Mustermann",
                "Herr Max Mustermann",
                "Musterweg 5",
                "12345 Musterstadt",
            ]
        );
    }

    #[test]
    fn a_company_is_the_first_line_of_the_home_address() {
        let mut business = customer();
        business.company = Some("Hundepension Musterhof GmbH".to_owned());

        assert_eq!(
            address_block(&business),
            vec![
                "Hundepension Musterhof GmbH",
                "Frau Erika Mustermann",
                "Musterweg 5",
                "12345 Musterstadt",
            ],
            "the company goes above the name, not below it like an addon",
        );
    }

    #[test]
    fn an_invoice_address_carries_its_own_company() {
        let mut business = customer();
        business.company = Some("Hundepension Musterhof GmbH".to_owned());
        business.has_invoice_address = true;
        business.invoice_company = Some("Musterhof Verwaltungs KG".to_owned());
        business.invoice_salutation = Some(Salutation::Herr);
        business.invoice_last_name = Some("Buchhalter".to_owned());
        business.invoice_street = Some("Rechnungsallee 9".to_owned());
        business.invoice_zip = Some("54321".to_owned());
        business.invoice_city = Some("Zahlstadt".to_owned());

        assert_eq!(
            address_block(&business),
            vec![
                "Musterhof Verwaltungs KG",
                "Herr Buchhalter",
                "Rechnungsallee 9",
                "54321 Zahlstadt",
            ],
            "the home company must not leak into the invoice recipient",
        );
    }

    #[test]
    fn an_invoice_address_replaces_the_customer_block_entirely() {
        let mut with_invoice = customer();
        with_invoice.has_second_name = true;
        with_invoice.second_salutation = Some(Salutation::Herr);
        with_invoice.second_last_name = Some("Mustermann".to_owned());
        with_invoice.has_invoice_address = true;
        with_invoice.invoice_salutation = Some(Salutation::Familie);
        with_invoice.invoice_last_name = Some("Mustermann".to_owned());
        with_invoice.invoice_addon = Some("c/o Fr. Müller".to_owned());
        with_invoice.invoice_street = Some("Rechnungsallee 9".to_owned());
        with_invoice.invoice_zip = Some("54321".to_owned());
        with_invoice.invoice_city = Some("Zahlstadt".to_owned());

        assert_eq!(
            address_block(&with_invoice),
            vec![
                "Familie Mustermann",
                "c/o Fr. Müller",
                "Rechnungsallee 9",
                "54321 Zahlstadt",
            ],
            "neither the customer name nor the home address appear"
        );
    }

    #[test]
    fn address_block_skips_empty_lines() {
        let sparse = CustomerAddress {
            last_name: Some("Mustermann".to_owned()),
            // A company the vet typed and cleared again must not leave a blank line behind.
            company: Some("   ".to_owned()),
            ..CustomerAddress::default()
        };
        assert_eq!(address_block(&sparse), vec!["Mustermann"]);
    }

    #[test]
    fn percentages_and_dates_are_german() {
        assert_eq!(percent_de(dec("19.000")), "19 %");
        assert_eq!(percent_de(dec("7.5")), "7,5 %");
        let date = NaiveDate::from_ymd_opt(2026, 5, 4).expect("valid date");
        assert_eq!(date_de(date), "04.05.2026");
    }

    /// Compiles the embedded template with realistic data — the guard against a template
    /// change that only breaks at invoicing time.
    fn empty_config() -> crate::config::Config {
        crate::config::Config::parse(
            r#"
            [server]
            [auth]
            username = "tierarzt"
            password_hash = "$argon2id$v=19$m=19456,t=2,p=1$c2FsdA$aGFzaA"
            [database]
            url = "postgres://unused/unused"
            [storage]
            attachments_dir = "/tmp"
            [mail]
            smtp_host = "localhost"
            from_address = "praxis@example.com"
            [invoice]
            number_pattern = "{year}-{counter:4}"
            [travel_expenses]
            rate_per_double_km = "3.50"
            minimum = "13.00"
            "#,
            "test.toml",
        )
        .expect("test config")
    }

    /// Compiles the embedded template with realistic data — the guard against a template
    /// change that only breaks at invoicing time.
    #[test]
    fn renders_the_embedded_template_to_a_pdf() {
        let config = empty_config();

        let examination = InvoiceLine {
            position: 1,
            name: "Allgemeine Untersuchung".to_owned(),
            patient: "Bello".to_owned(),
            quantity: "1".to_owned(),
            unit: String::new(),
            factor: "100 %".to_owned(),
            got_number: "1".to_owned(),
            km: String::new(),
            vat: "19 %".to_owned(),
            detail: "GOT-Nr. 1".to_owned(),
            price: "28,11 €".to_owned(),
            total: "28,11 €".to_owned(),
            redesignation: false,
        };
        let medicine = InvoiceLine {
            position: 2,
            name: "Amoxicillin 100".to_owned(),
            patient: "Minka".to_owned(),
            quantity: "30".to_owned(),
            unit: "ml".to_owned(),
            factor: String::new(),
            got_number: String::new(),
            km: String::new(),
            vat: "7 %".to_owned(),
            detail: "1 Originalpackung, Zulassungsnr: 402485.00.00".to_owned(),
            price: "0,50 €".to_owned(),
            total: "15,00 €".to_owned(),
            redesignation: false,
        };

        let document = InvoiceDocument {
            practice: PracticeBlock {
                name: "Tierärztin Dr. Käthe Musterfrau".to_owned(),
                address: "Musterweg 5\n12345 Musterstadt".to_owned(),
                address_line: "Musterweg 5, 12345 Musterstadt".to_owned(),
                email: "praxis@example.com".to_owned(),
                account_holder: "Dr. Käthe Musterfrau".to_owned(),
                iban: iban_de("DE02120300000000202051"),
                bic: "BYLADEM1001".to_owned(),
                bank_name: "Musterbank".to_owned(),
                ustid: "DE123456789".to_owned(),
                logo_present: false,
            },
            invoice: InvoiceBlock {
                number: "2026-0042".to_owned(),
                date: "04.05.2026".to_owned(),
                due_date: "18.05.2026".to_owned(),
                replaces_number: String::new(),
                replaces_date: String::new(),
                treatment_date: "03.05.2026".to_owned(),
                recipient: vec![
                    "Frau Erika Mustermann".to_owned(),
                    "Musterstraße 1".to_owned(),
                    "12345 Musterstadt".to_owned(),
                ],
                sender_line: "Tierärztin Dr. Käthe Musterfrau, Musterweg 5, 12345 Musterstadt"
                    .to_owned(),
                greeting: "Sehr geehrte Frau Mustermann".to_owned(),
                patients: vec!["Bello".to_owned(), "Minka".to_owned()],
                treatment_heading: "Behandlung/Konsultation Bello (Hund – Havaneser), \
                                    Minka (Katze) am 03.05.2026"
                    .to_owned(),
                reports: vec![
                    report(
                        "Bello",
                        "Hund, Havaneser, Geburtsdatum: 01.01.2021",
                        formatted_reason(),
                        Some(formatted_finding()),
                    ),
                    report("Minka", "Katze", plain("Impfung"), None),
                ],
                patient_groups: vec![
                    PatientGroup {
                        patient: "Bello".to_owned(),
                        description: "Hund, Havaneser, Geburtsdatum: 01.01.2021".to_owned(),
                        service_date: "03.05.2026".to_owned(),
                        items: vec![examination.clone()],
                    },
                    PatientGroup {
                        patient: "Minka".to_owned(),
                        description: "Katze".to_owned(),
                        service_date: "03.05.2026".to_owned(),
                        items: vec![medicine.clone()],
                    },
                ],
                items: vec![examination, medicine],
                vat_groups: vec![
                    InvoiceVatGroup {
                        rate: "19 %".to_owned(),
                        net: "23,62 €".to_owned(),
                        vat: "4,49 €".to_owned(),
                        gross: "28,11 €".to_owned(),
                    },
                    InvoiceVatGroup {
                        rate: "7 %".to_owned(),
                        net: "14,02 €".to_owned(),
                        vat: "0,98 €".to_owned(),
                        gross: "15,00 €".to_owned(),
                    },
                ],
                total: "43,11 €".to_owned(),
                note: "Vielen Dank für Ihr Vertrauen.".to_owned(),
                paid: false,
                qr_present: true,
                qr_payload: None,
            },
        };

        let qr = crate::domain::giro::epc_payload(
            "Tierärztin Dr. Käthe Musterfrau",
            "DE02120300000000202051",
            "BYLADEM1001",
            Decimal::from_str_exact("43.11").expect("amount"),
            "Rechnung 2026-0042",
            "EUR",
        )
        .and_then(|payload| {
            use fast_qr::convert::{Builder, Shape, svg::SvgBuilder};
            let code = fast_qr::QRBuilder::new(payload)
                .ecl(fast_qr::ECL::M)
                .build()
                .ok()?;
            Some(SvgBuilder::default().shape(Shape::Square).to_str(&code))
        });
        assert!(qr.is_some(), "the sample invoice can carry a GiroCode");

        let pdf = render_invoice(&config, &document, None, qr).expect("the template compiles");
        assert!(pdf.starts_with(b"%PDF-"), "output is a PDF");
        assert!(
            pdf.len() > 2_000,
            "a one-page invoice is a few kilobytes, got {}",
            pdf.len()
        );
        // The sans faces are the one part of the template that is not in typst-assets: an
        // unknown family falls back to the bundled serif with only a warning, which is a
        // regression nobody notices until an invoice is printed. The subset PostScript name is
        // written into the PDF, so look for it (typst prefixes it with a six-letter subset tag).
        assert!(
            pdf.windows(12).any(|window| window == b"SourceSans3-"),
            "the invoice must set in Source Sans 3, not fall back to the bundled serif"
        );
    }

    /// A reason the way the editor writes one: bold and italic words, a line break, a blank
    /// line, and a numbered list that does not start at 1.
    fn formatted_reason() -> RichText {
        serde_json::from_value(serde_json::json!({"type": "doc", "content": [
            {"type": "paragraph", "content": [
                {"type": "text", "text": "Ohr "},
                {"type": "text", "text": "gerötet", "marks": [{"type": "bold"}]},
                {"type": "text", "text": " → Otitis", "marks": [{"type": "italic"}, {"type": "underline"}]},
                {"type": "hardBreak"},
                {"type": "text", "text": "seit „drei“ Tagen …"}]},
            {"type": "paragraph"},
            {"type": "orderedList", "attrs": {"start": 2}, "content": [
                {"type": "listItem", "content": [
                    {"type": "paragraph", "content": [{"type": "text", "text": "spülen"}]}]},
                {"type": "listItem", "content": [
                    {"type": "paragraph", "content": [{"type": "text", "text": "½ Tablette"}]}]}]}]}))
        .expect("a valid document")
    }

    /// A finding that opens with a bullet list, so the label stands on a line of its own.
    fn formatted_finding() -> RichText {
        serde_json::from_value(serde_json::json!({"type": "doc", "content": [
            {"type": "bulletList", "content": [
                {"type": "listItem", "content": [
                    {"type": "paragraph", "content": [{"type": "text", "text": "Ruhe"}]}]}]},
            {"type": "paragraph", "content": [{"type": "text", "text": "Kontrolle in 7 Tagen"}]}]}))
        .expect("a valid document")
    }

    fn plain(text: &str) -> RichText {
        serde_json::from_value(serde_json::json!({"type": "doc", "content": [
            {"type": "paragraph", "content": [{"type": "text", "text": text}]}]}))
        .expect("a valid document")
    }

    fn report(
        patient: &str,
        description: &str,
        reason: RichText,
        finding: Option<RichText>,
    ) -> PatientReport {
        PatientReport {
            patient: patient.to_owned(),
            description: description.to_owned(),
            treatment_reason: reason.plain_text(),
            finding: finding
                .as_ref()
                .map(RichText::plain_text)
                .unwrap_or_default(),
            treatment_reason_blocks: reason.print_blocks(),
            finding_blocks: finding
                .as_ref()
                .map(RichText::print_blocks)
                .unwrap_or_default(),
        }
    }

    /// An operator's copy of the template from before formatting existed reads `treatment_reason`
    /// and `finding` as strings. They are still there, as plain text, so such a copy keeps
    /// rendering — without the formatting, but without an error at invoicing time either.
    #[test]
    fn a_template_from_before_formatting_still_renders() {
        let folder = tempfile::tempdir().expect("a temporary folder");
        let path = folder.path().join("invoice.typ");
        std::fs::write(
            &path,
            r#"#import sys: inputs
#let data = json(bytes(inputs.data))
#for report in data.invoice.reports [
  #if report.treatment_reason != "" [*Vorbericht und Untersuchung:* #report.treatment_reason]
  #if report.finding != "" [*Therapie und weiteres Vorgehen:* #report.finding]
]
"#,
        )
        .expect("write the template");
        let mut config = empty_config();
        config.invoice.typst_template = Some(path);

        let mut document = minimal_document();
        document.invoice.reports = vec![report(
            "Bello",
            "Hund",
            formatted_reason(),
            Some(formatted_finding()),
        )];
        let pdf =
            render_invoice(&config, &document, None, None).expect("the old template compiles");
        assert!(pdf.starts_with(b"%PDF-"), "output is a PDF");
    }

    /// A fresh install has no logo, no bank details and no findings. The template must still
    /// produce a usable invoice rather than a page of stray separators — or an error.
    #[test]
    fn renders_with_everything_the_practice_has_not_filled_in_yet() {
        let config = empty_config();
        let document = minimal_document();

        let pdf = render_invoice(&config, &document, None, None).expect("the template compiles");
        assert!(pdf.starts_with(b"%PDF-"), "output is a PDF");
    }

    /// The least an invoice can be: one line, one VAT group, nothing optional filled in.
    fn minimal_document() -> InvoiceDocument {
        InvoiceDocument {
            practice: PracticeBlock {
                name: "Praxis".to_owned(),
                address: String::new(),
                address_line: String::new(),
                email: String::new(),
                account_holder: String::new(),
                iban: String::new(),
                bic: String::new(),
                bank_name: String::new(),
                ustid: String::new(),
                logo_present: false,
            },
            invoice: InvoiceBlock {
                number: "2026-0001".to_owned(),
                date: "04.05.2026".to_owned(),
                due_date: String::new(),
                replaces_number: String::new(),
                replaces_date: String::new(),
                treatment_date: String::new(),
                recipient: vec!["Herr Mustermann".to_owned()],
                sender_line: "Praxis".to_owned(),
                greeting: "Sehr geehrter Herr Mustermann".to_owned(),
                patients: Vec::new(),
                treatment_heading: String::new(),
                reports: Vec::new(),
                patient_groups: vec![PatientGroup {
                    patient: String::new(),
                    description: String::new(),
                    service_date: String::new(),
                    items: vec![InvoiceLine {
                        position: 1,
                        name: "Beratung".to_owned(),
                        patient: String::new(),
                        quantity: "1".to_owned(),
                        unit: String::new(),
                        factor: String::new(),
                        got_number: String::new(),
                        km: String::new(),
                        vat: "19 %".to_owned(),
                        detail: String::new(),
                        price: "13,40 €".to_owned(),
                        total: "13,40 €".to_owned(),
                        redesignation: false,
                    }],
                }],
                items: Vec::new(),
                vat_groups: vec![InvoiceVatGroup {
                    rate: "19 %".to_owned(),
                    net: "11,26 €".to_owned(),
                    vat: "2,14 €".to_owned(),
                    gross: "13,40 €".to_owned(),
                }],
                total: "13,40 €".to_owned(),
                note: String::new(),
                paid: false,
                qr_present: false,
                qr_payload: None,
            },
        }
    }

    /// A practice logo, which until now no render test passed at all — which is why it shipped
    /// printing off the top of the page (issues.md 9).
    ///
    /// The geometry itself is checked end to end, where the page can be rasterised and looked
    /// at; what is worth pinning here is that a logo renders at all and reaches the output.
    /// `KVET_PDF_DUMP=/tmp/logo.pdf` writes the result out to be inspected by eye.
    #[test]
    fn renders_a_letterhead_logo() {
        let config = empty_config();
        let bare = render_invoice(&config, &minimal_document(), None, None)
            .expect("renders without a logo");

        let mut document = minimal_document();
        document.practice.logo_present = true;
        let with_logo = render_invoice(&config, &document, Some(BANDED_LOGO.to_vec()), None)
            .expect("the template compiles with a logo");

        assert!(with_logo.starts_with(b"%PDF-"), "output is a PDF");
        assert!(
            with_logo.len() > bare.len(),
            "the logo has to reach the document: {} bytes with it, {} without",
            with_logo.len(),
            bare.len(),
        );

        if let Ok(path) = std::env::var("KVET_PDF_DUMP") {
            std::fs::write(&path, &with_logo).expect("dump the pdf");
        }
    }

    /// Three colour bands, so a vertical crop is unmistakable in a dump. SVG because the
    /// settings page accepts one and it needs no image crate to build here; `rgb()` rather than
    /// hex because `"#` would close the raw string.
    const BANDED_LOGO: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 600 200">
        <rect width="600" height="67" fill="rgb(220,60,40)"/>
        <rect y="67" width="600" height="66" fill="rgb(60,160,80)"/>
        <rect y="133" width="600" height="67" fill="rgb(40,80,200)"/>
    </svg>"#;

    /// The text on each page, in reading order — the runs typst shaped, one after the other.
    fn page_texts(paged: &PagedDocument) -> Vec<String> {
        fn collect(frame: &typst::layout::Frame, into: &mut String) {
            for (_, item) in frame.items() {
                match item {
                    typst::layout::FrameItem::Group(group) => collect(&group.frame, into),
                    typst::layout::FrameItem::Text(text) => {
                        into.push_str(&text.text);
                        into.push(' ');
                    }
                    _ => {}
                }
            }
        }
        paged
            .pages()
            .iter()
            .map(|page| {
                let mut text = String::new();
                collect(&page.frame, &mut text);
                text
            })
            .collect()
    }

    /// The baseline of the first text run holding `needle`, in points from the top of its page.
    fn baseline_of(paged: &PagedDocument, needle: &str) -> Option<f64> {
        fn find(
            frame: &typst::layout::Frame,
            offset: typst::layout::Point,
            needle: &str,
        ) -> Option<f64> {
            frame.items().find_map(|(position, item)| {
                let at = offset + *position;
                match item {
                    typst::layout::FrameItem::Group(group) => find(&group.frame, at, needle),
                    typst::layout::FrameItem::Text(text) if text.text.contains(needle) => {
                        Some(at.y.to_pt())
                    }
                    _ => None,
                }
            })
        }
        paged
            .pages()
            .iter()
            .find_map(|page| find(&page.frame, typst::layout::Point::zero(), needle))
    }

    /// Between an animal's two texts stands one empty line: exactly the room a blank paragraph
    /// the vet types takes, no more and no less.
    #[test]
    fn the_reason_and_the_finding_are_one_blank_line_apart() {
        let config = empty_config();
        let paragraph = |text: &str| serde_json::json!({"type": "paragraph", "content": [{"type": "text", "text": text}]});
        let reason = |content: serde_json::Value| -> RichText {
            serde_json::from_value(serde_json::json!({"type": "doc", "content": content}))
                .expect("a valid document")
        };
        let gap = |reason: RichText, finding: Option<RichText>| {
            let mut document = minimal_document();
            document.invoice.reports = vec![report("Bello", "", reason, finding)];
            let paged = layout_invoice(&config, &document, None, None).expect("it lays out");
            let first = baseline_of(&paged, "Erste").expect("the first text is printed");
            let second = baseline_of(&paged, "Zweite").expect("the second text is printed");
            second - first
        };

        let typed = gap(
            reason(serde_json::json!([
                paragraph("Erste Zeile"),
                {"type": "paragraph"},
                paragraph("Zweite Zeile")
            ])),
            None,
        );
        let adjacent = gap(
            reason(serde_json::json!([
                paragraph("Erste Zeile"),
                paragraph("Zweite Zeile")
            ])),
            None,
        );
        let between = gap(plain("Erste Zeile"), Some(plain("Zweite Zeile")));

        assert!(
            (between - typed).abs() < 0.01,
            "{between} pt between the texts, a typed blank line takes {typed} pt"
        );
        assert!(
            between > adjacent * 1.5,
            "{between} pt is no blank line beside {adjacent} pt"
        );
    }

    /// Three animals, `positions` lines dealt out among them, and a report per animal whose
    /// texts are long enough to cross a page — every name unique, so a page can be searched.
    fn long_invoice(positions: usize) -> InvoiceDocument {
        let mut document = minimal_document();
        let line = |index: usize| InvoiceLine {
            position: i32::try_from(index).unwrap_or(0) + 1,
            name: format!("Leistung{index:02}"),
            patient: String::new(),
            quantity: "1".to_owned(),
            unit: String::new(),
            factor: "100 %".to_owned(),
            got_number: String::new(),
            km: String::new(),
            vat: "19 %".to_owned(),
            detail: "GOT-Nr. 1".to_owned(),
            price: "13,40 €".to_owned(),
            total: "13,40 €".to_owned(),
            redesignation: false,
        };
        document.invoice.patient_groups = (0..3)
            .map(|animal| PatientGroup {
                patient: format!("Katze{animal}"),
                description: format!("Rasse{animal}"),
                service_date: format!("2{animal}.10.2026"),
                items: (0..positions)
                    .filter(|index| index % 3 == animal)
                    .map(line)
                    .collect(),
            })
            .filter(|group| !group.items.is_empty())
            .collect();
        document.invoice.treatment_heading = "Behandlungsüberschrift Katze0, Katze1, Katze2 \
                                              am 26.10.2026"
            .to_owned();
        let filler = "Allgemeinbefinden ungestört, Schleimhäute rosa, Lymphknoten unauffällig. ";
        document.invoice.reports = (0..3)
            .map(|animal| {
                // The second animal's reason opens with a list, so its label stands alone.
                let reason = if animal == 1 {
                    serde_json::from_value(serde_json::json!({"type": "doc", "content": [
                        {"type": "bulletList", "content": [
                            {"type": "listItem", "content": [{"type": "paragraph",
                                "content": [{"type": "text", "text": "Listenpunkt1 Impfung"}]}]},
                            {"type": "listItem", "content": [{"type": "paragraph",
                                "content": [{"type": "text", "text": "Entwurmung"}]}]}]}]}))
                    .expect("a valid document")
                } else {
                    plain(&format!("Grund{animal} {}", filler.repeat(4)))
                };
                report(
                    &format!("Katze{animal}"),
                    &format!("Bericht{animal}"),
                    reason,
                    Some(plain(&format!("Befund{animal} {}", filler.repeat(3)))),
                )
            })
            .collect();
        document
    }

    /// A heading never ends a page apart from what it heads (issues.md: the treatment heading
    /// stood alone at the foot of page 1). Every count of positions from 1 to 40 moves the
    /// report and the animal groups a little further down, through the page break.
    #[test]
    fn headings_stay_on_the_page_of_what_follows_them() {
        let config = empty_config();
        for positions in 1..=40 {
            let document = long_invoice(positions);
            let paged = layout_invoice(&config, &document, None, None).expect("it lays out");
            let pages = page_texts(&paged);
            let page_of = |needle: &str| {
                pages
                    .iter()
                    .position(|page| page.contains(needle))
                    .unwrap_or_else(|| panic!("{needle} is printed ({positions} positions)"))
            };
            let together = |heading: &str, content: &str| {
                assert_eq!(
                    page_of(heading),
                    page_of(content),
                    "{heading} stands apart from {content} with {positions} positions"
                );
            };

            together("Behandlungsüberschrift", "Bericht0");
            together("Bericht0", "Grund0");
            together("Bericht1", "Listenpunkt1");
            together("Bericht2", "Grund2");
            // A blank line stands between an animal's two texts; a page break may take its
            // place, but the finding's label still leads the finding's first line.
            for animal in 0..3 {
                let finding = format!("Befund{animal}");
                let page = &pages[page_of(&finding)];
                let before = page.find(&finding).map_or("", |at| &page[..at]);
                assert!(
                    before
                        .trim_end()
                        .ends_with("Therapie und weiteres Vorgehen:"),
                    "the label of {finding} stands apart from it with {positions} positions"
                );
            }
            for group in &document.invoice.patient_groups {
                let first = &group.items[0].name;
                together(&format!("Tier: {}", group.patient), first);
                together(&format!("Leistungsdatum: {}", group.service_date), first);
            }
        }
    }

    /// A drug used outside its approval says so after its name; everything else prints as named.
    #[test]
    fn a_redesignated_drug_says_so_after_its_name() {
        let config = empty_config();
        let mut document = minimal_document();
        let mut drug = document.invoice.patient_groups[0].items[0].clone();
        drug.name = "Carprofen 50".to_owned();
        drug.redesignation = true;
        document.invoice.patient_groups[0].items.push(drug);

        let paged = layout_invoice(&config, &document, None, None).expect("it lays out");
        let text = page_texts(&paged).concat();
        assert!(text.contains("Carprofen 50 (Umwidmung)"), "{text}");
        assert!(text.contains("Beratung"), "{text}");
        assert!(!text.contains("Beratung (Umwidmung)"), "{text}");
    }

    /// The bank details stand large in the body, the IBAN in groups of four — with or without a
    /// GiroCode beside them — and only when the practice has an IBAN.
    #[test]
    fn the_iban_is_printed_large_and_grouped_without_a_girocode_too() {
        let config = empty_config();
        let mut document = minimal_document();
        document.practice.iban = iban_de("de02120300000000202051");
        document.invoice.qr_present = false;

        let paged = layout_invoice(&config, &document, None, None).expect("it lays out");
        let text = page_texts(&paged).concat();
        assert!(text.contains("Bankverbindung"), "{text}");
        assert!(text.contains("IBAN DE02 1203 0000 0000 2020 51"), "{text}");
        assert!(
            !text.contains("GiroCode"),
            "no code, no word about one: {text}"
        );

        document.practice.iban = String::new();
        let paged = layout_invoice(&config, &document, None, None).expect("it lays out");
        assert!(!page_texts(&paged).concat().contains("Bankverbindung"));
    }

    /// "Bereits bezahlt" (2026-12-20): no request to pay — no transfer sentence, no due date, no
    /// bank block, no GiroCode — but a line saying it was settled, where the bank block stands.
    /// The footer keeps the bank details, as on every invoice.
    #[test]
    fn a_paid_invoice_says_so_in_place_of_the_payment_request() {
        let config = empty_config();
        let mut document = minimal_document();
        document.practice.iban = iban_de("de02120300000000202051");
        document.invoice.due_date = "18.05.2026".to_owned();
        document.invoice.qr_present = true;

        let qr = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 8 8"><rect width="8" height="8"/></svg>"#;
        let paged = layout_invoice(&config, &document, None, Some(qr.to_owned()))
            .expect("the unpaid invoice lays out");
        let text = page_texts(&paged).concat();
        assert!(text.contains("Bitte überweisen"), "{text}");
        assert!(text.contains("Fälligkeitsdatum"), "{text}");
        assert!(text.contains("Bankverbindung"), "{text}");
        assert!(!text.contains("bereits beglichen"), "{text}");

        // What `build_document` hands over for a paid invoice.
        document.invoice.paid = true;
        document.invoice.due_date = String::new();
        document.invoice.qr_present = false;
        let paged = layout_invoice(&config, &document, None, None).expect("it lays out");
        let text = page_texts(&paged).concat();
        assert!(
            text.contains("Diese Rechnung wurde bereits beglichen."),
            "{text}"
        );
        assert!(!text.contains("Bitte überweisen"), "{text}");
        assert!(!text.contains("Fälligkeitsdatum"), "{text}");
        assert!(!text.contains("Bankverbindung"), "{text}");
        assert!(!text.contains("GiroCode"), "{text}");
        assert!(
            text.contains("IBAN: DE02 1203 0000 0000 2020 51"),
            "the footer keeps the bank details: {text}"
        );
    }

    /// A correction names the invoice it replaces (§ 31 Abs. 5 UStDV); any other says nothing.
    #[test]
    fn a_correction_names_the_invoice_it_replaces() {
        let config = empty_config();
        let mut document = minimal_document();
        let text =
            page_texts(&layout_invoice(&config, &document, None, None).expect("lays out")).concat();
        assert!(!text.contains("ersetzt"), "{text}");

        document.invoice.replaces_number = "2026-0027".to_owned();
        document.invoice.replaces_date = "12.12.2026".to_owned();
        let text =
            page_texts(&layout_invoice(&config, &document, None, None).expect("lays out")).concat();
        assert!(
            text.contains("Diese Rechnung ersetzt die Rechnung Nr. 2026-0027 vom 12.12.2026."),
            "{text}"
        );
    }

    /// The "Storniert" copy (2026-12-20) has the pages of the invoice that went out, each the size
    /// it was, each with the word across it — and it is a PDF that can be read back.
    #[test]
    fn a_cancelled_invoice_is_stamped_on_every_page() {
        let config = empty_config();
        let mut document = minimal_document();
        // Enough lines for a second page.
        let line = document.invoice.patient_groups[0].items[0].clone();
        document.invoice.patient_groups[0].items = (0..60).map(|_| line.clone()).collect();
        let original = render_invoice(&config, &document, None, None).expect("it renders");
        let original_pages = hayro_syntax::Pdf::new(original.clone())
            .expect("the original reads")
            .pages()
            .len();
        assert!(original_pages >= 2, "a two-page invoice for the test");

        let stamped = layout_stamped(&original).expect("it stamps");
        assert_eq!(stamped.pages().len(), original_pages);
        for page in stamped.pages() {
            let size = page.frame.size();
            assert!(
                (size.x.to_pt() - 595.28).abs() < 0.5 && (size.y.to_pt() - 841.89).abs() < 0.5,
                "A4 stays A4: {size:?}"
            );
        }
        for text in page_texts(&stamped) {
            assert!(text.contains("STORNIERT"), "{text}");
        }

        let pdf = stamp_cancelled(&original).expect("it writes");
        assert!(pdf.starts_with(b"%PDF-"));
        assert_eq!(
            hayro_syntax::Pdf::new(pdf).expect("it reads").pages().len(),
            original_pages
        );
        assert!(
            stamp_cancelled(b"not a pdf").is_err(),
            "anything else is an error, not a blank page"
        );
    }

    /// The bank details name the account holder, not the practice — they need not be the same.
    #[test]
    fn the_bank_details_name_the_account_holder() {
        let config = empty_config();
        let mut document = minimal_document();
        document.practice.iban = iban_de("DE02120300000000202051");
        document.practice.account_holder = "Dr. Käthe Musterfrau".to_owned();

        let paged = layout_invoice(&config, &document, None, None).expect("it lays out");
        let text = page_texts(&paged).concat();
        assert!(
            text.contains("Kontoinhaber: Dr. Käthe Musterfrau"),
            "{text}"
        );
    }
}
