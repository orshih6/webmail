-- Whole messages to start from: recipients, subject and body.
CREATE TABLE templates (
    id         BIGSERIAL PRIMARY KEY,
    owner      TEXT NOT NULL,
    name       TEXT NOT NULL,
    recipients TEXT NOT NULL DEFAULT '',
    cc         TEXT NOT NULL DEFAULT '',
    subject    TEXT NOT NULL DEFAULT '',
    text       TEXT NOT NULL DEFAULT '',
    html       TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX templates_owner_idx ON templates (owner);

-- A formatted signature (sanitized HTML) for rich-text messages; '' = use the plain one.
ALTER TABLE identities ADD COLUMN signature_html TEXT NOT NULL DEFAULT '';
