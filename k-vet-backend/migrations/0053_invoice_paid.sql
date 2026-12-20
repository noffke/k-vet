-- "Bereits bezahlt" (2026-12-20): a customer who paid in cash still gets an invoice. It has no
-- due date and no payment request — no transfer sentence, no bank block, no GiroCode — and says
-- instead that it has been settled. Set when the invoice is written, like `includes_finding`.
ALTER TABLE invoice ADD COLUMN paid BOOLEAN NOT NULL DEFAULT false;

-- Nothing is due on an invoice already paid.
ALTER TABLE invoice ADD CONSTRAINT invoice_paid_has_no_due_date CHECK (NOT paid OR due_date IS NULL);
