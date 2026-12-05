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
