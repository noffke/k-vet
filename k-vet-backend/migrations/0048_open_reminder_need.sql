-- Mitbringen counted across the coming visits (2026-12-14). A drug to bring was checked on its
-- own against the stock, so two visits wanting two doses each, with two on the shelf, both read
-- as covered. Now the visits are counted in the order they come: each open reminder needs what
-- the visits before it want of the same drug, plus its own — and is short when the lots, all
-- together, hold less than that.
--
-- From `from_instant` on (the start of the practice's day: a visit that is over gets nothing
-- any more), undated stubs last. Taken reminders are positions by then, and a position's draft
-- dispense already took its stock off the lots. A drug without an original packaging or "Ohne
-- Bestand" keeps no stock and is never short. The reminders on the appointment page, the chip
-- in the Termine list and the dashboard's "Für Mitbringen bestellen" all read this one count.
CREATE FUNCTION open_reminder_need(from_instant TIMESTAMPTZ)
RETURNS TABLE (reminder_id BIGINT, drug_id BIGINT, needed NUMERIC, in_stock NUMERIC, short BOOLEAN)
LANGUAGE sql STABLE AS $$
    WITH stock AS (
        SELECT lot_remaining.drug_id, SUM(lot_remaining.remaining) AS remaining
          FROM lot_remaining
         GROUP BY lot_remaining.drug_id
    ),
    pending AS (
        SELECT reminder.id, packaging.drug_id,
               SUM(reminder.quantity) OVER (
                   PARTITION BY packaging.drug_id
                   ORDER BY appointment.starts_at NULLS LAST, appointment.id,
                            reminder.position, reminder.id
                   ROWS BETWEEN UNBOUNDED PRECEDING AND CURRENT ROW
               ) AS needed
          FROM appointment_reminder reminder
          JOIN appointment ON appointment.id = reminder.appointment_id
          JOIN drug_packaging packaging ON packaging.id = reminder.drug_packaging_id
         WHERE reminder.taken_item_id IS NULL
           AND (appointment.starts_at IS NULL OR appointment.starts_at >= from_instant)
    )
    SELECT pending.id, pending.drug_id, pending.needed, COALESCE(stock.remaining, 0),
           EXISTS (SELECT 1 FROM drug_packaging original
                    WHERE original.drug_id = pending.drug_id AND original.kind = 'original')
           AND NOT drug.without_stock
           AND COALESCE(stock.remaining, 0) < pending.needed
      FROM pending
      JOIN drug ON drug.id = pending.drug_id
      LEFT JOIN stock ON stock.drug_id = pending.drug_id
$$;
