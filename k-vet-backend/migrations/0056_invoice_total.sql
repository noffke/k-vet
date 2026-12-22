-- What an invoice came to, as its PDF says. It was worked out from the treatment's lines each
-- time it was shown, so an invoice whose positions were changed afterwards — a cancelled one, one
-- waiting to be corrected — showed a sum it had never asked for, and a mail sent later named
-- another than the PDF attached to it.
--
-- Written together with the PDF. NULL without a PDF, and for an older invoice whose PDF was out
-- of date already: what it asked for is only on paper, so the lines go on answering. The others
-- are filled in when the application starts (`invoices::fill_totals`), since the sum is the
-- application's to compute.
ALTER TABLE invoice ADD COLUMN total_gross NUMERIC(12, 2);

-- A factor of zero makes a position free, a negative one a credit; `price_quote_line` refuses
-- both already. NOT VALID: a line that has one keeps it, and does not hold the update up.
ALTER TABLE treatment_item
    ADD CONSTRAINT treatment_item_factor_positive CHECK (factor > 0) NOT VALID;
