//! What an invoice's PDF says, formatted German, and the rendering of it.

use chrono::Local;
use rust_decimal::Decimal;
use sqlx::PgConnection;
use sqlx::types::Json as Jsonb;

use crate::AppState;
use crate::api::treatment_items;
use crate::domain::enums::{PackagingKind, Salutation};
use crate::domain::files::BytesSource;
use crate::domain::rich_text::RichText;
use crate::domain::{giro, money};
use crate::error::{AppError, AppResult};
use crate::mail::greeting;
use crate::pdf::{
    self, CustomerAddress, InvoiceBlock, InvoiceDocument, InvoiceLine, PatientGroup, PracticeBlock,
    date_de, money_de, number_de, percent_de, unit_price_de,
};

/// Renders the PDF and links it to the invoice as a content-addressed attachment — together with
/// what it shows (`snapshot`) and what it asks for (`total`), which are true of this PDF only.
pub(super) async fn attach_pdf(
    state: &AppState,
    invoice_id: i64,
    mut document: InvoiceDocument,
    total: Decimal,
    snapshot: serde_json::Value,
) -> AppResult<()> {
    let logo = load_logo(state).await?;
    // The flag comes off the settings row, but the bytes come off the disk, and those can
    // disagree — `load_logo` warns and carries on when the file has gone. Believing the row
    // then hands the template a `logo_present` with nothing behind it, and Typst stops on
    // "unknown image format", so a missing file would take every invoice down with it.
    document.practice.logo_present = logo.is_some();
    let config = std::sync::Arc::clone(&state.config);
    let qr = document.invoice.qr_payload.as_deref().and_then(giro_svg);

    // Typesetting is CPU-bound — keep it off the async worker threads.
    let bytes =
        tokio::task::spawn_blocking(move || pdf::render_invoice(&config, &document, logo, qr))
            .await
            .map_err(|error| AppError::internal("joining the PDF task", error))??;

    let number = sqlx::query_scalar!(
        "SELECT invoice_number FROM invoice WHERE id = $1",
        invoice_id
    )
    .fetch_one(&state.pool)
    .await?;

    let stored = state
        .files
        .store(BytesSource::new(bytes.clone()), u64::MAX)
        .await?;
    let attachment_id: i64 = sqlx::query_scalar!(
        r#"INSERT INTO attachment
               (sha256, mime_type, size_bytes, orig_name, kind)
           VALUES ($1, 'application/pdf', $2, $3, 'referenced')
           RETURNING id"#,
        stored.sha256,
        stored.size_bytes,
        format!("Rechnung-{number}.pdf"),
    )
    .fetch_one(&state.pool)
    .await?;

    sqlx::query!(
        "UPDATE invoice SET pdf_attachment_id = $2, total_gross = $3, pdf_snapshot = $4
          WHERE id = $1",
        invoice_id,
        attachment_id,
        total,
        snapshot,
    )
    .execute(&state.pool)
    .await?;
    Ok(())
}

async fn load_logo(state: &AppState) -> AppResult<Option<Vec<u8>>> {
    let sha256 = sqlx::query_scalar!(
        "SELECT attachment.sha256
         FROM global_settings
         JOIN attachment ON attachment.id = global_settings.logo_attachment_id",
    )
    .fetch_optional(&state.pool)
    .await?;

    match sha256 {
        Some(sha256) => match tokio::fs::read(state.files.content_path(&sha256)).await {
            Ok(bytes) => Ok(Some(bytes)),
            Err(error) => {
                tracing::warn!(%error, "practice logo is missing on disk, rendering without it");
                Ok(None)
            }
        },
        None => Ok(None),
    }
}

