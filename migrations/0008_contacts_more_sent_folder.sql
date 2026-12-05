-- Fuller contacts (Roundcube's fields): more addresses and phone numbers, nickname,
-- department, postal address, website, birthday and a photo.
ALTER TABLE contacts
    ADD COLUMN more_emails TEXT[] NOT NULL DEFAULT '{}',
    ADD COLUMN phones JSONB NOT NULL DEFAULT '[]',
    ADD COLUMN nickname TEXT NOT NULL DEFAULT '',
    ADD COLUMN department TEXT NOT NULL DEFAULT '',
    ADD COLUMN address TEXT NOT NULL DEFAULT '',
    ADD COLUMN website TEXT NOT NULL DEFAULT '',
    ADD COLUMN birthday DATE,
    ADD COLUMN photo BYTEA,
    ADD COLUMN photo_type TEXT NOT NULL DEFAULT '';
-- The single phone number of 0007 becomes the first of the list. The old column stays for
-- now (unused) so a pod still on the previous version keeps working during a rollout.
UPDATE contacts SET phones = jsonb_build_array(jsonb_build_object('kind', '', 'number', phone))
 WHERE phone <> '';
CREATE INDEX contacts_more_emails ON contacts USING GIN (more_emails);

-- Where a scheduled message's sent copy goes: NULL = the Sent folder, '' = nowhere.
ALTER TABLE scheduled_sends ADD COLUMN save_to TEXT;
