-- Documents from the appointment with the invoice mail (2026-12-20): lab results uploaded to an
-- animal's record of the visit can go to the customer together with the invoice PDF. Which ones
-- is chosen when the mail is queued and kept with it, so a reopened send page shows them ticked
-- and a retry sends the same. A document deleted in the meantime simply drops out.
CREATE TABLE mail_queue_document (
    mail_queue_id BIGINT NOT NULL REFERENCES mail_queue (id) ON DELETE CASCADE,
    attachment_id BIGINT NOT NULL REFERENCES attachment (id) ON DELETE CASCADE,
    PRIMARY KEY (mail_queue_id, attachment_id)
);

CREATE INDEX mail_queue_document_attachment_idx ON mail_queue_document (attachment_id);

-- What went out with the last mail, by file name, beside `sent_email_to`.
ALTER TABLE invoice ADD COLUMN sent_email_documents TEXT[] NOT NULL DEFAULT '{}';
