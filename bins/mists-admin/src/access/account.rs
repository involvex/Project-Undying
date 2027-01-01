// SPDX-License-Identifier: AGPL-3.0-or-later
//! Player self-service on the admin site: a game account logs in with its password and, when
//! it has one, its authenticator, then reads its authenticator state and turns the
//! authenticator off. Staff ranks are not required. Ban, rank and locked export stay on the
//! staff and GM pages.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use axum::Router;
use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Json, Response};
use axum::routing::{get, post};
use nw_common::time::unix_ms;
use nw_login::keys::{new_random_token, token_hash};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::access::api::{LoginRequest, MS_PER_SECOND, server_error, session_cookie_named};
use crate::access::session::SESSION_TTL_MS;
use crate::access::store::Store;
use crate::access::{Access, session_token_named};
use crate::server::AppState;

/// The player account page.
pub const ACCOUNT_PAGE_ROUTE: &str = "/account";
/// `POST`: player login.
pub const ACCOUNT_LOGIN_ROUTE: &str = "/api/account/login";
/// `POST`: player logout.
pub const ACCOUNT_LOGOUT_ROUTE: &str = "/api/account/logout";
/// `GET`: the logged-in player.
pub const ACCOUNT_ME_ROUTE: &str = "/api/account/me";
/// `POST`: turn the player's own authenticator off.
pub const ACCOUNT_TOTP_OFF_ROUTE: &str = "/api/account/totp/off";
/// Cookie of a player self-service session.
pub const PLAYER_COOKIE: &str = "mists_player";

/// One live player session.
#[derive(Debug, Clone)]
struct PlayerSession {
    account: Uuid,
    username: String,
    expires_ms: u64,
}

/// Player sessions of this process.
#[derive(Debug, Default)]
pub struct PlayerSessions {
    open: HashMap<[u8; 32], PlayerSession>,
}

impl PlayerSessions {
    fn lock(sessions: &Mutex<Self>) -> MutexGuard<'_, Self> {
        sessions.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The player self-service routes.
pub fn account_routes() -> Router<AppState> {
    Router::new()
        .route(ACCOUNT_LOGIN_ROUTE, post(login))
        .route(ACCOUNT_LOGOUT_ROUTE, post(logout))
        .route(ACCOUNT_ME_ROUTE, get(me))
        .route(ACCOUNT_TOTP_OFF_ROUTE, post(totp_off))
}

/// Who the player page shows.
#[derive(Debug, Serialize)]
struct PlayerView {
    username: String,
    totp: bool,
}

#[derive(Debug, Deserialize)]
struct TotpOffRequest {
    totp_code: String,
}

async fn login(State(state): State<AppState>, Json(form): Json<LoginRequest>) -> Response {
    let access = &state.access;
    let (Some(store), Some(hasher)) = (access.store(), access.hasher()) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let username = form.username.trim().to_lowercase();
    let now_ms = unix_ms();
    if access.sessions().locked(&username, now_ms) {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            "locked for a while: too many failed logins",
        )
            .into_response();
    }
    let record = match store.login(&username).await {
        Ok(record) => record,
        Err(error) => return server_error(&error),
    };
    let stored = record.as_ref().map(|record| record.password_hash.clone());
    let good = match hasher.verify(form.password, stored).await {
        Ok(good) => good,
        Err(error) => return server_error(&error),
    };
    let Some(record) = record.filter(|_| good) else {
        access.sessions().failed(&username, now_ms);
        return (StatusCode::UNAUTHORIZED, "wrong name or password").into_response();
    };
    access.sessions().succeeded(&username);
    if record.banned {
        return (StatusCode::FORBIDDEN, "the account is banned").into_response();
    }
    if let Err(response) =
        crate::access::api::check_login_totp(access, store, record.account, &form.totp_code).await
    {
        return response;
    }
    let Ok(token) = new_random_token() else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    open_player(
        access,
        token_hash(&token),
        record.account,
        username.clone(),
        now_ms,
    )
    .await;
    let totp = totp_on(store, record.account).await;
    let mut response = Json(PlayerView { username, totp }).into_response();
    if let Ok(cookie) = HeaderValue::from_str(&session_cookie_named(
        PLAYER_COOKIE,
        &token,
        SESSION_TTL_MS / MS_PER_SECOND,
    )) {
        response.headers_mut().insert(header::SET_COOKIE, cookie);
    }
    response
}

