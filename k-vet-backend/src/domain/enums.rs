//! The database enums, mapped once for both sqlx and the OpenAPI contract.
//!
//! Wire values equal the stored values (snake_case); user-facing labels are translated
//! in the frontend.

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

macro_rules! db_enum {
    ($(#[$meta:meta])* $name:ident => $type_name:literal { $($variant:ident),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(
            Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type, ToSchema,
        )]
        #[sqlx(type_name = $type_name, rename_all = "snake_case")]
        #[serde(rename_all = "snake_case")]
        pub enum $name {
            $($variant),+
        }
    };
}

db_enum! {
    /// Form of address; `familie` addresses a household.
    Salutation => "salutation" { Frau, Herr, Familie }
}

db_enum! {
    /// Original packaging (bought, stocked) versus a subset dispensed from it.
    PackagingKind => "packaging_kind" { Original, Subset }
}

db_enum! {
    /// What a drug is counted in (migration 0051): a fixed list, so that each has its singular
    /// and plural. A new unit is a code change — here, in the migration's type, and its texts in
    /// the frontend (`unit.*`, `unitName.*`).
    DrugUnit => "drug_unit" {
        Ml, Gram, Tablet, Capsule, Dose, Ampoule, Applicator, Bottle, Piece, OriginalPack
    }
}

db_enum! {
    /// A stock movement is either a dispense tied to a treatment line or a correction.
    MovementKind => "movement_kind" { Dispense, Correction }
}

db_enum! {
    /// Official fee schedule position versus a self-defined service.
    ServiceType => "service_type" { Got, SelfDefined }
}

db_enum! {
    /// What a template line refers to.
    TemplateItemKind => "template_item_kind" { DrugPackaging, Service }
}

db_enum! {
    /// What a billing line refers to.
    TreatmentItemKind => "treatment_item_kind" { DrugPackaging, Service }
}

db_enum! {
    /// Who owns an attachment: a patient, a treatment, or a referencing record.
    AttachmentKind => "attachment_kind" { PatientFile, TreatmentFile, Referenced }
}

db_enum! {
    /// Invoice lifecycle: written, released, dispatched to the customer, handed to bookkeeping.
    /// Dispatch is a precondition of the hand-off, which is what keeps one column sufficient.
    InvoiceStatus => "invoice_status" { Created, Accepted, Sent, Submitted, Cancelled }
}

db_enum! {
    /// What a queued mail carries (migration 0055): the invoice, or the Storno of a cancelled
    /// invoice that had gone out by e-mail.
    MailKind => "mail_kind" { Invoice, Cancellation }
}

db_enum! {
    /// Type of a customer email address.
    EmailType => "email_type" { Private, Work, Other }
}

impl std::fmt::Display for Salutation {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let text = match self {
            Self::Frau => "Frau",
            Self::Herr => "Herr",
            Self::Familie => "Familie",
        };
        formatter.write_str(text)
    }
}

impl DrugUnit {
    /// The German word for `quantity` of this unit, as the invoice PDF and the phone's calendar
    /// print it: the singular for exactly one, the plural for anything else — "1 Tablette",
    /// "2 Tabletten", "1,5 Tabletten", "0,5 Tabletten" (2026-12-16).
    pub fn de(self, quantity: rust_decimal::Decimal) -> &'static str {
        let one = quantity == rust_decimal::Decimal::ONE;
        match (self, one) {
            (Self::Ml, _) => "ml",
            (Self::Gram, _) => "g",
            (Self::Tablet, true) => "Tablette",
            (Self::Tablet, false) => "Tabletten",
            (Self::Capsule, true) => "Kapsel",
            (Self::Capsule, false) => "Kapseln",
            (Self::Dose, true) => "Dosis",
            (Self::Dose, false) => "Dosen",
            (Self::Ampoule, true) => "Ampulle",
            (Self::Ampoule, false) => "Ampullen",
            (Self::Applicator, true) => "Applikator",
            (Self::Applicator, false) => "Applikatoren",
            (Self::Bottle, true) => "Flasche",
            (Self::Bottle, false) => "Flaschen",
            (Self::Piece, _) => "Stück",
            (Self::OriginalPack, true) => "Originalpackung",
            (Self::OriginalPack, false) => "Originalpackungen",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::DrugUnit;
    use rust_decimal::Decimal;

    fn dec(value: &str) -> Decimal {
        Decimal::from_str_exact(value).expect("test literal is a decimal")
    }

    #[test]
    fn one_is_singular_and_everything_else_plural() {
        let cases = [
            (DrugUnit::Ml, "ml", "ml"),
            (DrugUnit::Gram, "g", "g"),
            (DrugUnit::Tablet, "Tablette", "Tabletten"),
            (DrugUnit::Capsule, "Kapsel", "Kapseln"),
            (DrugUnit::Dose, "Dosis", "Dosen"),
            (DrugUnit::Ampoule, "Ampulle", "Ampullen"),
            (DrugUnit::Applicator, "Applikator", "Applikatoren"),
            (DrugUnit::Bottle, "Flasche", "Flaschen"),
            (DrugUnit::Piece, "Stück", "Stück"),
            (
                DrugUnit::OriginalPack,
                "Originalpackung",
                "Originalpackungen",
            ),
        ];
        for (unit, one, other) in cases {
            assert_eq!(unit.de(dec("1")), one, "{unit:?}");
            assert_eq!(
                unit.de(dec("1.00")),
                one,
                "{unit:?}, as the database stores it"
            );
            for many in ["2", "1.5", "0.5", "0", "100"] {
                assert_eq!(unit.de(dec(many)), other, "{unit:?} × {many}");
            }
        }
    }
}
