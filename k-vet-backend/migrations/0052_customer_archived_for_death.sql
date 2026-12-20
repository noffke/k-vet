-- A customer whose animals have all died is archived a set number of days after the last death
-- (2026-12-20; `[customers] archive_after_death_days`, off unless set): they drop out of the
-- pickers and off the phone's address book, and "Archivierte anzeigen" still finds them.
--
-- The nightly job must act once per death, not every night: a customer the vet takes out of
-- the archive again stays out. This column is the last death already dealt with — the one the
-- job archived the customer for, or the last one known when the vet un-archived them. Only a
-- later death archives the customer again.
ALTER TABLE customer ADD COLUMN archived_for_death DATE;
