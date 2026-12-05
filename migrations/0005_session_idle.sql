-- Auto sign-out: a session idle for longer than this many minutes is gone (the account's
-- preference, copied to its sessions). NULL keeps the default idle limit (12 hours).
ALTER TABLE sessions ADD COLUMN idle_minutes INTEGER;
