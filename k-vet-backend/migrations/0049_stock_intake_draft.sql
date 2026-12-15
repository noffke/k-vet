-- A Wareneingang as it is being entered (2026-12-15): kept from the first field typed or the
-- first pack scanned, so a forgotten "Preis korrekt – hinzufügen" loses nothing. The drug's page
-- lists it, highlighted as incomplete, to be resumed or deleted.
--
-- A table of its own rather than a draft lot: a lot is stock — `lot_remaining`, FEFO, the expiry
-- tile, Mitbringen's count and every report read it — and must never be half a lot. Booking makes
-- the lot and deletes the draft in one transaction (`api::intake_drafts::book`). Nothing sweeps
-- these: each holds work the vet started.
CREATE TABLE stock_intake_draft (
    id                BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    packaging_id      BIGINT NOT NULL,
    packaging_kind    packaging_kind NOT NULL DEFAULT 'original',
    -- Empty means today, as for an intake booked directly.
    arrival_date      DATE,
    packages_received INTEGER,
    batch_number      TEXT,
    expiration_date   DATE,
    -- The list price as typed; NULL confirms the packaging's current one when booked.
    list_price_net    NUMERIC(10, 2),
    created_at        TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at        TIMESTAMPTZ NOT NULL DEFAULT now(),
    -- Stock comes in on original packagings only, as for lots.
    CONSTRAINT stock_intake_draft_original_only CHECK (packaging_kind = 'original'),
    CONSTRAINT stock_intake_draft_packages_positive CHECK (packages_received > 0),
    CONSTRAINT stock_intake_draft_list_price_positive CHECK (list_price_net > 0),
    CONSTRAINT stock_intake_draft_packaging_fkey FOREIGN KEY (packaging_id, packaging_kind)
        REFERENCES drug_packaging (id, kind) ON DELETE CASCADE
);

CREATE TRIGGER stock_intake_draft_set_updated_at BEFORE UPDATE ON stock_intake_draft
    FOR EACH ROW EXECUTE FUNCTION set_updated_at();

CREATE INDEX stock_intake_draft_packaging_idx ON stock_intake_draft (packaging_id);
