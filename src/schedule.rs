//! Send later and snooze: work the server does at a set time, with webmail closed.
//!
//! Acting without the user needs their mail password. It is kept only while the account has
//! something pending, encrypted under SCHEDULE_KEY (not stored in the database), and deleted
//! as soon as nothing is left — the same trade Roundcube makes for every session, limited
//! to the accounts and the time it is needed for.

use std::time::Duration;

use aes_gcm::{Nonce, aead::Aead};
use serde::{Deserialize, Serialize};
use sqlx::{PgPool, types::Json};

use crate::{
    AppState,
    error::{AppError, AppResult},
    imap::ops,
    session::{self, Auth},
    types::MessageRef,
};

/// How often due work is looked for.
const TICK: Duration = Duration::from_secs(20);
/// A send that keeps failing for transient reasons is given up after this many tries.
const MAX_ATTEMPTS: i32 = 6;
pub const SNOOZED: &str = "Snoozed";

fn key(st: &AppState) -> AppResult<[u8; 32]> {
    st.config
        .schedule_key
        .ok_or_else(|| AppError::BadRequest("send later and snooze are not set up here".into()))
}

/// Keeps (or refreshes) the password for the background worker.
pub async fn remember(st: &AppState, auth: &Auth) -> AppResult<()> {
    let key = key(st)?;
    let nonce: [u8; 12] = rand::random();
    let secret = session::cipher(&key)
        .encrypt(&Nonce::from(nonce), auth.password.as_bytes())
        .map_err(|_| anyhow::anyhow!("encrypt stored credential"))?;
    sqlx::query(
        "INSERT INTO stored_credentials (owner, nonce, secret) VALUES ($1, $2, $3)
         ON CONFLICT (owner) DO UPDATE SET nonce = $2, secret = $3, updated_at = now()",
    )
    .bind(&auth.email)
    .bind(&nonce[..])
    .bind(&secret)
    .execute(&st.db)
    .await?;
    Ok(())
}

/// After sign-in: if a password is kept, replace it with the one that just worked (the user
/// may have changed it), so pending work doesn't fail on a stale one.
pub async fn refresh(st: &AppState, auth: &Auth) {
    if st.config.schedule_key.is_none() {
        return;
    }
    let kept: Result<Option<(String,)>, _> =
        sqlx::query_as("SELECT owner FROM stored_credentials WHERE owner = $1")
            .bind(&auth.email)
            .fetch_optional(&st.db)
            .await;
    if matches!(kept, Ok(Some(_)))
        && let Err(e) = remember(st, auth).await
    {
        tracing::warn!(error = %e, "refresh stored credential");
    }
}

async fn recall(st: &AppState, owner: &str) -> AppResult<Option<Auth>> {
    let key = key(st)?;
    let row: Option<(Vec<u8>, Vec<u8>)> =
        sqlx::query_as("SELECT nonce, secret FROM stored_credentials WHERE owner = $1")
            .bind(owner)
            .fetch_optional(&st.db)
            .await?;
    let Some((nonce, secret)) = row else {
        return Ok(None);
    };
    let nonce: [u8; 12] = nonce
        .try_into()
        .map_err(|_| anyhow::anyhow!("bad stored nonce"))?;
    let pass = session::cipher(&key)
        .decrypt(&Nonce::from(nonce), secret.as_slice())
        .ok()
        .and_then(|p| String::from_utf8(p).ok());
    Ok(pass.map(|p| session::background(owner, &p)))
}

/// Drops the kept password once nothing is waiting on it.
pub async fn forget_if_idle(db: &PgPool, owner: &str) -> AppResult<()> {
    sqlx::query(
        "DELETE FROM stored_credentials c WHERE owner = $1
           AND NOT EXISTS (SELECT 1 FROM scheduled_sends WHERE owner = $1 AND error IS NULL)
           AND NOT EXISTS (SELECT 1 FROM snoozes WHERE owner = $1)",
    )
    .bind(owner)
    .execute(db)
    .await?;
    Ok(())
}

#[derive(Serialize, Deserialize, Clone)]
pub struct Ref {
    pub folder: String,
    pub uid: u32,
}

impl From<&MessageRef> for Ref {
    fn from(r: &MessageRef) -> Self {
        Self {
            folder: r.folder.clone(),
            uid: r.uid,
        }
    }
}

