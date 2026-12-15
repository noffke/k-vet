-- The Mindestbestand in the drug's own unit (2026-12-15): ml, Tabletten, Dosen — what the vet
-- counts on the shelf and what the Bestand shows — instead of whole original packs (0044). It is
-- typed like a dispensed quantity, and a changed pack size no longer moves it.
ALTER TABLE drug ADD COLUMN min_stock NUMERIC(10, 2);

-- What was set carries over: so many packs of the original's size. An original still without a
-- size (a draft) has no amount to give, and its Mindestbestand lapses.
UPDATE drug
   SET min_stock = drug.min_stock_packs * original.quantity
  FROM drug_packaging original
 WHERE original.drug_id = drug.id
   AND original.kind = 'original'
   AND drug.min_stock_packs IS NOT NULL;

ALTER TABLE drug DROP CONSTRAINT drug_min_stock_positive;
ALTER TABLE drug DROP CONSTRAINT drug_min_stock_needs_stock;
ALTER TABLE drug DROP COLUMN min_stock_packs;

ALTER TABLE drug ADD CONSTRAINT drug_min_stock_positive
    CHECK (min_stock IS NULL OR min_stock > 0);

-- A consumable "Ohne Bestand" (migration 0043) keeps no stock to fall short of.
ALTER TABLE drug ADD CONSTRAINT drug_min_stock_needs_stock
    CHECK (NOT (without_stock AND min_stock IS NOT NULL));
