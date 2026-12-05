use axum::{
    Json,
    extract::{Path, Query, State},
    http::StatusCode,
};
use serde::Deserialize;

use crate::{
    AppState,
    error::AppResult,
    session::Auth,
    settings,
    types::{
        Contact, ContactGroup, ContactGroupInput, ContactInput, GroupMembersRequest, Identity,
        IdentityInput, Prefs, Response, ResponseInput, Suggestion, Template, TemplateInput,
    },
};

pub async fn get_prefs(State(st): State<AppState>, auth: Auth) -> AppResult<Json<Prefs>> {
    Ok(Json(settings::prefs(&st.db, &auth.email).await?))
}

pub async fn set_prefs(
    State(st): State<AppState>,
    auth: Auth,
    Json(p): Json<Prefs>,
) -> AppResult<Json<Prefs>> {
    let saved = settings::save_prefs(&st.db, &auth.email, &p).await?;
    crate::session::set_idle_limit(&st.db, &auth.email, saved.auto_logout_minutes).await?;
    Ok(Json(saved))
}

pub async fn identities(State(st): State<AppState>, auth: Auth) -> AppResult<Json<Vec<Identity>>> {
    Ok(Json(settings::identities(&st.db, &auth.email).await?))
}

pub async fn save_identity(
    State(st): State<AppState>,
    auth: Auth,
    Json(i): Json<IdentityInput>,
) -> AppResult<Json<Vec<Identity>>> {
    Ok(Json(
        settings::save_identity(&st.db, &auth.email, &i).await?,
    ))
}

pub async fn delete_identity(
    State(st): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
) -> AppResult<Json<Vec<Identity>>> {
    Ok(Json(
        settings::delete_identity(&st.db, &auth.email, id).await?,
    ))
}

#[derive(Deserialize)]
pub struct ContactQuery {
    q: Option<String>,
}

pub async fn contacts(
    State(st): State<AppState>,
    auth: Auth,
    Query(q): Query<ContactQuery>,
) -> AppResult<Json<Vec<Contact>>> {
    Ok(Json(
        settings::contacts(&st.db, &auth.email, q.q.as_deref()).await?,
    ))
}

pub async fn save_contact(
    State(st): State<AppState>,
    auth: Auth,
    Json(c): Json<ContactInput>,
) -> AppResult<Json<Contact>> {
    Ok(Json(settings::save_contact(&st.db, &auth.email, &c).await?))
}

pub async fn delete_contact(
    State(st): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
) -> AppResult<StatusCode> {
    settings::delete_contact(&st.db, &auth.email, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
pub struct RecipientQuery {
    q: String,
}

pub async fn recipients(
    State(st): State<AppState>,
    auth: Auth,
    Query(q): Query<RecipientQuery>,
) -> AppResult<Json<Vec<Suggestion>>> {
    Ok(Json(settings::recipients(&st.db, &auth.email, &q.q).await?))
}

pub async fn groups(State(st): State<AppState>, auth: Auth) -> AppResult<Json<Vec<ContactGroup>>> {
    Ok(Json(settings::groups(&st.db, &auth.email).await?))
}

pub async fn save_group(
    State(st): State<AppState>,
    auth: Auth,
    Json(g): Json<ContactGroupInput>,
) -> AppResult<Json<ContactGroup>> {
    Ok(Json(settings::save_group(&st.db, &auth.email, &g).await?))
}

pub async fn delete_group(
    State(st): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
) -> AppResult<StatusCode> {
    settings::delete_group(&st.db, &auth.email, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn group_members(
    State(st): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
    Json(r): Json<GroupMembersRequest>,
) -> AppResult<Json<ContactGroup>> {
    Ok(Json(
        settings::group_members(&st.db, &auth.email, id, &r.contacts, r.add).await?,
    ))
}

pub async fn responses(State(st): State<AppState>, auth: Auth) -> AppResult<Json<Vec<Response>>> {
    Ok(Json(settings::responses(&st.db, &auth.email).await?))
}

pub async fn save_response(
    State(st): State<AppState>,
    auth: Auth,
    Json(r): Json<ResponseInput>,
) -> AppResult<Json<Vec<Response>>> {
    Ok(Json(
        settings::save_response(&st.db, &auth.email, &r).await?,
    ))
}

pub async fn delete_response(
    State(st): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
) -> AppResult<Json<Vec<Response>>> {
    Ok(Json(
        settings::delete_response(&st.db, &auth.email, id).await?,
    ))
}

pub async fn templates(State(st): State<AppState>, auth: Auth) -> AppResult<Json<Vec<Template>>> {
    Ok(Json(settings::templates(&st.db, &auth.email).await?))
}

pub async fn save_template(
    State(st): State<AppState>,
    auth: Auth,
    Json(t): Json<TemplateInput>,
) -> AppResult<Json<Vec<Template>>> {
    Ok(Json(
        settings::save_template(&st.db, &auth.email, &t).await?,
    ))
}

pub async fn delete_template(
    State(st): State<AppState>,
    auth: Auth,
    Path(id): Path<i64>,
) -> AppResult<Json<Vec<Template>>> {
    Ok(Json(
        settings::delete_template(&st.db, &auth.email, id).await?,
    ))
}