pub struct NewSend<'a> {
    pub send_at: chrono::DateTime<chrono::Utc>,
    pub subject: &'a str,
    pub recipients: Vec<crate::types::Address>,
    pub envelope_to: Vec<String>,
    pub wire: Vec<u8>,
    pub stored: &'a [u8],
    pub reply_of: Option<Ref>,
    pub forward_of: Option<Ref>,
    /// None: the Sent folder; Some(""): keep no copy; Some(folder): there.
    pub save_to: Option<String>,
}

pub async fn add_send(st: &AppState, auth: &Auth, s: NewSend<'_>) -> AppResult<i64> {
    remember(st, auth).await?;
    let (id,): (i64,) = sqlx::query_as(
        "INSERT INTO scheduled_sends
           (owner, send_at, subject, recipients, envelope_to, wire, stored, reply_of, forward_of,
            save_to)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10) RETURNING id",
    )
    .bind(&auth.email)
    .bind(s.send_at)
    .bind(s.subject)
    .bind(Json(&s.recipients))
    .bind(&s.envelope_to)
    .bind(&s.wire)
    .bind(s.stored)
    .bind(s.reply_of.map(Json))
    .bind(s.forward_of.map(Json))
    .bind(s.save_to)
    .fetch_one(&st.db)
    .await?;
    Ok(id)
}

/// Starts the worker. Single replica: rows are claimed by moving `next_try` forward, so a
/// restart in the middle of a send never sends twice within the retry window.
pub fn spawn(st: AppState) {
    if st.config.schedule_key.is_none() {
        return;
    }
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(TICK);
        loop {
            tick.tick().await;
            run_due(&st).await;
        }
    });
}

/// Does everything that is due now (also called right away for "Send now").
pub async fn run_due(st: &AppState) {
    if let Err(e) = due_sends(st).await {
        tracing::warn!(error = %e, "scheduled sends");
    }
    if let Err(e) = due_snoozes(st).await {
        tracing::warn!(error = %e, "snoozes");
    }
}

type SendRow = (
    i64,
    String,
    Vec<String>,
    Vec<u8>,
    Vec<u8>,
    Option<Json<Ref>>,
    Option<Json<Ref>>,
    i32,
    Option<String>,
);

async fn due_sends(st: &AppState) -> AppResult<()> {
    // Claim: the next attempt is pushed 10 minutes out before anything is sent.
    let rows: Vec<SendRow> = sqlx::query_as(
        "UPDATE scheduled_sends SET attempts = attempts + 1,
                next_try = now() + interval '10 minutes'
         WHERE id IN (SELECT id FROM scheduled_sends
                      WHERE error IS NULL AND send_at <= now()
                        AND (next_try IS NULL OR next_try <= now())
                      ORDER BY send_at LIMIT 20 FOR UPDATE SKIP LOCKED)
         RETURNING id, owner, envelope_to, wire, stored, reply_of, forward_of, attempts, save_to",
    )
    .fetch_all(&st.db)
    .await?;
    for (id, owner, to, wire, stored, reply_of, forward_of, attempts, save_to) in rows {
        let fail = |msg: String| async move {
            sqlx::query("UPDATE scheduled_sends SET error = $2 WHERE id = $1")
                .bind(id)
                .bind(msg)
                .execute(&st.db)
                .await
        };
        let Some(auth) = recall(st, &owner).await? else {
            fail("couldn't sign in to send it; open it and send again".into()).await?;
            continue;
        };
        match crate::compose::send_raw(
            st.pool.config(),
            &auth.email,
            &auth.password,
            Some(&auth.email),
            &to,
            &wire,
        )
        .await
        {
            Ok(()) => {
                sqlx::query("DELETE FROM scheduled_sends WHERE id = $1")
                    .bind(id)
                    .execute(&st.db)
                    .await?;
                if let Err(e) = file_sent(
                    st,
                    &auth,
                    &stored,
                    reply_of.map(|j| j.0),
                    forward_of.map(|j| j.0),
                    save_to.as_deref(),
                )
                .await
                {
                    tracing::warn!(error = %e, "scheduled send: filing in Sent");
                }
            }
            // Rejected (bad password, refused recipient): retrying won't help.
            Err(AppError::BadRequest(m)) => fail(m).await.map(|_| ())?,
            Err(e) if attempts >= MAX_ATTEMPTS => {
                fail(format!("gave up after {attempts} tries: {e}")).await?;
            }
            Err(e) => tracing::warn!(error = %e, id, "scheduled send will retry"),
        }
        forget_if_idle(&st.db, &owner).await?;
    }
    Ok(())
}

