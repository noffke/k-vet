-- "Anmerkung Adresse" (2026-12-01): how to get there — where to park, which gate, the flat at
-- the back of the yard. Shown where the vet drives from: the appointment, the Termine list, the
-- event on the phone and the customer's contact. Free text, never required, and not one of the
-- address columns 0031 watches: a note does not send the customer back to Google for the route.
ALTER TABLE customer ADD COLUMN address_note TEXT;

COMMENT ON COLUMN customer.address_note IS
    'Driving or parking instructions, where to find the flat; shown with the address on appointments and on the phone.';
