-- Saved replies the user inserts while writing.
CREATE TABLE responses (
    id         BIGSERIAL PRIMARY KEY,
    owner      TEXT NOT NULL,
    name       TEXT NOT NULL,
    text       TEXT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX responses_owner_idx ON responses (owner);

-- The mail password, kept only while the account has something scheduled or snoozed, so
-- the server can act with webmail closed. Encrypted under SCHEDULE_KEY (AES-256-GCM),
-- which is not in the database: a dump alone reveals nothing. Deleted as soon as nothing
-- is pending (src/schedule.rs).
CREATE TABLE stored_credentials (
    owner      TEXT PRIMARY KEY,
    nonce      BYTEA NOT NULL,
    secret     BYTEA NOT NULL,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

-- Send later. `wire` is the message as it goes over SMTP (no Bcc header), `stored` the copy
-- for Sent (with Bcc). Drafts are removed when a message is scheduled; cancelling puts it
-- back in Drafts.
CREATE TABLE scheduled_sends (
    id          BIGSERIAL PRIMARY KEY,
    owner       TEXT NOT NULL,
    send_at     TIMESTAMPTZ NOT NULL,
    subject     TEXT NOT NULL,
    recipients  JSONB NOT NULL,          -- [{name, email}] for the list view
    envelope_to TEXT[] NOT NULL,
    wire        BYTEA NOT NULL,
    stored      BYTEA NOT NULL,
    reply_of    JSONB,                   -- {folder, uid} to flag \Answered once sent
    forward_of  JSONB,                   -- {folder, uid} to flag $Forwarded once sent
    attempts    INTEGER NOT NULL DEFAULT 0,
    next_try    TIMESTAMPTZ,
    error       TEXT,                    -- failed for good: kept for the user to see
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX scheduled_sends_due ON scheduled_sends (send_at) WHERE error IS NULL;
CREATE INDEX scheduled_sends_owner ON scheduled_sends (owner);

-- Snooze: the message waits in the Snoozed folder until `until`, then goes back to
-- `return_to`, unread. Found again by UID (while UIDVALIDITY holds) or Message-ID.
CREATE TABLE snoozes (
    id           BIGSERIAL PRIMARY KEY,
    owner        TEXT NOT NULL,
    folder       TEXT NOT NULL,          -- the Snoozed folder's path
    uid          BIGINT NOT NULL,
    uid_validity BIGINT,
    message_id   TEXT,
    return_to    TEXT NOT NULL,
    until        TIMESTAMPTZ NOT NULL,
    attempts     INTEGER NOT NULL DEFAULT 0,
    created_at   TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX snoozes_due ON snoozes (until);
CREATE INDEX snoozes_owner ON snoozes (owner);
