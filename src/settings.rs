//! Per-account data in Postgres: preferences, identities, address book. Every query is
//! scoped by `owner` (the login address) — never trust an id from the client alone.

use std::str::FromStr;

use sqlx::{PgPool, types::Json};

use crate::{
    error::{AppError, AppResult},
    types::{
        Address, Contact, ContactGroup, ContactGroupInput, ContactInput, Identity, IdentityInput,
        Prefs, Response, ResponseInput, Suggestion, Template, TemplateInput,
    },
};

const MAX_IDENTITIES: i64 = 20;
const MAX_CONTACTS: i64 = 5000;
const MAX_GROUPS: i64 = 200;

pub async fn prefs(db: &PgPool, owner: &str) -> AppResult<Prefs> {
    let row: Option<(Json<Prefs>,)> = sqlx::query_as("SELECT data FROM prefs WHERE owner = $1")
        .bind(owner)
        .fetch_optional(db)
        .await?;
    Ok(row.map(|r| r.0.0).unwrap_or_default())
}

pub async fn save_prefs(db: &PgPool, owner: &str, p: &Prefs) -> AppResult<Prefs> {
    let mut p = p.clone();
    p.page_size = p.page_size.clamp(10, 200);
    p.undo_send_seconds = p.undo_send_seconds.min(30);
    if !matches!(p.auto_logout_minutes, 0 | 5 | 15 | 30 | 60 | 240) {
        p.auto_logout_minutes = 0;
    }
    if !matches!(p.mark_read_seconds, -1 | 0 | 5 | 10 | 20 | 30) {
        p.mark_read_seconds = 0;
    }
    // A language tag such as "en", "en-GB" or "mn"; anything else means the browser's own.
    let lang = p.compose_lang.trim();
    p.compose_lang = if lang.len() <= 12
        && lang
            .split('-')
            .all(|x| !x.is_empty() && x.chars().all(|c| c.is_ascii_alphanumeric()))
    {
        lang.to_owned()
    } else {
        String::new()
    };
    // Five labels, each a short line; blanks fall back to the default name.
    let defaults = crate::types::DEFAULT_LABELS;
    p.labels = (0..5)
        .map(|i| {
            let l: String = p
                .labels
                .get(i)
                .map(|s| s.trim())
                .unwrap_or("")
                .chars()
                .filter(|c| !c.is_control())
                .take(30)
                .collect();
            if l.is_empty() {
                defaults[i].to_owned()
            } else {
                l
            }
        })
        .collect();
    sqlx::query(
        "INSERT INTO prefs (owner, data) VALUES ($1, $2)
         ON CONFLICT (owner) DO UPDATE SET data = EXCLUDED.data",
    )
    .bind(owner)
    .bind(Json(&p))
    .execute(db)
    .await?;
    Ok(p)
}

type IdentityRow = (i64, String, String, String, bool, String);

fn identity(owner: &str, r: IdentityRow) -> Identity {
    Identity {
        id: Some(r.0),
        email: owner.to_owned(),
        name: r.1,
        reply_to: r.2,
        signature: r.3,
        is_default: r.4,
        signature_html: r.5,
    }
}

/// The account's identities, default first. Never empty: an account that saved none gets
/// a built-in one (no name, no signature).
pub async fn identities(db: &PgPool, owner: &str) -> AppResult<Vec<Identity>> {
    let rows: Vec<IdentityRow> = sqlx::query_as(
        "SELECT id, name, reply_to, signature, is_default, signature_html FROM identities
         WHERE owner = $1 ORDER BY is_default DESC, id",
    )
    .bind(owner)
    .fetch_all(db)
    .await?;
    if rows.is_empty() {
        return Ok(vec![Identity {
            id: None,
            email: owner.to_owned(),
            name: String::new(),
            reply_to: String::new(),
            signature: String::new(),
            signature_html: String::new(),
            is_default: true,
        }]);
    }
    Ok(rows.into_iter().map(|r| identity(owner, r)).collect())
}

/// The identity to send with: the requested one if it is the owner's, else the default.
pub async fn identity_for_send(db: &PgPool, owner: &str, id: Option<i64>) -> AppResult<Identity> {
    let all = identities(db, owner).await?;
    let chosen = id.and_then(|id| all.iter().find(|i| i.id == Some(id)));
    Ok(chosen.unwrap_or(&all[0]).clone())
}