/// Assembles everything the invoice template prints, formatted German, and the sum it asks for.
pub(super) async fn build_document(
    connection: &mut PgConnection,
    state: &AppState,
    invoice_id: i64,
) -> AppResult<(InvoiceDocument, Decimal)> {
    let currency = state.config.invoice.currency.clone();

    let invoice = sqlx::query!(
        r#"SELECT invoice.invoice_number, invoice.invoice_date, invoice.due_date,
                  invoice.includes_finding, invoice.paid,
                  invoice.note, invoice.treatment_id,
                  appointment.starts_at,
                  replaced.invoice_number AS "replaces_number?",
                  replaced.invoice_date AS "replaces_date?"
           FROM invoice
           JOIN treatment ON treatment.id = invoice.treatment_id
           JOIN appointment ON appointment.id = treatment.appointment_id
           LEFT JOIN invoice replaced ON replaced.id = invoice.replaces_invoice_id
           WHERE invoice.id = $1"#,
        invoice_id,
    )
    .fetch_optional(&mut *connection)
    .await?
    .ok_or(AppError::NotFound)?;

    let settings = sqlx::query!(
        "SELECT practice_name, practice_street, practice_zip, practice_city, email, iban,
                bic, bank_name, ustid, logo_attachment_id, account_holder
         FROM global_settings LIMIT 1",
    )
    .fetch_one(&mut *connection)
    .await?;

    let patients = sqlx::query!(
        r#"SELECT patient_treatment.id,
                  patient_treatment.treatment_reason AS "treatment_reason: Jsonb<RichText>",
                  patient_treatment.finding AS "finding: Jsonb<RichText>",
                  patient.name, patient.customer_id, patient.species, patient.race,
                  patient.date_of_birth, patient.chip_number
           FROM patient_treatment
           JOIN patient ON patient.id = patient_treatment.patient_id
           WHERE patient_treatment.treatment_id = $1
           ORDER BY patient.name"#,
        invoice.treatment_id,
    )
    .fetch_all(&mut *connection)
    .await?;

    // The treatment says whose visit it was; it no longer has to be guessed from whichever
    // animal sorted first by name, which was wrong the moment a treatment held two owners.
    let customer_id = sqlx::query_scalar!(
        "SELECT customer_id FROM treatment WHERE id = $1",
        invoice.treatment_id,
    )
    .fetch_optional(&mut *connection)
    .await?
    .flatten()
    .ok_or_else(|| AppError::field("patients", "invoice.noPatient"))?;
    let recipient = recipient_lines(&mut *connection, customer_id).await?;
    let greeting = recipient.greeting.clone();

    let items = treatment_items::load_items(&mut *connection, invoice.treatment_id).await?;
    let patient_names: std::collections::HashMap<i64, String> = patients
        .iter()
        .map(|patient| (patient.id, patient.name.clone().unwrap_or_default()))
        .collect();

    let packagings = packaging_details(&mut *connection, &items).await?;

    // One entry per printed row: a dispensed drug line prints its whole packs and its rest as two.
    let groups = money::vat_summary(&treatment_items::billing_rows(&items));

    // Each printed row with the animal it is for: a line can print as two rows.
    let rows: Vec<(Option<i64>, InvoiceLine)> = items
        .iter()
        .flat_map(|item| {
            // Only worth printing when the invoice covers more than one animal.
            let patient = if patients.len() > 1 {
                item.patient_treatment_id
                    .and_then(|id| patient_names.get(&id).cloned())
                    .unwrap_or_default()
            } else {
                String::new()
            };
            invoice_rows(item, &packagings, patient, &currency)
                .into_iter()
                .map(|row| (item.patient_treatment_id, row))
        })
        .collect();

    let treatment_date = invoice
        .starts_at
        .map(|starts_at| date_de(starts_at.with_timezone(&Local).date_naive()))
        .unwrap_or_default();

    let address_lines: Vec<String> = [
        settings.practice_street.trim(),
        &format!(
            "{} {}",
            settings.practice_zip.trim(),
            settings.practice_city.trim()
        ),
    ]
    .into_iter()
    .map(str::trim)
    .filter(|line| !line.is_empty())
    .map(str::to_owned)
    .collect();

    let descriptions: std::collections::HashMap<i64, String> = patients
        .iter()
        .map(|patient| {
            (
                patient.id,
                patient_description(
                    patient.species.as_deref(),
                    patient.race.as_deref(),
                    patient.date_of_birth,
                    patient.chip_number.as_deref(),
                ),
            )
        })
        .collect();

    let patient_pairs: Vec<(i64, String)> = patients
        .iter()
        .map(|patient| (patient.id, patient.name.clone().unwrap_or_default()))
        .collect();

    let total = money::total_gross(&groups);
    // No GiroCode is not an error: an empty IBAN or a non-euro currency is ordinary
    // configuration, and it should cost the invoice its QR code, not its render.
    // Paid on the spot: nothing to transfer, so no GiroCode to scan.
    let holder = account_holder(&settings.account_holder, &settings.practice_name);
    let qr_payload = if invoice.paid {
        None
    } else {
        giro::epc_payload(
            &holder,
            &settings.iban,
            &settings.bic,
            total,
            &format!("Rechnung {}", invoice.invoice_number),
            &currency,
        )
    };

    let document = InvoiceDocument {
        practice: PracticeBlock {
            name: settings.practice_name.clone(),
            address: address_lines.join("\n"),
            address_line: address_lines.join(", "),
            email: settings.email,
            account_holder: holder,
            // Grouped in fours for the reader; the GiroCode above took the raw value.
            iban: pdf::iban_de(&settings.iban),
            bic: settings.bic,
            bank_name: settings.bank_name,
            ustid: settings.ustid,
            logo_present: settings.logo_attachment_id.is_some(),
        },
        invoice: InvoiceBlock {
            number: invoice.invoice_number,
            date: date_de(invoice.invoice_date),
            due_date: invoice.due_date.map(date_de).unwrap_or_default(),
            replaces_number: invoice.replaces_number.unwrap_or_default(),
            replaces_date: invoice.replaces_date.map(date_de).unwrap_or_default(),
            treatment_date: treatment_date.clone(),
            recipient: recipient.lines,
            sender_line: [settings.practice_name, address_lines.join(", ")]
                .into_iter()
                .filter(|part| !part.trim().is_empty())
                .collect::<Vec<_>>()
                .join(", "),
            greeting,
            patients: patients
                .iter()
                .map(|patient| patient.name.clone().unwrap_or_default())
                .collect(),
            treatment_heading: treatment_heading(&patient_pairs, &descriptions, &treatment_date),
            // One report per animal, in the order the groups print. An animal with neither a
            // reason nor a finding is left out rather than printed as a bare name, and the
            // finding is only there when the vet asked for it (FR-030).
            reports: patients
                .iter()
                .filter_map(|patient| {
                    let description = descriptions.get(&patient.id).cloned().unwrap_or_default();
                    patient_report(
                        patient.name.clone().unwrap_or_default(),
                        description,
                        patient.treatment_reason.as_ref().map(|text| &text.0),
                        patient
                            .finding
                            .as_ref()
                            .map(|text| &text.0)
                            .filter(|_| invoice.includes_finding),
                    )
                })
                .collect(),
            patient_groups: group_by_patient(&rows, &patient_names, &descriptions, &treatment_date),
            items: rows.into_iter().map(|(_, row)| row).collect(),
            vat_groups: pdf::vat_groups_de(&groups, &currency),
            total: money_de(total, &currency),
            note: invoice.note.unwrap_or_default(),
            paid: invoice.paid,
            qr_present: qr_payload.is_some(),
            qr_payload,
        },
    };
    Ok((document, total))
}

