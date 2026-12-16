-- A drug's unit is one of a fixed list (2026-12-16). As free text it had drifted — "Dosis",
-- "Dosen" and "ID" for one unit, "ml" and "ml Injektion" for another — and a free word has no
-- plural, so texts read "1 Tabletten" or "3 Tablette". As an enum each unit has its singular
-- and plural in both languages (the frontend's i18n, `DrugUnit::de` for the invoice PDF). A new
-- unit is a code change: a value here, its texts, and the variant in `domain/enums.rs`.
CREATE TYPE drug_unit AS ENUM (
    'ml', 'gram', 'tablet', 'capsule', 'dose', 'ampoule', 'applicator', 'bottle', 'piece',
    'original_pack'
);

-- What the practice wrote so far, and which unit it meant (the developer's list from prod and
-- staging, 2026-12-16, and "Gramm" for two ointments in an older copy of prod), plus each unit's
-- own plural, which nobody wrote but anyone might have.
CREATE TEMP TABLE unit_spelling (spelling TEXT PRIMARY KEY, unit drug_unit NOT NULL)
    ON COMMIT DROP;
INSERT INTO unit_spelling (spelling, unit) VALUES
    ('ml', 'ml'), ('ml Injektion', 'ml'),
    ('Gramm', 'gram'), ('g', 'gram'),
    ('Tablette', 'tablet'), ('Tabletten', 'tablet'), ('Tbl', 'tablet'),
    ('Kautablette', 'tablet'), ('Kautabletten', 'tablet'),
    ('Kapsel', 'capsule'), ('Kapseln', 'capsule'),
    ('Dosis', 'dose'), ('Dosen', 'dose'), ('ID', 'dose'),
    ('Ampulle', 'ampoule'), ('Ampullen', 'ampoule'),
    ('Applikator', 'applicator'), ('Applikatoren', 'applicator'),
    ('Flasche', 'bottle'), ('Flaschen', 'bottle'),
    ('Stück', 'piece'), ('Rolle', 'piece'), ('Rollen', 'piece'),
    ('Originalpackung', 'original_pack'), ('Originalpackungen', 'original_pack');

-- A unit nobody mapped stops the migration — on staging, before prod — and says which, rather
-- than becoming NULL unnoticed. Add it to the list above.
DO $$
DECLARE
    unknown TEXT;
BEGIN
    SELECT string_agg(DISTINCT format('"%s" (%s)', used.unit, used.source), ', ')
      INTO unknown
      FROM (SELECT btrim(unit) AS unit, 'drug_packaging' AS source FROM drug_packaging
            UNION ALL SELECT btrim(unit), 'treatment_item' FROM treatment_item
            UNION ALL SELECT btrim(unit), 'treatment_template_item' FROM treatment_template_item
            UNION ALL SELECT btrim(unit), 'price_quote_line' FROM price_quote_line) used
     WHERE used.unit <> ''
       AND NOT EXISTS (SELECT 1 FROM unit_spelling WHERE unit_spelling.spelling = used.unit);
    IF unknown IS NOT NULL THEN
        RAISE EXCEPTION 'Unknown drug units — map them in 0051_drug_unit.sql: %', unknown;
    END IF;
END $$;

-- A released invoice's PDF is fingerprinted with its lines' units (`print_snapshot`). Those whose
-- PDF matches today still match after this, which only renames the unit: remembered here, they
-- are fingerprinted again below, as migration 0034 did. One already out of date stays so.
CREATE TEMP TABLE current_pdf ON COMMIT DROP AS
SELECT invoice.id FROM invoice
 WHERE invoice.pdf_snapshot IS NOT NULL AND NOT invoice_pdf_out_of_date(invoice.id);

-- `ALTER … USING` takes no subquery; a function may hold one. Blank is no unit (the API never
-- stored one: it made a blank unit NULL).
CREATE FUNCTION pg_temp.drug_unit_of(spelling TEXT) RETURNS drug_unit
LANGUAGE sql STABLE AS $$
    SELECT unit FROM unit_spelling WHERE unit_spelling.spelling = btrim($1)
$$;

-- The view reads the column whose type changes; it comes back unchanged (as in 0045).
DROP VIEW drug_dispense_rule;

ALTER TABLE drug_packaging
    ALTER COLUMN unit TYPE drug_unit USING pg_temp.drug_unit_of(unit);
ALTER TABLE treatment_item
    ALTER COLUMN unit TYPE drug_unit USING pg_temp.drug_unit_of(unit);
ALTER TABLE treatment_template_item
    ALTER COLUMN unit TYPE drug_unit USING pg_temp.drug_unit_of(unit);
ALTER TABLE price_quote_line
    ALTER COLUMN unit TYPE drug_unit USING pg_temp.drug_unit_of(unit);

-- What dispensing needs to know: a "beliebig teilbar" product without a Teilmenge bills its rest
-- pro rata of the pack price instead of as an AMPreisV Teilmenge (`dispense::pricing`).
CREATE VIEW drug_dispense_rule AS
SELECT drug.id                   AS drug_id,
       original.id               AS original_id,
       original.unit             AS unit,
       original.quantity         AS pack_size,
       original.sales_price_net  AS pack_price_net,
       original.list_price_net   AS list_price_net,
       original.draft            AS original_draft,
       drug.name                 AS drug_name,
       drug.vat_percent          AS vat_percent,
       drug.human_drug           AS human_drug,
       drug.freely_divisible     AS freely_divisible,
       smallest.quantity         AS subset_size,
       smallest.sales_price_net  AS subset_price_net,
       drug.not_a_medicine       AS not_a_medicine
  FROM drug
  JOIN drug_packaging original ON original.drug_id = drug.id AND original.kind = 'original'
  LEFT JOIN LATERAL (
      SELECT subset.quantity, subset.sales_price_net
        FROM drug_packaging subset
       WHERE subset.drug_id = drug.id
         AND subset.kind = 'subset'
         AND NOT subset.draft AND NOT subset.archived
         AND subset.quantity > 0
         AND subset.sales_price_net IS NOT NULL
       ORDER BY subset.quantity, subset.id
       LIMIT 1
  ) smallest ON true;

-- Nobody changed these invoices: their `updated_at` stays.
ALTER TABLE invoice DISABLE TRIGGER invoice_set_updated_at;
UPDATE invoice
   SET pdf_snapshot = print_snapshot(invoice.treatment_id, invoice.includes_finding)
 WHERE invoice.id IN (SELECT id FROM current_pdf);
ALTER TABLE invoice ENABLE TRIGGER invoice_set_updated_at;
