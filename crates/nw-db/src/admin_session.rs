// SPDX-License-Identifier: AGPL-3.0-or-later
//! Durable admin-site sessions (global migration 0020). The cookie token itself is never stored.

use sqlx::PgPool;
use uuid::Uuid;

use crate::admin::AdminRank;
use crate::error::DbError;

/// One live admin session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdminSession {
    /// The account.
    pub account: Uuid,
    /// The login name at the time of login.
    pub username: String,
    /// The rank at the time of login.
    pub rank: AdminRank,
}

/// Stores a session until `expires_at_unix_ms`.
///
/// # Errors
///
/// Returns [`DbError::Database`] when the query fails.
pub async fn open_admin_session(
    pool: &PgPool,
    token_hash: &[u8],
    account: Uuid,
    username: &str,
    rank: AdminRank,
    expires_at_unix_ms: i64,
) -> Result<(), DbError> {
    sqlx::query("DELETE FROM admin_session WHERE expires_at <= now()")
        .execute(pool)
        .await?;
    sqlx::query(
        "INSERT INTO admin_session (token_hash, account_id, username, rank, expires_at) \
         VALUES ($1, $2, $3, $4, to_timestamp($5::double precision / 1000.0)) \
         ON CONFLICT (token_hash) DO UPDATE SET expires_at = EXCLUDED.expires_at",
    )
    .bind(token_hash)
    .bind(account)
    .bind(username)
    .bind(rank.name())
    .bind(expires_at_unix_ms)
    .execute(pool)
    .await?;
    Ok(())
}

/// The live session of `token_hash`, if it has not expired.
///
/// # Errors
///
/// Returns [`DbError::Database`] when the query fails.
pub async fn admin_session(
    pool: &PgPool,
    token_hash: &[u8],
) -> Result<Option<AdminSession>, DbError> {
    let row: Option<(Uuid, String, String)> = sqlx::query_as(
        "SELECT account_id, username, rank FROM admin_session \
         WHERE token_hash = $1 AND expires_at > now()",
    )
    .bind(token_hash)
    .fetch_optional(pool)
    .await?;
    Ok(row.and_then(|(account, username, rank)| {
        AdminRank::from_name(&rank).map(|rank| AdminSession {
            account,
            username,
            rank,
        })
    }))
}

/// One live player self-service session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlayerSession {
    /// The account.
    pub account: Uuid,
    /// The login name at the time of login.
    pub username: String,
}

/// Stores a player session until `expires_at_unix_ms`.
///
/// # Errors
///
/// Returns [`DbError::Database`] when the query fails.
pub async fn open_player_session(
    pool: &PgPool,
    token_hash: &[u8],
    account: Uuid,
    username: &str,
    expires_at_unix_ms: i64,
) -> Result<(), DbError> {
    sqlx::query("DELETE FROM player_session WHERE expires_at <= now()")
        .execute(pool)
        .await?;
    sqlx::query(
        "INSERT INTO player_session (token_hash, account_id, username, expires_at) \
         VALUES ($1, $2, $3, to_timestamp($4::double precision / 1000.0)) \
         ON CONFLICT (token_hash) DO UPDATE SET expires_at = EXCLUDED.expires_at",
    )
    .bind(token_hash)
    .bind(account)
    .bind(username)
    .bind(expires_at_unix_ms)
    .execute(pool)
    .await?;
    Ok(())
}

/// The live player session of `token_hash`, if it has not expired.
///
/// # Errors
///
/// Returns [`DbError::Database`] when the query fails.
pub async fn player_session(
    pool: &PgPool,
    token_hash: &[u8],
) -> Result<Option<PlayerSession>, DbError> {
    let row: Option<(Uuid, String)> = sqlx::query_as(
        "SELECT account_id, username FROM player_session \
         WHERE token_hash = $1 AND expires_at > now()",
    )
    .bind(token_hash)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|(account, username)| PlayerSession { account, username }))
}

/// Deletes the player session of `token_hash` and every expired player session.
///
/// # Errors
///
/// Returns [`DbError::Database`] when the query fails.
pub async fn close_player_session(pool: &PgPool, token_hash: &[u8]) -> Result<(), DbError> {
    sqlx::query("DELETE FROM player_session WHERE token_hash = $1 OR expires_at <= now()")
        .bind(token_hash)
        .execute(pool)
        .await?;
    Ok(())
}

/// Deletes the session of `token_hash` and every expired session.
///
/// # Errors
///
/// Returns [`DbError::Database`] when the query fails.
pub async fn close_admin_session(pool: &PgPool, token_hash: &[u8]) -> Result<(), DbError> {
    sqlx::query("DELETE FROM admin_session WHERE token_hash = $1 OR expires_at <= now()")
        .bind(token_hash)
        .execute(pool)
        .await?;
    Ok(())
}
