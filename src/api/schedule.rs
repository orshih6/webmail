use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use chrono::{DateTime, Utc};

use crate::{
    AppState,
    error::{AppError, AppResult},
    imap::ops,
    schedule::{self, forget_if_idle},
    session::Auth,
    types::{
        Address, DraftSaved, MessageRef, MoveResult, Scheduled, SnoozeRequest, Snoozed, Special,
        UidsRequest,
    },
};

/// A time for send later / snooze: at least half a minute and at most a year away.
pub fn future(t: &str) -> AppResult<DateTime<Utc>> {
    let t = DateTime::parse_from_rfc3339(t)
        .map_err(|_| AppError::BadRequest("invalid time".into()))?
        .with_timezone(&Utc);
    let now = Utc::now();
    if t < now + chrono::Duration::seconds(30) {
        return Err(AppError::BadRequest("pick a time in the future".into()));
    }
    if t > now + chrono::Duration::days(366) {
        return Err(AppError::BadRequest("pick a time within a year".into()));
    }
    Ok(t)
}

type ScheduledRow = (
    i64,
    DateTime<Utc>,
    String,
    sqlx::types::Json<Vec<Address>>,
    Option<String>,
);

fn scheduled(r: ScheduledRow) -> Scheduled {
    Scheduled {
        id: r.0,
        send_at: r.1.to_rfc3339(),
        subject: r.2,
        to: r.3.0,
        error: r.4,
    }
}

pub async fn list(State(st): State<AppState>, auth: Auth) -> AppResult<Json<Vec<Scheduled>>> {
    let rows: Vec<ScheduledRow> = sqlx::query_as(
        "SELECT id, send_at, subject, recipients, error FROM scheduled_sends
         WHERE owner = $1 ORDER BY send_at",
    )
    .bind(&auth.email)
    .fetch_all(&st.db)
    .await?;
    Ok(Json(rows.into_iter().map(scheduled).collect()))
}

pub async fn get_one(st: &AppState, auth: &Auth, id: i64) -> AppResult<Scheduled> {
    let row: Option<ScheduledRow> = sqlx::query_as(
        "SELECT id, send_at, subject, recipients, error FROM scheduled_sends
         WHERE id = $1 AND owner = $2",
    )
    .bind(id)
    .bind(&auth.email)
    .fetch_optional(&st.db)
    .await?;
    row.map(scheduled).ok_or(AppError::NotFound)
}

/// Not sending after all: the message goes back to Drafts, to edit or send from there.
pub async fn cancel(
    State(st): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
) -> AppResult<Json<DraftSaved>> {
    let row: Option<(Vec<u8>,)> =
        sqlx::query_as("SELECT stored FROM scheduled_sends WHERE id = $1 AND owner = $2")
            .bind(id)
            .bind(&auth.email)
            .fetch_optional(&st.db)
            .await?;
    let (stored,) = row.ok_or(AppError::NotFound)?;
    let mut c = st.pool.get(&auth).await?;
    let sp = ops::specials(c.s()).await?;
    let drafts = sp.require(Special::Drafts)?.to_owned();
    ops::append(c.s(), &drafts, "(\\Seen \\Draft)", &stored).await?;
    ops::select(c.s(), &drafts).await?;
    let mid = mail_parser::MessageParser::new()
        .parse_headers(&stored)
        .and_then(|m| m.message_id().map(str::to_owned));
    let uid = match mid {
        Some(m) => ops::find_by_message_id(c.s(), &format!("<{m}>")).await?,
        None => None,
    };
    c.release();
    // Only now that the draft is safe.
    sqlx::query("DELETE FROM scheduled_sends WHERE id = $1 AND owner = $2")
        .bind(id)
        .bind(&auth.email)
        .execute(&st.db)
        .await?;
    forget_if_idle(&st.db, &auth.email).await?;
    Ok(Json(DraftSaved {
        draft: uid.map(|uid| MessageRef {
            folder: drafts,
            uid,
        }),
    }))
}

