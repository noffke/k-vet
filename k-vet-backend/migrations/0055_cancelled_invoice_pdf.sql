-- A cancelled invoice that had gone out by e-mail reaches the customer once more, stamped
-- "Storniert", so that a customer holding several invoice mails can tell which one counts
-- (2026-12-20). Cancelling is mostly a correction, so it usually travels with the corrected
-- invoice; a Storno with nothing to replace it goes out in a mail of its own.

-- The corrected invoice names the one it replaces — printed on it ("Diese Rechnung ersetzt die
-- Rechnung Nr. … vom …", § 31 Abs. 5 UStDV) and used to attach the old one's "Storniert" copy.
-- An invoice is replaced once.
ALTER TABLE invoice
    ADD COLUMN replaces_invoice_id BIGINT REFERENCES invoice (id),
    ADD CONSTRAINT invoice_replaces_another CHECK (replaces_invoice_id <> id);
CREATE UNIQUE INDEX invoice_replaced_once_idx
    ON invoice (replaces_invoice_id) WHERE replaces_invoice_id IS NOT NULL;

-- The "Storniert" copy is made once, from the PDF that went out, and kept: what is downloaded
-- and what is mailed are the same file, and it can be looked at later as the customer got it.
-- The original stays in `pdf_attachment_id`.
ALTER TABLE invoice
    ADD COLUMN cancelled_pdf_attachment_id BIGINT REFERENCES attachment (id) ON DELETE SET NULL,
    ADD CONSTRAINT invoice_cancelled_pdf_when_cancelled
        CHECK (cancelled_pdf_attachment_id IS NULL OR status = 'cancelled');

-- When the "Storniert" copy reached the customer, and where — with the corrected invoice or on
-- its own.
ALTER TABLE invoice
    ADD COLUMN ts_cancellation_sent_email TIMESTAMPTZ,
    ADD COLUMN cancellation_sent_to TEXT[] NOT NULL DEFAULT '{}';

-- What a queued mail is: the invoice, or the Storno of a cancelled one. `with_replaced` puts
-- the "Storniert" copy of the invoice it replaces beside an invoice mail.
CREATE TYPE mail_kind AS ENUM ('invoice', 'cancellation');
ALTER TABLE mail_queue
    ADD COLUMN kind mail_kind NOT NULL DEFAULT 'invoice',
    ADD COLUMN with_replaced BOOLEAN NOT NULL DEFAULT false,
    ADD CONSTRAINT mail_queue_replaced_with_an_invoice CHECK (NOT with_replaced OR kind = 'invoice');