/// Packaging kind and marketing authorisation number for the grey sub-label, and whether the drug
/// is used outside its approval as a whole; none is pinned on the line, so they are read from the
/// catalog at render time.
async fn packaging_details(
    connection: &mut PgConnection,
    items: &[treatment_items::TreatmentItem],
) -> AppResult<Vec<PackagingDetail>> {
    let packaging_ids: Vec<i64> = items
        .iter()
        .filter_map(|item| item.drug_packaging_id)
        .collect();
    Ok(sqlx::query!(
        r#"SELECT packaging.id, packaging.kind AS "kind: PackagingKind", drug.approval_number,
                  drug.human_drug OR drug.redesignation AS "redesignated!", drug.without_stock,
                  drug.not_a_medicine
           FROM drug_packaging packaging
           JOIN drug ON drug.id = packaging.drug_id
           WHERE packaging.id = ANY($1)"#,
        &packaging_ids,
    )
    .fetch_all(&mut *connection)
    .await?
    .into_iter()
    .map(|row| PackagingDetail {
        id: row.id,
        kind: row.kind,
        approval_number: row.approval_number,
        redesignated: row.redesignated,
        consumable: row.without_stock,
        not_a_medicine: row.not_a_medicine,
    })
    .collect())
}

/// What one animal's record says, or nothing when it says nothing.
fn patient_report(
    patient: String,
    description: String,
    reason: Option<&RichText>,
    finding: Option<&RichText>,
) -> Option<pdf::PatientReport> {
    if reason.is_none_or(RichText::is_blank) && finding.is_none_or(RichText::is_blank) {
        return None;
    }
    Some(pdf::PatientReport {
        patient,
        description,
        treatment_reason: reason.map(RichText::plain_text).unwrap_or_default(),
        finding: finding.map(RichText::plain_text).unwrap_or_default(),
        treatment_reason_blocks: reason.map(RichText::print_blocks).unwrap_or_default(),
        finding_blocks: finding.map(RichText::print_blocks).unwrap_or_default(),
    })
}

/// Renders the GiroCode payload to an SVG for the template.
fn giro_svg(payload: &str) -> Option<String> {
    use fast_qr::convert::{Builder, Shape, svg::SvgBuilder};

    // Error-correction level M is what EPC069-12 recommends for a GiroCode.
    let code = fast_qr::QRBuilder::new(payload)
        .ecl(fast_qr::ECL::M)
        .build()
        .inspect_err(|error| tracing::warn!(%error, "the GiroCode payload did not fit a QR code"))
        .ok()?;
    Some(SvgBuilder::default().shape(Shape::Square).to_str(&code))
}

/// Catalog facts a drug line prints but does not pin: what kind of packaging it was and, for an
/// original, the marketing authorisation number.
struct PackagingDetail {
    id: i64,
    kind: PackagingKind,
    approval_number: Option<String>,
    /// The drug is a Humanpräparat, or flagged "Umwidmung" as a whole: every line of it is used
    /// outside its approval.
    redesignated: bool,
    /// A consumable "Ohne Bestand" — not an Arzneimittel, so it is counted in "Stück", not
    /// "Originalpackungen" (migration 0043).
    consumable: bool,
    /// "Kein Medikament" (migration 0045): outside the AMPreisV, so a Teilmenge carries no
    /// Anbruchaufschlag to mention.
    not_a_medicine: bool,
}