fn clean_line(s: &str, field: &str, max: usize) -> AppResult<String> {
    let s = s.trim();
    if s.len() > max || s.contains(['\r', '\n']) {
        return Err(AppError::BadRequest(format!("{field} is invalid")));
    }
    Ok(s.to_owned())
}

pub async fn save_identity(
    db: &PgPool,
    owner: &str,
    i: &IdentityInput,
) -> AppResult<Vec<Identity>> {
    let name = clean_line(&i.name, "name", 200)?;
    let reply_to = clean_line(&i.reply_to, "Reply-To", 254)?;
    if !reply_to.is_empty() {
        lettre::Address::from_str(&reply_to)
            .map_err(|_| AppError::BadRequest("Reply-To is not an email address".into()))?;
    }
    if i.signature.len() > 10_000 {
        return Err(AppError::BadRequest("signature is too long".into()));
    }
    let signature = i.signature.replace("\r\n", "\n").trim_end().to_owned();
    // A formatted signature is sanitized like any outgoing HTML; pictures may be pasted in
    // (data: images), hence the larger limit.
    if i.signature_html.len() > 300_000 {
        return Err(AppError::BadRequest(
            "the formatted signature is too large (300 KB)".into(),
        ));
    }
    let signature_html = if i.signature_html.trim().is_empty() {
        String::new()
    } else {
        crate::compose::clean_outgoing_html(&i.signature_html)
    };

    let mut tx = db.begin().await?;
    let count: (i64,) = sqlx::query_as("SELECT count(*) FROM identities WHERE owner = $1")
        .bind(owner)
        .fetch_one(&mut *tx)
        .await?;
    // The first saved identity is the default whatever the client says.
    let make_default = i.is_default || count.0 == 0;
    if make_default {
        sqlx::query("UPDATE identities SET is_default = false WHERE owner = $1")
            .bind(owner)
            .execute(&mut *tx)
            .await?;
    }
    match i.id {
        Some(id) => {
            let r = sqlx::query(
                "UPDATE identities SET name = $3, reply_to = $4, signature = $5,
                        is_default = is_default OR $6, signature_html = $7
                 WHERE id = $1 AND owner = $2",
            )
            .bind(id)
            .bind(owner)
            .bind(&name)
            .bind(&reply_to)
            .bind(&signature)
            .bind(make_default)
            .bind(&signature_html)
            .execute(&mut *tx)
            .await?;
            if r.rows_affected() == 0 {
                return Err(AppError::NotFound);
            }
        }
        None => {
            if count.0 >= MAX_IDENTITIES {
                return Err(AppError::BadRequest("too many identities".into()));
            }
            sqlx::query(
                "INSERT INTO identities (owner, name, reply_to, signature, is_default, signature_html)
                 VALUES ($1, $2, $3, $4, $5, $6)",
            )
            .bind(owner)
            .bind(&name)
            .bind(&reply_to)
            .bind(&signature)
            .bind(make_default)
            .bind(&signature_html)
            .execute(&mut *tx)
            .await?;
        }
    }
    tx.commit().await?;
    identities(db, owner).await
}