/// Sent copy and reply/forward marks, as an immediate send does.
async fn file_sent(
    st: &AppState,
    auth: &Auth,
    stored: &[u8],
    reply_of: Option<Ref>,
    forward_of: Option<Ref>,
    save_to: Option<&str>,
) -> AppResult<()> {
    let mut c = st.pool.get(auth).await?;
    let sp = ops::specials(c.s()).await?;
    if let Some(folder) = crate::compose::sent_copy_folder(save_to, sp.sent.as_deref()) {
        ops::append(c.s(), &folder, "(\\Seen)", stored).await?;
    }
    for (r, flag) in [(reply_of, "\\Answered"), (forward_of, "$Forwarded")] {
        if let Some(r) = r
            && ops::select(c.s(), &r.folder).await.is_ok()
        {
            ops::set_flag(c.s(), &[r.uid], flag, true).await?;
        }
    }
    c.release();
    Ok(())
}

type SnoozeRow = (
    i64,
    String,
    String,
    i64,
    Option<i64>,
    Option<String>,
    String,
    i32,
);

async fn due_snoozes(st: &AppState) -> AppResult<()> {
    let rows: Vec<SnoozeRow> = sqlx::query_as(
        "UPDATE snoozes SET attempts = attempts + 1
         WHERE id IN (SELECT id FROM snoozes WHERE until <= now()
                      ORDER BY until LIMIT 50 FOR UPDATE SKIP LOCKED)
         RETURNING id, owner, folder, uid, uid_validity, message_id, return_to, attempts",
    )
    .fetch_all(&st.db)
    .await?;
    for (id, owner, folder, uid, validity, message_id, back, attempts) in rows {
        let done = || async move {
            sqlx::query("DELETE FROM snoozes WHERE id = $1")
                .bind(id)
                .execute(&st.db)
                .await
        };
        let Some(auth) = recall(st, &owner).await? else {
            done().await?;
            continue;
        };
        match wake(
            st,
            &auth,
            &folder,
            uid as u32,
            validity,
            message_id.as_deref(),
            &back,
        )
        .await
        {
            Ok(()) => {
                done().await?;
            }
            Err(e) if attempts >= 30 => {
                tracing::warn!(error = %e, id, "snooze given up");
                done().await?;
            }
            Err(e) => tracing::warn!(error = %e, id, "snooze will retry"),
        }
        forget_if_idle(&st.db, &owner).await?;
    }
    Ok(())
}

/// Finds a snoozed message (by UID while UIDVALIDITY holds, else by Message-ID) and moves it
/// back, unread. Gone already (the user moved it): nothing to do.
async fn wake(
    st: &AppState,
    auth: &Auth,
    folder: &str,
    uid: u32,
    validity: Option<i64>,
    message_id: Option<&str>,
    back: &str,
) -> AppResult<()> {
    let mut c = st.pool.get(auth).await?;
    let mb = match ops::select(c.s(), folder).await {
        Ok(mb) => mb,
        Err(AppError::NotFound) => {
            c.release();
            return Ok(());
        }
        Err(e) => return Err(e),
    };
    let found = if validity.is_some() && validity == mb.uid_validity.map(i64::from) {
        ops::flags(c.s(), uid).await.ok().map(|_| uid)
    } else {
        match message_id {
            Some(m) => {
                ops::find_by_message_id(c.s(), &format!("<{}>", m.trim_matches(['<', '>']))).await?
            }
            None => None,
        }
    };
    if let Some(uid) = found {
        ops::set_flag(c.s(), &[uid], "\\Seen", false).await?;
        let back = match ops::select(c.s(), back).await {
            Ok(_) => back,
            Err(_) => "INBOX",
        };
        ops::select(c.s(), folder).await?;
        ops::move_to(c.s(), &[uid], back).await?;
    }
    c.release();
    Ok(())
}

/// The Snoozed folder, created on first use.
pub async fn snoozed_folder(s: &mut crate::imap::Session) -> AppResult<String> {
    let folders = ops::folders(s).await?;
    if let Some(f) = folders.iter().find(|f| {
        f.path.eq_ignore_ascii_case(SNOOZED)
            || f.delimiter
                .as_deref()
                .is_some_and(|d| f.path.eq_ignore_ascii_case(&format!("INBOX{d}{SNOOZED}")))
    }) {
        return Ok(f.path.clone());
    }
    match ops::create_folder(s, SNOOZED).await {
        Ok(()) => Ok(SNOOZED.to_owned()),
        Err(AppError::Mail(_)) => {
            let d = ops::delimiter(s).await?.unwrap_or_else(|| ".".into());
            let path = format!("INBOX{d}{SNOOZED}");
            ops::create_folder(s, &path).await?;
            Ok(path)
        }
        Err(e) => Err(e),
    }
}