/// `Hund, Havaneser, Geburtsdatum: 01.01.2021, Chipnummer: 276098106222333` — empty parts are
/// simply left out.
///
/// The chip goes last, after the date of birth, and that position is load-bearing:
/// [`treatment_heading`] takes this same string apart again by splitting on `, Geburtsdatum:`
/// and keeping the head, so anything appended after the date stays out of the heading. Put
/// between the race and the date it would leak into it.
fn patient_description(
    species: Option<&str>,
    race: Option<&str>,
    date_of_birth: Option<chrono::NaiveDate>,
    chip_number: Option<&str>,
) -> String {
    let mut parts: Vec<String> = Vec::new();
    parts.extend(
        species
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned),
    );
    parts.extend(
        race.map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned),
    );
    parts.extend(date_of_birth.map(|date| format!("Geburtsdatum: {}", date_de(date))));
    parts.extend(
        chip_number
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|chip| format!("Chipnummer: {chip}")),
    );
    parts.join(", ")
}

/// The grey second line under a billing position.
/// Whom a transfer goes to: the account holder from Einstellungen, or — while that is empty, as
/// on every installation from before migration 0042 — the practice's name.
fn account_holder(account_holder: &str, practice_name: &str) -> String {
    let holder = account_holder.trim();
    if holder.is_empty() {
        practice_name.trim().to_owned()
    } else {
        holder.to_owned()
    }
}

/// The rows one line prints: one, or a dispensed drug's whole packs and its rest as a Teilmenge,
/// each with its own unit price and total (requirements/prices.md).
fn invoice_rows(
    item: &treatment_items::TreatmentItem,
    packagings: &[PackagingDetail],
    patient: String,
    currency: &str,
) -> Vec<InvoiceLine> {
    // "(Umwidmung)": a Humanpräparat or a drug flagged so as a whole, or this one position.
    let redesignation = item.redesignation
        || item
            .drug_packaging_id
            .and_then(|id| packagings.iter().find(|row| row.id == id))
            .is_some_and(|packaging| packaging.redesignated);
    let row = |quantity: Decimal, unit: String, detail: String, price: String, total: Decimal| {
        InvoiceLine {
            position: item.position,
            name: item.name.clone(),
            patient: patient.clone(),
            quantity: number_de(quantity),
            unit,
            factor: item.factor.map(percent_de).unwrap_or_default(),
            got_number: item.got_number.clone().unwrap_or_default(),
            km: item.km.map(number_de).unwrap_or_default(),
            vat: percent_de(item.vat_percent),
            detail,
            price,
            // Exact by construction: VAT is rounded per row, so `net + vat` needs no further
            // rounding and the column sums to the VAT group's gross (`money::vat_summary`).
            total: money_de(total, currency),
            redesignation,
        }
    };
    // The unit agrees with the number before it (2026-12-16): "1 Tablette", "2 Tabletten".
    let unit = |quantity: Decimal| item.unit.map(|unit| unit.de(quantity)).unwrap_or_default();
    let Some(dispense) = &item.dispense else {
        return vec![row(
            item.quantity,
            unit(item.quantity).to_owned(),
            line_detail(item, packagings),
            money_de(item.price_gross, currency),
            item.line_gross,
        )];
    };
    let mut rows = Vec::with_capacity(2);
    if let Some(packs) = &dispense.packs {
        let consumable = item
            .drug_packaging_id
            .and_then(|id| packagings.iter().find(|row| row.id == id))
            .is_some_and(|packaging| packaging.consumable);
        // A consumable is counted in pieces, not packs: "3 Stück" for a syringe set up as one,
        // "2 Stück à 5 m" for a roll of bandage — never "Originalpackung", which is a drug's.
        let label = match (consumable, packs.quantity == Decimal::ONE) {
            (true, _) => "Stück",
            (false, true) => "Originalpackung",
            (false, false) => "Originalpackungen",
        };
        let mut detail = if consumable && dispense.rule.pack_size == Decimal::ONE {
            format!("{} {label}", number_de(packs.quantity))
        } else {
            format!(
                "{} {label} à {} {}",
                number_de(packs.quantity),
                number_de(dispense.rule.pack_size),
                unit(dispense.rule.pack_size)
            )
        };
        if let Some(approval) = item
            .drug_packaging_id
            .and_then(|id| packagings.iter().find(|row| row.id == id))
            .and_then(|packaging| packaging.approval_number.as_deref())
            .map(str::trim)
            .filter(|approval| !approval.is_empty())
        {
            detail.push_str(&format!(", Zulassungsnr: {approval}"));
        }
        rows.push(row(
            packs.quantity,
            label.to_owned(),
            detail.trim_end().to_owned(),
            money_de(packs.price_gross, currency),
            packs.line_gross,
        ));
    }
    if let Some(rest) = &dispense.remainder {
        let not_a_medicine = item
            .drug_packaging_id
            .and_then(|id| packagings.iter().find(|row| row.id == id))
            .is_some_and(|packaging| packaging.not_a_medicine);
        // The AMPreisV's § 4 mark-up is what "mit Anbruchaufschlag" names; a product that is no
        // medicine is priced pro rata and has none.
        let surcharge = if not_a_medicine {
            ""
        } else {
            ", mit Anbruchaufschlag"
        };
        rows.push(row(
            rest.quantity,
            unit(rest.quantity).to_owned(),
            format!(
                "Teilmenge {} {}{surcharge}",
                number_de(rest.quantity),
                unit(rest.quantity)
            )
            .trim_end()
            .replace(" ,", ","),
            unit_price_de(rest.price_gross, currency),
            rest.line_gross,
        ));
    }
    rows
}