pub async fn delete_identity(db: &PgPool, owner: &str, id: i64) -> AppResult<Vec<Identity>> {
    let mut tx = db.begin().await?;
    let was_default: Option<(bool,)> =
        sqlx::query_as("DELETE FROM identities WHERE id = $1 AND owner = $2 RETURNING is_default")
            .bind(id)
            .bind(owner)
            .fetch_optional(&mut *tx)
            .await?;
    if was_default.is_some_and(|d| d.0) {
        sqlx::query(
            "UPDATE identities SET is_default = true
             WHERE id = (SELECT min(id) FROM identities WHERE owner = $1)",
        )
        .bind(owner)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    identities(db, owner).await
}

type ContactRow = (i64, String, String, bool, String, String, String, String);

fn contact(r: ContactRow) -> Contact {
    Contact {
        id: r.0,
        name: r.1,
        email: r.2,
        saved: r.3,
        phone: r.4,
        organization: r.5,
        title: r.6,
        notes: r.7,
    }
}

/// Notes may span lines; everything else on a contact is one line.
fn clean_notes(s: &str) -> AppResult<String> {
    let s = s.trim().replace("\r\n", "\n");
    if s.len() > 5000 {
        return Err(AppError::BadRequest("notes are too long".into()));
    }
    Ok(s.chars()
        .filter(|c| *c == '\n' || !c.is_control())
        .collect())
}

/// Autocomplete when `q` is set (10 best, most used first); otherwise the saved address
/// book, alphabetically.
pub async fn contacts(db: &PgPool, owner: &str, q: Option<&str>) -> AppResult<Vec<Contact>> {
    let rows: Vec<ContactRow> = match q.map(str::trim).filter(|q| !q.is_empty()) {
        Some(q) => {
            let pat = format!("%{}%", q.replace(['\\', '%', '_'], ""));
            sqlx::query_as(
                "SELECT id, name, email, saved, phone, organization, title, notes FROM contacts
                 WHERE owner = $1 AND (email ILIKE $2 OR name ILIKE $2)
                 ORDER BY saved DESC, use_count DESC, last_used_at DESC NULLS LAST
                 LIMIT 10",

            )

            .bind(owner)
            .bind(pat)
            .fetch_all(db)
            .await?
        }
        None => {
            sqlx::query_as(
                "SELECT id, name, email, saved, phone, organization, title, notes FROM contacts WHERE owner = $1 AND saved
                 ORDER BY lower(coalesce(nullif(name, ''), email))",

            )

            .bind(owner)
            .fetch_all(db)
            .await?
        }
    };
    Ok(rows.into_iter().map(contact).collect())
}

pub async fn save_contact(db: &PgPool, owner: &str, c: &ContactInput) -> AppResult<Contact> {
    let name = clean_line(&c.name, "name", 200)?;
    let email = clean_line(&c.email, "email", 254)?;
    lettre::Address::from_str(&email)
        .map_err(|_| AppError::BadRequest("not an email address".into()))?;
    let phone = clean_line(&c.phone, "phone", 64)?;
    let organization = clean_line(&c.organization, "organization", 200)?;
    let title = clean_line(&c.title, "job title", 200)?;
    let notes = clean_notes(&c.notes)?;

    let row: Option<ContactRow> = match c.id {
        Some(id) => sqlx::query_as(
            "UPDATE contacts SET name = $3, email = $4, saved = true,
                 phone = $5, organization = $6, title = $7, notes = $8
                 WHERE id = $1 AND owner = $2 RETURNING id, name, email, saved, phone, organization, title, notes",

        )

        .bind(id)
        .bind(owner)
        .bind(&name)
        .bind(&email)
        .bind(&phone)
        .bind(&organization)
        .bind(&title)
        .bind(&notes)
        .fetch_optional(db)
        .await
        .map_err(unique_violation)?,
        None => {
            let n: (i64,) = sqlx::query_as("SELECT count(*) FROM contacts WHERE owner = $1")
                .bind(owner)
                .fetch_one(db)
                .await?;
            if n.0 >= MAX_CONTACTS {
                return Err(AppError::BadRequest("address book is full".into()));
            }
            // Saving an address that was only collected promotes it. Details given now fill
            // in; ones left blank keep what was there (an import doesn't wipe a phone number).
            sqlx::query_as(
                "INSERT INTO contacts (owner, name, email, saved, phone, organization, title, notes)
                 VALUES ($1, $2, $3, true, $4, $5, $6, $7)
                 ON CONFLICT (owner, lower(email)) DO UPDATE
                   SET name = EXCLUDED.name, saved = true,
                       phone = coalesce(nullif(EXCLUDED.phone, ''), contacts.phone),
                       organization = coalesce(nullif(EXCLUDED.organization, ''), contacts.organization),
                       title = coalesce(nullif(EXCLUDED.title, ''), contacts.title),
                       notes = coalesce(nullif(EXCLUDED.notes, ''), contacts.notes)
                 RETURNING id, name, email, saved, phone, organization, title, notes",

            )

            .bind(owner)
            .bind(&name)
            .bind(&email)
            .bind(&phone)
            .bind(&organization)
            .bind(&title)
            .bind(&notes)
            .fetch_optional(db)
            .await?
        }
    };
    row.map(contact).ok_or(AppError::NotFound)
}

fn unique_violation(e: sqlx::Error) -> AppError {
    match &e {
        sqlx::Error::Database(d) if d.is_unique_violation() => {
            AppError::BadRequest("that address is already in your contacts".into())
        }
        _ => e.into(),
    }
}

pub async fn delete_contact(db: &PgPool, owner: &str, id: i64) -> AppResult<()> {
    sqlx::query("DELETE FROM contacts WHERE id = $1 AND owner = $2")
        .bind(id)
        .bind(owner)
        .execute(db)
        .await?;
    Ok(())
}

/// Remembers who the user writes to, for autocomplete. Best effort: never fails a send.
pub async fn collect_recipients(db: &PgPool, owner: &str, rcpts: &[(String, String)]) {
    for (name, email) in rcpts.iter().take(100) {
        let r = sqlx::query(
            "INSERT INTO contacts (owner, name, email, use_count, last_used_at)
             VALUES ($1, $2, $3, 1, now())
             ON CONFLICT (owner, lower(email)) DO UPDATE
               SET use_count = contacts.use_count + 1, last_used_at = now(),
                   name = CASE WHEN contacts.name = '' THEN EXCLUDED.name ELSE contacts.name END",
        )
        .bind(owner)
        .bind(name)
        .bind(email)
        .execute(db)
        .await;
        if let Err(e) = r {
            tracing::warn!(error = %e, "collect recipient");
            return;
        }
    }
}

pub async fn is_contact(db: &PgPool, owner: &str, email: &str) -> AppResult<bool> {
    let r: Option<(i64,)> = sqlx::query_as(
        "SELECT id FROM contacts WHERE owner = $1 AND lower(email) = lower($2) AND saved",
    )
    .bind(owner)
    .bind(email)
    .fetch_optional(db)
    .await?;
    Ok(r.is_some())
}

// ---- Contact groups -----------------------------------------------------------------------

/// The account's groups, alphabetically, each with its members' contact ids.
pub async fn groups(db: &PgPool, owner: &str) -> AppResult<Vec<ContactGroup>> {
    let rows: Vec<(i64, String, Vec<i64>)> = sqlx::query_as(
        "SELECT g.id, g.name,
                coalesce(array_agg(m.contact_id) FILTER (WHERE m.contact_id IS NOT NULL), '{}')
         FROM contact_groups g
         LEFT JOIN contact_group_members m ON m.group_id = g.id
         WHERE g.owner = $1
         GROUP BY g.id
         ORDER BY lower(g.name)",
    )
    .bind(owner)
    .fetch_all(db)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, name, members)| ContactGroup { id, name, members })
        .collect())
}

