use axum::{Json, extract::State};

use crate::{
    AppState,
    error::{AppError, AppResult},
    session::Auth,
    types::Filters,
};

fn sieve(st: &AppState) -> AppResult<&crate::sieve::Sieve> {
    st.sieve.as_deref().ok_or(AppError::NotFound)
}

pub async fn get(State(st): State<AppState>, auth: Auth) -> AppResult<Json<Filters>> {
    Ok(Json(sieve(&st)?.load(&auth.email, &auth.password).await?))
}

pub async fn save(
    State(st): State<AppState>,
    auth: Auth,
    Json(f): Json<Filters>,
) -> AppResult<Json<Filters>> {
    Ok(Json(
        sieve(&st)?.save(&auth.email, &auth.password, f).await?,
    ))
}

/// The filter that holds blocked senders (one "From is" rule each → Junk).
pub const BLOCKED: &str = "Blocked senders";
/// The filter that holds muted conversations (one rule per thread → Archive).
pub const MUTED: &str = "Muted conversations";

#[derive(serde::Deserialize)]
pub struct ListEdit {
    /// An address (block) or a conversation's root Message-ID (mute).
    value: String,
    add: bool,
}

/// Adds or removes one rule of a list-like filter, creating it (first, so it runs before
/// other filters) or deleting it when empty.
async fn edit_list(
    st: &AppState,
    auth: &Auth,
    name: &str,
    rule: crate::types::FilterRule,
    actions: Vec<crate::types::FilterAction>,
    add: bool,
) -> AppResult<Filters> {
    use crate::types::{Filter, FilterMatch};
    let sieve = sieve(st)?;
    let mut f = sieve.load(&auth.email, &auth.password).await?;
    let same = |r: &crate::types::FilterRule| {
        r.field == rule.field && r.value.eq_ignore_ascii_case(&rule.value)
    };
    match (
        f.filters
            .iter()
            .position(|x| x.name == name && x.raw.is_none()),
        add,
    ) {
        (Some(i), true) => {
            let x = &mut f.filters[i];
            if !x.rules.iter().any(same) {
                x.rules.push(rule);
            }
            x.enabled = true;
            x.matching = FilterMatch::Any;
            if x.rules.len() > 200 {
                return Err(AppError::BadRequest("that list is full (200)".into()));
            }
        }
        (None, true) => f.filters.insert(
            0,
            Filter {
                name: name.to_owned(),
                enabled: true,
                matching: FilterMatch::Any,
                rules: vec![rule],
                actions,
                raw: None,
            },
        ),
        (Some(i), false) => {
            f.filters[i].rules.retain(|r| !same(r));
            if f.filters[i].rules.is_empty() {
                f.filters.remove(i);
            }
        }
        (None, false) => return Ok(f),
    }
    sieve.save(&auth.email, &auth.password, f).await
}

/// Block (or unblock) a sender: their mail goes to Junk on arrival, from now on.
pub async fn block(
    State(st): State<AppState>,
    auth: Auth,
    Json(r): Json<ListEdit>,
) -> AppResult<Json<Filters>> {
    use crate::types::{FilterAction, FilterRule, RuleField, RuleOp};
    use std::str::FromStr;
    let email = r.value.trim().to_ascii_lowercase();
    lettre::Address::from_str(&email)
        .map_err(|_| AppError::BadRequest("not an email address".into()))?;
    if email == auth.email.to_ascii_lowercase() {
        return Err(AppError::BadRequest("you can't block yourself".into()));
    }
    let junk = {
        let mut c = st.pool.get(&auth).await?;
        let sp = crate::imap::ops::specials(c.s()).await?;
        c.release();
        sp.junk
    };
    let actions = match junk {
        Some(j) => vec![FilterAction::Move { folder: j }, FilterAction::Stop],
        None => vec![FilterAction::Discard, FilterAction::Stop],
    };
    let rule = FilterRule {
        field: RuleField::From,
        op: RuleOp::Is,
        value: email,
    };
    Ok(Json(
        edit_list(&st, &auth, BLOCKED, rule, actions, r.add).await?,
    ))
}

/// Mute (or unmute) a conversation: later replies skip the Inbox and go to Archive.
pub async fn mute(
    State(st): State<AppState>,
    auth: Auth,
    Json(r): Json<ListEdit>,
) -> AppResult<Json<Filters>> {
    use crate::types::{FilterAction, FilterRule, RuleField, RuleOp};
    let id = r
        .value
        .trim()
        .trim_start_matches('<')
        .trim_end_matches('>')
        .to_owned();
    if id.is_empty()
        || id.len() > 500
        || id.contains(|c: char| c.is_whitespace() || c == '<' || c == '>')
    {
        return Err(AppError::BadRequest(
            "that conversation can't be muted".into(),
        ));
    }
    let archive = {
        let mut c = st.pool.get(&auth).await?;
        let a = crate::imap::ops::archive_folder(c.s()).await?;
        c.release();
        a
    };
    let rule = FilterRule {
        field: RuleField::Thread,
        op: RuleOp::Contains,
        value: format!("<{id}>"),
    };
    let actions = vec![FilterAction::Move { folder: archive }, FilterAction::Stop];
    Ok(Json(
        edit_list(&st, &auth, MUTED, rule, actions, r.add).await?,
    ))
}