fn line_detail(item: &treatment_items::TreatmentItem, packagings: &[PackagingDetail]) -> String {
    // A GOT position always prints its number; a self-defined position that names one is only
    // charged *analogously* to it (§ 8 GOT), and the customer-facing document says which.
    if let Some(number) = item.got_number.as_deref().map(str::trim)
        && !number.is_empty()
    {
        return if item.got_analogous {
            format!("GOT-Nr. {number} (§8)")
        } else {
            format!("GOT-Nr. {number}")
        };
    }
    let Some(packaging_id) = item.drug_packaging_id else {
        return String::new();
    };
    let Some(packaging) = packagings.iter().find(|row| row.id == packaging_id) else {
        return String::new();
    };
    match packaging.kind {
        PackagingKind::Original => {
            let pack = if packaging.consumable {
                "Stück"
            } else {
                "Originalpackung"
            };
            let label = format!("{} {pack}", number_de(item.quantity));
            match packaging.approval_number.as_deref().map(str::trim) {
                Some(approval) if !approval.is_empty() => {
                    format!("{label}, Zulassungsnr: {approval}")
                }
                _ => label,
            }
        }
        PackagingKind::Subset => match item.unit {
            Some(unit) => format!("{} {}", number_de(item.quantity), unit.de(item.quantity)),
            None => number_de(item.quantity),
        },
    }
}

/// `Behandlung/Konsultation Eddie (Hund – Havaneser) am 28.07.2026`.
fn treatment_heading(
    patients: &[(i64, String)],
    descriptions: &std::collections::HashMap<i64, String>,
    treatment_date: &str,
) -> String {
    if patients.is_empty() {
        return String::new();
    }
    let named: Vec<String> = patients
        .iter()
        .map(|(id, name)| match descriptions.get(id) {
            // The heading reads "Eddie (Hund – Havaneser)"; the date of birth is already in the
            // table above, so it is dropped here.
            Some(description) if !description.is_empty() => format!(
                "{name} ({})",
                description
                    .split(", Geburtsdatum:")
                    .next()
                    .unwrap_or(description)
                    .replace(", ", " – "),
            ),
            _ => name.clone(),
        })
        .collect();
    let who = named.join(", ");
    if treatment_date.is_empty() {
        format!("Behandlung/Konsultation {who}")
    } else {
        format!("Behandlung/Konsultation {who} am {treatment_date}")
    }
}

/// Groups the printable lines per animal, keeping the vet's ordering.
///
/// Groups appear in the order their first line does, and lines keep their order inside a group,
/// so reordering positions in the treatment reorders the invoice the same way. Lines with no
/// animal (a service the vet left unattributed) collect into a trailing group with an empty
/// name, which the template prints without a `Tier:` heading.
fn group_by_patient(
    rows: &[(Option<i64>, InvoiceLine)],
    names: &std::collections::HashMap<i64, String>,
    descriptions: &std::collections::HashMap<i64, String>,
    service_date: &str,
) -> Vec<PatientGroup> {
    let mut groups: Vec<(Option<i64>, PatientGroup)> = Vec::new();
    for (key, line) in rows {
        let key = *key;
        if let Some((_, group)) = groups.iter_mut().find(|(existing, _)| *existing == key) {
            group.items.push(line.clone());
            continue;
        }
        groups.push((
            key,
            PatientGroup {
                patient: key
                    .and_then(|id| names.get(&id).cloned())
                    .unwrap_or_default(),
                description: key
                    .and_then(|id| descriptions.get(&id).cloned())
                    .unwrap_or_default(),
                service_date: service_date.to_owned(),
                items: vec![line.clone()],
            },
        ));
    }
    // Unattributed lines belong at the end, after every animal.
    groups.sort_by_key(|(key, _)| key.is_none());
    groups.into_iter().map(|(_, group)| group).collect()
}