async fn logout(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Some(token) = session_token_named(&headers, PLAYER_COOKIE) {
        close_player(&state.access, &token_hash(&token)).await;
    }
    let mut response = StatusCode::NO_CONTENT.into_response();
    if let Ok(cookie) = HeaderValue::from_str(&session_cookie_named(PLAYER_COOKIE, "", 0)) {
        response.headers_mut().insert(header::SET_COOKIE, cookie);
    }
    response
}

async fn me(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let Some(session) = player_of(&state.access, &headers).await else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let Some(store) = state.access.store() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let totp = totp_on(store, session.account).await;
    Json(PlayerView {
        username: session.username,
        totp,
    })
    .into_response()
}

async fn totp_off(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(form): Json<TotpOffRequest>,
) -> Response {
    let Some(session) = player_of(&state.access, &headers).await else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let Some(store) = state.access.store() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if let Err(response) =
        crate::access::api::check_login_totp(&state.access, store, session.account, &form.totp_code)
            .await
    {
        return response;
    }
    let Some(pool) = store.postgres() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    match nw_db::clear_totp(pool, session.account).await {
        Ok(_) => StatusCode::NO_CONTENT.into_response(),
        Err(error) => server_error(&error),
    }
}

async fn open_player(
    access: &Access,
    hash: [u8; 32],
    account: Uuid,
    username: String,
    now_ms: u64,
) {
    {
        let mut sessions = PlayerSessions::lock(&access.player_sessions);
        sessions
            .open
            .retain(|_, session| session.expires_ms > now_ms);
        sessions.open.insert(
            hash,
            PlayerSession {
                account,
                username: username.clone(),
                expires_ms: now_ms.saturating_add(SESSION_TTL_MS),
            },
        );
    }
    if let Some(Store::Postgres(pool)) = access.store() {
        let expires = i64::try_from(now_ms.saturating_add(SESSION_TTL_MS)).unwrap_or(i64::MAX);
        if let Err(error) =
            nw_db::open_player_session(pool, &hash, account, &username, expires).await
        {
            tracing::warn!(%error, "player session not stored");
        }
    }
}

async fn close_player(access: &Access, hash: &[u8; 32]) {
    PlayerSessions::lock(&access.player_sessions)
        .open
        .remove(hash);
    if let Some(Store::Postgres(pool)) = access.store()
        && let Err(error) = nw_db::close_player_session(pool, hash).await
    {
        tracing::warn!(%error, "player session not deleted");
    }
}

async fn player_of(access: &Access, headers: &HeaderMap) -> Option<PlayerSession> {
    let token = session_token_named(headers, PLAYER_COOKIE)?;
    let hash = token_hash(&token);
    let now = unix_ms();
    if let Some(session) = PlayerSessions::lock(&access.player_sessions)
        .open
        .get(&hash)
        .filter(|session| session.expires_ms > now)
        .cloned()
    {
        return Some(session);
    }
    let pool = access.store()?.postgres()?;
    let row = nw_db::player_session(pool, &hash).await.ok().flatten()?;
    let session = PlayerSession {
        account: row.account,
        username: row.username,
        expires_ms: now.saturating_add(SESSION_TTL_MS),
    };
    PlayerSessions::lock(&access.player_sessions)
        .open
        .insert(hash, session.clone());
    Some(session)
}

async fn totp_on(store: &Store, account: Uuid) -> bool {
    let Some(pool) = store.postgres() else {
        return false;
    };
    nw_db::account_totp(pool, account)
        .await
        .ok()
        .flatten()
        .is_some_and(|totp| totp.confirmed)
}
