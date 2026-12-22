-- The note an appointment made on the phone came with. Deleting the entry on the phone deletes the
-- appointment only while nothing of k-vet's is on it, and a note written or changed here is; the
-- note as it arrived is what tells the two apart. NULL for the ones made before: their note may
-- have been changed, so a deletion hides them instead.
ALTER TABLE appointment ADD COLUMN calendar_note TEXT;