/// The recipient of this invoice: the address block and the salutation that goes with it.
struct Recipient {
    lines: Vec<String>,
    greeting: String,
}

/// Loads the customer's address columns, formats the invoice address block and the salutation.
///
/// Both follow the *invoice* recipient when the customer has a separate invoice address —
/// addressing the envelope to one person and the letter inside to another would be a bug.
async fn recipient_lines(connection: &mut PgConnection, customer_id: i64) -> AppResult<Recipient> {
    let customer = sqlx::query!(
        r#"SELECT company, invoice_company,
                  salutation AS "salutation?: Salutation", first_name, last_name,
                  second_salutation AS "second_salutation?: Salutation",
                  second_first_name, second_last_name, has_second_name,
                  home_addon, home_street, home_zip, home_city,
                  invoice_salutation AS "invoice_salutation?: Salutation",
                  invoice_first_name, invoice_last_name, invoice_addon, invoice_street,
                  invoice_zip, invoice_city, has_invoice_address
           FROM customer WHERE id = $1"#,
        customer_id,
    )
    .fetch_optional(&mut *connection)
    .await?
    .ok_or(AppError::NotFound)?;

    let greeting = if customer.has_invoice_address {
        // The second name belongs to the household, not to the invoice recipient.
        greeting(
            customer.invoice_salutation,
            customer.invoice_last_name.as_deref().unwrap_or_default(),
            None,
            "",
        )
    } else {
        greeting(
            customer.salutation,
            customer.last_name.as_deref().unwrap_or_default(),
            customer.second_salutation,
            customer.second_last_name.as_deref().unwrap_or_default(),
        )
    };

    let lines = pdf::address_block(&CustomerAddress {
        company: customer.company,
        invoice_company: customer.invoice_company,
        salutation: customer.salutation,
        first_name: customer.first_name,
        last_name: customer.last_name,
        second_salutation: customer.second_salutation,
        second_first_name: customer.second_first_name,
        second_last_name: customer.second_last_name,
        has_second_name: customer.has_second_name,
        home_addon: customer.home_addon,
        home_street: customer.home_street,
        home_zip: customer.home_zip,
        home_city: customer.home_city,
        invoice_salutation: customer.invoice_salutation,
        invoice_first_name: customer.invoice_first_name,
        invoice_last_name: customer.invoice_last_name,
        invoice_addon: customer.invoice_addon,
        invoice_street: customer.invoice_street,
        invoice_zip: customer.invoice_zip,
        invoice_city: customer.invoice_city,
        has_invoice_address: customer.has_invoice_address,
    });

    Ok(Recipient { lines, greeting })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use chrono::NaiveDate;

    fn dob() -> Option<NaiveDate> {
        NaiveDate::from_ymd_opt(2021, 1, 1)
    }

    #[test]
    fn the_chip_number_follows_the_date_of_birth() {
        assert_eq!(
            patient_description(
                Some("Hund"),
                Some("Havaneser"),
                dob(),
                Some("276098106222333")
            ),
            "Hund, Havaneser, Geburtsdatum: 01.01.2021, Chipnummer: 276098106222333",
        );
    }

    #[test]
    fn an_animal_without_a_chip_reads_as_before() {
        assert_eq!(
            patient_description(Some("Hund"), Some("Havaneser"), dob(), None),
            "Hund, Havaneser, Geburtsdatum: 01.01.2021",
        );
        // A column that exists but holds blanks must not print an empty label.
        assert_eq!(
            patient_description(Some("Katze"), None, None, Some("   ")),
            "Katze",
        );
    }

    #[test]
    fn a_chip_only_animal_still_reads_properly() {
        assert_eq!(
            patient_description(None, None, None, Some("276098106222333")),
            "Chipnummer: 276098106222333",
        );
    }

    /// Why the chip goes *after* the date and not next to the race: the heading is built by
    /// splitting this same string on the date and keeping the head. Anything before the date
    /// ends up in the heading of the Behandlungsbericht, where the chip has no business.
    #[test]
    fn the_heading_leaves_the_chip_out() {
        let description = patient_description(
            Some("Hund"),
            Some("Havaneser"),
            dob(),
            Some("276098106222333"),
        );
        let descriptions = std::collections::HashMap::from([(1, description)]);
        let heading = treatment_heading(&[(1, "Eddie".to_owned())], &descriptions, "03.05.2026");

        assert_eq!(
            heading,
            "Behandlung/Konsultation Eddie (Hund – Havaneser) am 03.05.2026"
        );
        assert!(
            !heading.contains("Chipnummer"),
            "the chip belongs on the position table only"
        );
    }

    fn dispensed_line() -> treatment_items::TreatmentItem {
        use crate::api::dispense::{Dispense, DispensePart, DispenseRule};
        let dec = |value: &str| Decimal::from_str_exact(value).unwrap_or_default();
        treatment_items::TreatmentItem {
            id: 1,
            treatment_id: 1,
            position: 1,
            kind: crate::domain::enums::TreatmentItemKind::DrugPackaging,
            drug_packaging_id: Some(7),
            service_id: None,
            patient_treatment_id: Some(1),
            name: "Amoxicillin 100".to_owned(),
            quantity: dec("150"),
            unit: Some(crate::domain::enums::DrugUnit::Ml),
            factor: None,
            got_number: None,
            got_analogous: false,
            price_net: dec("12.50"),
            unit_net: dec("12.50"),
            price_gross: dec("14.88"),
            vat_percent: dec("19"),
            km: None,
            km_multiplier: None,
            travel_expenses: false,
            redesignation: false,
            euthanasia: false,
            line_net: dec("25.00"),
            line_gross: dec("29.76"),
            dispense: Some(Dispense {
                rule: DispenseRule {
                    pack_size: dec("100"),
                    step: Some(dec("10")),
                    freely_divisible: false,
                    preset: dec("10"),
                },
                packs: Some(DispensePart {
                    quantity: dec("1"),
                    price_gross: dec("14.88"),
                    line_net: dec("12.50"),
                    line_gross: dec("14.88"),
                }),
                remainder: Some(DispensePart {
                    quantity: dec("50"),
                    price_gross: dec("0.298"),
                    line_net: dec("12.50"),
                    line_gross: dec("14.88"),
                }),
            }),
            lots: Vec::new(),
            created_at: chrono::Utc::now(),
        }
    }

    #[test]
    fn a_dispensed_line_prints_its_packs_and_its_teilmenge_as_two_rows() {
        let packagings = [PackagingDetail {
            id: 7,
            kind: PackagingKind::Original,
            approval_number: Some("402485.00.00".to_owned()),
            redesignated: false,
            consumable: false,
            not_a_medicine: false,
        }];
        let rows = invoice_rows(&dispensed_line(), &packagings, String::new(), "EUR");
        let printed: Vec<(&str, &str, &str, &str, &str)> = rows
            .iter()
            .map(|row| {
                (
                    row.name.as_str(),
                    row.detail.as_str(),
                    row.quantity.as_str(),
                    row.price.as_str(),
                    row.total.as_str(),
                )
            })
            .collect();
        assert_eq!(
            printed,
            vec![
                (
                    "Amoxicillin 100",
                    "1 Originalpackung à 100 ml, Zulassungsnr: 402485.00.00",
                    "1",
                    "14,88 €",
                    "14,88 €",
                ),
                (
                    "Amoxicillin 100",
                    "Teilmenge 50 ml, mit Anbruchaufschlag",
                    "50",
                    "0,298 €",
                    "14,88 €",
                ),
            ]
        );
        assert_eq!(rows[0].vat, "19 %");
    }

    #[test]
    fn whole_packs_alone_print_one_row_in_the_plural() {
        let mut line = dispensed_line();
        if let Some(dispense) = line.dispense.as_mut() {
            dispense.remainder = None;
            if let Some(packs) = dispense.packs.as_mut() {
                packs.quantity = Decimal::from(2);
            }
        }
        let rows = invoice_rows(&line, &[], String::new(), "EUR");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].detail, "2 Originalpackungen à 100 ml");
    }

    /// The unit agrees with its number (2026-12-16): one tablet is "Tablette", anything else
    /// "Tabletten" — in the pack row's "à 100 Tabletten" and in the Teilmenge row alike.
    #[test]
    fn units_are_singular_for_one_and_plural_otherwise() {
        let rows = |rest: &str| {
            let mut line = dispensed_line();
            line.unit = Some(crate::domain::enums::DrugUnit::Tablet);
            if let Some(dispense) = line.dispense.as_mut() {
                if let Some(packs) = dispense.packs.as_mut() {
                    packs.quantity = Decimal::from(2);
                }
                if let Some(remainder) = dispense.remainder.as_mut() {
                    remainder.quantity = Decimal::from_str_exact(rest).unwrap_or_default();
                }
            }
            invoice_rows(&line, &[], String::new(), "EUR")
                .into_iter()
                .map(|row| (row.detail, row.unit))
                .collect::<Vec<_>>()
        };
        let one = rows("1");
        assert_eq!(one[0].0, "2 Originalpackungen à 100 Tabletten");
        assert_eq!(
            one[1],
            (
                "Teilmenge 1 Tablette, mit Anbruchaufschlag".to_owned(),
                "Tablette".to_owned()
            )
        );
        let half = rows("1.5");
        assert_eq!(
            half[1],
            (
                "Teilmenge 1,5 Tabletten, mit Anbruchaufschlag".to_owned(),
                "Tabletten".to_owned()
            )
        );
    }

    /// A consumable "Ohne Bestand" is no Arzneimittel: it is counted in "Stück" — just the
    /// number for one set up as a single piece, with its content for a larger pack.
    #[test]
    fn a_consumable_is_counted_in_pieces() {
        let consumable = [PackagingDetail {
            id: 7,
            kind: PackagingKind::Original,
            approval_number: None,
            redesignated: false,
            consumable: true,
            not_a_medicine: true,
        }];
        let detail = |pack_size: i64, packs: i64| {
            let mut line = dispensed_line();
            if let Some(dispense) = line.dispense.as_mut() {
                dispense.remainder = None;
                dispense.rule.pack_size = Decimal::from(pack_size);
                if let Some(part) = dispense.packs.as_mut() {
                    part.quantity = Decimal::from(packs);
                }
            }
            line.unit = Some(if pack_size == 1 {
                crate::domain::enums::DrugUnit::Piece
            } else {
                crate::domain::enums::DrugUnit::Ml
            });
            invoice_rows(&line, &consumable, String::new(), "EUR")[0]
                .detail
                .clone()
        };
        // A syringe, set up as one piece: three of them.
        assert_eq!(detail(1, 3), "3 Stück");
        assert_eq!(detail(1, 1), "1 Stück");
        // A 500 ml bottle of disinfectant: two bottles.
        assert_eq!(detail(500, 2), "2 Stück à 500 ml");
    }

    /// A Teilmenge of a product that is no medicine is its share of the pack, not an AMPreisV
    /// Teilmenge: the row says nothing of an Anbruchaufschlag it does not carry.
    #[test]
    fn a_teilmenge_of_a_product_that_is_no_medicine_has_no_anbruchaufschlag() {
        let packagings = [PackagingDetail {
            id: 7,
            kind: PackagingKind::Original,
            approval_number: None,
            redesignated: false,
            consumable: false,
            not_a_medicine: true,
        }];
        let rows = invoice_rows(&dispensed_line(), &packagings, String::new(), "EUR");
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].detail, "1 Originalpackung à 100 ml");
        assert_eq!(rows[1].detail, "Teilmenge 50 ml");
    }

    #[test]
    fn both_rows_of_a_dispensed_line_go_to_its_animal() {
        let packagings = [];
        let rows: Vec<(Option<i64>, InvoiceLine)> =
            invoice_rows(&dispensed_line(), &packagings, String::new(), "EUR")
                .into_iter()
                .map(|row| (Some(1), row))
                .collect();
        let names = std::collections::HashMap::from([(1, "Bello".to_owned())]);
        let groups = group_by_patient(
            &rows,
            &names,
            &std::collections::HashMap::new(),
            "15.11.2026",
        );
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].patient, "Bello");
        assert_eq!(
            groups[0].items.len(),
            2,
            "the pack row and the Teilmenge row"
        );
    }

    #[test]
    fn a_drug_used_outside_its_approval_is_marked_on_every_row() {
        let catalogue = |redesignated: bool| {
            [PackagingDetail {
                id: 7,
                kind: PackagingKind::Original,
                approval_number: None,
                redesignated,
                consumable: false,
                not_a_medicine: false,
            }]
        };
        let marks = |line: &treatment_items::TreatmentItem, packagings: &[PackagingDetail]| {
            invoice_rows(line, packagings, String::new(), "EUR")
                .iter()
                .map(|row| row.redesignation)
                .collect::<Vec<_>>()
        };

        // Neither the drug nor the position: plain.
        assert_eq!(
            marks(&dispensed_line(), &catalogue(false)),
            vec![false, false]
        );
        // A Humanpräparat, or a drug flagged "Umwidmung": both rows of the line.
        assert_eq!(marks(&dispensed_line(), &catalogue(true)), vec![true, true]);
        // Only this position ticked.
        let mut ticked = dispensed_line();
        ticked.redesignation = true;
        assert_eq!(marks(&ticked, &catalogue(false)), vec![true, true]);
        // A service is never one, whatever a packaging of the same id would say.
        let mut service = dispensed_line();
        service.drug_packaging_id = None;
        service.dispense = None;
        assert_eq!(marks(&service, &catalogue(true)), vec![false]);
    }

    #[test]
    fn the_account_holder_falls_back_to_the_practice_name() {
        assert_eq!(
            account_holder("Dr. Käthe Musterfrau", "Tierarztpraxis am Park"),
            "Dr. Käthe Musterfrau"
        );
        assert_eq!(
            account_holder("  ", "Tierarztpraxis am Park"),
            "Tierarztpraxis am Park"
        );
    }
}
