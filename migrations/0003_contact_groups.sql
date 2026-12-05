-- Contact groups. A group belongs to one account (owner = login address) and holds that
-- account's saved contacts; writing to a group writes to each member.
CREATE TABLE contact_groups (
    id         BIGSERIAL PRIMARY KEY,
    owner      TEXT NOT NULL,
    name       TEXT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE UNIQUE INDEX contact_groups_owner_name ON contact_groups (owner, lower(name));

CREATE TABLE contact_group_members (
    group_id   BIGINT NOT NULL REFERENCES contact_groups (id) ON DELETE CASCADE,
    contact_id BIGINT NOT NULL REFERENCES contacts (id) ON DELETE CASCADE,
    PRIMARY KEY (group_id, contact_id)
);
CREATE INDEX contact_group_members_contact ON contact_group_members (contact_id);