pub async fn save_group(
    db: &PgPool,
    owner: &str,
    g: &ContactGroupInput,
) -> AppResult<ContactGroup> {
    let name = clean_line(&g.name, "group name", 100)?;
    if name.is_empty() {
        return Err(AppError::BadRequest("give the group a name".into()));
    }
    let taken = |e: sqlx::Error| match &e {
        sqlx::Error::Database(d) if d.is_unique_violation() => {
            AppError::BadRequest(format!("you already have a group called “{name}”"))
        }
        _ => e.into(),
    };
    let id: Option<(i64,)> = match g.id {
        Some(id) => sqlx::query_as(
            "UPDATE contact_groups SET name = $3 WHERE id = $1 AND owner = $2 RETURNING id",
        )
        .bind(id)
        .bind(owner)
        .bind(&name)
        .fetch_optional(db)
        .await
        .map_err(taken)?,
        None => {
            let n: (i64,) = sqlx::query_as("SELECT count(*) FROM contact_groups WHERE owner = $1")
                .bind(owner)
                .fetch_one(db)
                .await?;
            if n.0 >= MAX_GROUPS {
                return Err(AppError::BadRequest("too many groups".into()));
            }
            sqlx::query_as("INSERT INTO contact_groups (owner, name) VALUES ($1, $2) RETURNING id")
                .bind(owner)
                .bind(&name)
                .fetch_optional(db)
                .await
                .map_err(taken)?
        }
    };
    let id = id.ok_or(AppError::NotFound)?.0;
    groups(db, owner)
        .await?
        .into_iter()
        .find(|g| g.id == id)
        .ok_or(AppError::NotFound)
}

/// Deletes the group, not its contacts.
pub async fn delete_group(db: &PgPool, owner: &str, id: i64) -> AppResult<()> {
    sqlx::query("DELETE FROM contact_groups WHERE id = $1 AND owner = $2")
        .bind(id)
        .bind(owner)
        .execute(db)
        .await?;
    Ok(())
}

