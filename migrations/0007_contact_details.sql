-- Phone, organization, job title and notes on saved contacts (Roundcube has these and more).
ALTER TABLE contacts
    ADD COLUMN phone TEXT NOT NULL DEFAULT '',
    ADD COLUMN organization TEXT NOT NULL DEFAULT '',
    ADD COLUMN title TEXT NOT NULL DEFAULT '',
    ADD COLUMN notes TEXT NOT NULL DEFAULT '';