/// Send it now (also "try again" after a failure).
pub async fn send_now(
    State(st): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
) -> AppResult<StatusCode> {
    schedule::remember(&st, &auth).await?;
    let r = sqlx::query(
        "UPDATE scheduled_sends SET send_at = now(), error = NULL, attempts = 0, next_try = NULL
         WHERE id = $1 AND owner = $2",
    )
    .bind(id)
    .bind(&auth.email)
    .execute(&st.db)
    .await?;
    if r.rows_affected() == 0 {
        return Err(AppError::NotFound);
    }
    let st2 = st.clone();
    tokio::spawn(async move { schedule::run_due(&st2).await });
    Ok(StatusCode::NO_CONTENT)
}

pub async fn snooze(
    State(st): State<AppState>,
    auth: Auth,
    Json(r): Json<SnoozeRequest>,
) -> AppResult<Json<MoveResult>> {
    let until = future(&r.until)?;
    schedule::remember(&st, &auth).await?;
    let mut c = st.pool.get(&auth).await?;
    let to = schedule::snoozed_folder(c.s()).await?;
    if to == r.folder {
        return Err(AppError::BadRequest("already snoozed".into()));
    }
    ops::select(c.s(), &r.folder).await?;
    let ids = ops::summaries(c.s(), &r.uids).await?;
    let moved = ops::move_tracked(c.s(), &r.uids, &to).await?;
    let mb = ops::select(c.s(), &to).await?;
    c.release();
    for m in &ids {
        let dst = moved.iter().find(|(src, _)| *src == m.uid).map(|p| p.1);
        sqlx::query(
            "INSERT INTO snoozes (owner, folder, uid, uid_validity, message_id, return_to, until)
             VALUES ($1, $2, $3, $4, $5, $6, $7)",
        )
        .bind(&auth.email)
        .bind(&to)
        .bind(i64::from(dst.unwrap_or(0)))
        .bind(dst.and(mb.uid_validity).map(i64::from))
        .bind(&m.message_id)
        .bind(&r.folder)
        .bind(until)
        .execute(&st.db)
        .await?;
    }
    Ok(Json(MoveResult {
        to: Some(to),
        uids: moved.into_iter().map(|(_, d)| d).collect(),
    }))
}

/// Back to where they came from now, keeping their read state.
pub async fn unsnooze(
    State(st): State<AppState>,
    auth: Auth,
    Json(r): Json<UidsRequest>,
) -> AppResult<Json<MoveResult>> {
    let uids: Vec<i64> = r.uids.iter().map(|u| i64::from(*u)).collect();
    let rows: Vec<(i64, String)> = sqlx::query_as(
        "DELETE FROM snoozes WHERE owner = $1 AND folder = $2 AND uid = ANY($3)
         RETURNING uid, return_to",
    )
    .bind(&auth.email)
    .bind(&r.folder)
    .bind(&uids)
    .fetch_all(&st.db)
    .await?;
    let back = |uid: u32| {
        rows.iter()
            .find(|(u, _)| *u == i64::from(uid))
            .map_or("INBOX", |(_, b)| b.as_str())
            .to_owned()
    };
    let mut c = st.pool.get(&auth).await?;
    let mut out = MoveResult {
        to: None,
        uids: vec![],
    };
    let mut groups: Vec<(String, Vec<u32>)> = vec![];
    for &u in &r.uids {
        let b = back(u);
        match groups.iter_mut().find(|g| g.0 == b) {
            Some(g) => g.1.push(u),
            None => groups.push((b, vec![u])),
        }
    }
    for (to, uids) in groups {
        ops::select(c.s(), &r.folder).await?;
        let moved = ops::move_tracked(c.s(), &uids, &to).await?;
        out.uids.extend(moved.into_iter().map(|(_, d)| d));
        out.to = Some(to);
    }
    c.release();
    forget_if_idle(&st.db, &auth.email).await?;
    Ok(Json(out))
}

pub async fn snoozed(State(st): State<AppState>, auth: Auth) -> AppResult<Json<Vec<Snoozed>>> {
    let rows: Vec<(String, i64, DateTime<Utc>)> = sqlx::query_as(
        "SELECT folder, uid, until FROM snoozes WHERE owner = $1 AND uid > 0 ORDER BY until",
    )
    .bind(&auth.email)
    .fetch_all(&st.db)
    .await?;
    Ok(Json(
        rows.into_iter()
            .map(|(folder, uid, until)| Snoozed {
                folder,
                uid: uid as u32,
                until: until.to_rfc3339(),
            })
            .collect(),
    ))
}