/// Adds or removes members. Both the group and every contact must be the owner's own saved
/// contacts: ids that aren't are ignored.
pub async fn group_members(
    db: &PgPool,
    owner: &str,
    group: i64,
    contacts: &[i64],
    add: bool,
) -> AppResult<ContactGroup> {
    let mine: Option<(i64,)> =
        sqlx::query_as("SELECT id FROM contact_groups WHERE id = $1 AND owner = $2")
            .bind(group)
            .bind(owner)
            .fetch_optional(db)
            .await?;
    if mine.is_none() {
        return Err(AppError::NotFound);
    }
    if contacts.len() > 5000 {
        return Err(AppError::BadRequest("too many contacts".into()));
    }
    if add {
        sqlx::query(
            "INSERT INTO contact_group_members (group_id, contact_id)
             SELECT $1, c.id FROM contacts c
             WHERE c.owner = $2 AND c.saved AND c.id = ANY($3)
             ON CONFLICT DO NOTHING",
        )
        .bind(group)
        .bind(owner)
        .bind(contacts)
        .execute(db)
        .await?;
    } else {
        sqlx::query(
            "DELETE FROM contact_group_members WHERE group_id = $1 AND contact_id = ANY($2)",
        )
        .bind(group)
        .bind(contacts)
        .execute(db)
        .await?;
    }
    groups(db, owner)
        .await?
        .into_iter()
        .find(|g| g.id == group)
        .ok_or(AppError::NotFound)
}

/// Autocomplete while typing a recipient: matching groups (with their members' addresses)
/// first, then contacts as `contacts()` ranks them.
pub async fn recipients(db: &PgPool, owner: &str, q: &str) -> AppResult<Vec<Suggestion>> {
    let q = q.trim();
    if q.is_empty() {
        return Ok(vec![]);
    }
    let pat = format!("%{}%", q.replace(['\\', '%', '_'], ""));
    let rows: Vec<(i64, String, Vec<String>, Vec<String>)> = sqlx::query_as(
        "SELECT g.id, g.name,
                array_agg(c.name ORDER BY lower(coalesce(nullif(c.name, ''), c.email))),
                array_agg(c.email ORDER BY lower(coalesce(nullif(c.name, ''), c.email)))
         FROM contact_groups g
         JOIN contact_group_members m ON m.group_id = g.id
         JOIN contacts c ON c.id = m.contact_id AND c.owner = g.owner
         WHERE g.owner = $1 AND g.name ILIKE $2
         GROUP BY g.id
         ORDER BY lower(g.name)
         LIMIT 5",
    )
    .bind(owner)
    .bind(&pat)
    .fetch_all(db)
    .await?;
    let mut out: Vec<Suggestion> = rows
        .into_iter()
        .map(|(id, name, names, emails)| Suggestion::Group {
            id,
            name,
            members: names
                .into_iter()
                .zip(emails)
                .map(|(n, email)| Address {
                    name: (!n.is_empty()).then_some(n),
                    email,
                })
                .collect(),
        })
        .collect();
    out.extend(
        contacts(db, owner, Some(q))
            .await?
            .into_iter()
            .map(|c| Suggestion::Contact {
                id: c.id,
                name: c.name,
                email: c.email,
            }),
    );
    Ok(out)
}

// ---- Saved replies ------------------------------------------------------------------------

const MAX_RESPONSES: i64 = 100;

pub async fn responses(db: &PgPool, owner: &str) -> AppResult<Vec<Response>> {
    let rows: Vec<(i64, String, String)> = sqlx::query_as(
        "SELECT id, name, text FROM responses WHERE owner = $1 ORDER BY lower(name), id",
    )
    .bind(owner)
    .fetch_all(db)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, name, text)| Response { id, name, text })
        .collect())
}

pub async fn save_response(
    db: &PgPool,
    owner: &str,
    r: &ResponseInput,
) -> AppResult<Vec<Response>> {
    let name = clean_line(&r.name, "name", 100)?;
    if name.is_empty() {
        return Err(AppError::BadRequest("give the reply a name".into()));
    }
    let text = r.text.replace("\r\n", "\n");
    if text.trim().is_empty() {
        return Err(AppError::BadRequest("write the reply's text".into()));
    }
    if text.len() > 20_000 {
        return Err(AppError::BadRequest("the reply is too long".into()));
    }
    match r.id {
        Some(id) => {
            let done = sqlx::query(
                "UPDATE responses SET name = $3, text = $4 WHERE id = $1 AND owner = $2",
            )
            .bind(id)
            .bind(owner)
            .bind(&name)
            .bind(&text)
            .execute(db)
            .await?;
            if done.rows_affected() == 0 {
                return Err(AppError::NotFound);
            }
        }
        None => {
            let n: (i64,) = sqlx::query_as("SELECT count(*) FROM responses WHERE owner = $1")
                .bind(owner)
                .fetch_one(db)
                .await?;
            if n.0 >= MAX_RESPONSES {
                return Err(AppError::BadRequest("too many saved replies".into()));
            }
            sqlx::query("INSERT INTO responses (owner, name, text) VALUES ($1, $2, $3)")
                .bind(owner)
                .bind(&name)
                .bind(&text)
                .execute(db)
                .await?;
        }
    }
    responses(db, owner).await
}

pub async fn delete_response(db: &PgPool, owner: &str, id: i64) -> AppResult<Vec<Response>> {
    sqlx::query("DELETE FROM responses WHERE id = $1 AND owner = $2")
        .bind(id)
        .bind(owner)
        .execute(db)
        .await?;
    responses(db, owner).await
}

// ---- Templates ----------------------------------------------------------------------------

const MAX_TEMPLATES: i64 = 100;

type TemplateRow = (i64, String, String, String, String, String, Option<String>);

pub async fn templates(db: &PgPool, owner: &str) -> AppResult<Vec<Template>> {
    let rows: Vec<TemplateRow> = sqlx::query_as(
        "SELECT id, name, recipients, cc, subject, text, html FROM templates
         WHERE owner = $1 ORDER BY lower(name), id",
    )
    .bind(owner)
    .fetch_all(db)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, name, to, cc, subject, text, html)| Template {
            id,
            name,
            to,
            cc,
            subject,
            text,
            html,
        })
        .collect())
}

pub async fn save_template(
    db: &PgPool,
    owner: &str,
    t: &TemplateInput,
) -> AppResult<Vec<Template>> {
    let name = clean_line(&t.name, "name", 100)?;
    if name.is_empty() {
        return Err(AppError::BadRequest("give the template a name".into()));
    }
    let to = clean_line(&t.to, "To", 2000)?;
    let cc = clean_line(&t.cc, "Cc", 2000)?;
    let subject = clean_line(&t.subject, "subject", 500)?;
    let text = t.text.replace("\r\n", "\n");
    if text.len() > 100_000 || t.html.as_deref().is_some_and(|h| h.len() > 500_000) {
        return Err(AppError::BadRequest("the template is too long".into()));
    }
    let html = t
        .html
        .as_deref()
        .filter(|h| !h.trim().is_empty())
        .map(crate::compose::clean_outgoing_html);
    match t.id {
        Some(id) => {
            let r = sqlx::query(
                "UPDATE templates SET name = $3, recipients = $4, cc = $5, subject = $6, text = $7, html = $8
                 WHERE id = $1 AND owner = $2",
            )
            .bind(id)
            .bind(owner)
            .bind(&name)
            .bind(&to)
            .bind(&cc)
            .bind(&subject)
            .bind(&text)
            .bind(&html)
            .execute(db)
            .await?;
            if r.rows_affected() == 0 {
                return Err(AppError::NotFound);
            }
        }
        None => {
            let n: (i64,) = sqlx::query_as("SELECT count(*) FROM templates WHERE owner = $1")
                .bind(owner)
                .fetch_one(db)
                .await?;
            if n.0 >= MAX_TEMPLATES {
                return Err(AppError::BadRequest("too many templates".into()));
            }
            sqlx::query(
                "INSERT INTO templates (owner, name, recipients, cc, subject, text, html)
                 VALUES ($1, $2, $3, $4, $5, $6, $7)",
            )
            .bind(owner)
            .bind(&name)
            .bind(&to)
            .bind(&cc)
            .bind(&subject)
            .bind(&text)
            .bind(&html)
            .execute(db)
            .await?;
        }
    }
    templates(db, owner).await
}

pub async fn delete_template(db: &PgPool, owner: &str, id: i64) -> AppResult<Vec<Template>> {
    sqlx::query("DELETE FROM templates WHERE id = $1 AND owner = $2")
        .bind(id)
        .bind(owner)
        .execute(db)
        .await?;
    templates(db, owner).await
}
