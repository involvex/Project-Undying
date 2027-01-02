// SPDX-License-Identifier: AGPL-3.0-or-later
//! Embedded `sqlx` migrations. `Migrator::run` takes a PostgreSQL advisory lock, so two copies
//! of `edge-http migrate` never run the same DDL at once (review finding I5).

use sqlx::PgPool;
use sqlx::migrate::Migrator;

use crate::error::DbError;

/// Migrations of the global database.
pub static GLOBAL_MIGRATOR: Migrator = sqlx::migrate!("./migrations/global");

/// Migrations of every world database.
pub static WORLD_MIGRATOR: Migrator = sqlx::migrate!("./migrations/world");

/// Migration version when no migration has run.
const NO_MIGRATION: i64 = 0;

/// Fails unless every migration of `migrator` is applied to `pool`.
pub async fn check_schema(pool: &PgPool, migrator: &Migrator) -> Result<(), DbError> {
    let expected = migrator
        .iter()
        .map(|migration| migration.version)
        .max()
        .unwrap_or(NO_MIGRATION);
    let table_exists: bool =
        sqlx::query_scalar("SELECT to_regclass('_sqlx_migrations') IS NOT NULL")
            .fetch_one(pool)
            .await?;
    let found = if table_exists {
        sqlx::query_scalar::<_, Option<i64>>(
            "SELECT MAX(version) FROM _sqlx_migrations WHERE success",
        )
        .fetch_one(pool)
        .await?
        .unwrap_or(NO_MIGRATION)
    } else {
        NO_MIGRATION
    };
    if found == expected {
        Ok(())
    } else {
        Err(DbError::SchemaNotCurrent { expected, found })
    }
}

#[cfg(all(test, feature = "infra"))]
mod tests {
    use uuid::Uuid;

    use super::*;
    use crate::contact::{Sealed, migrate_global};
    use crate::test_db::with_test_schema;

    /// Global migrations through this version: the older schema basis that
    /// migration 0015 builds on, whose header records it as already applied
    /// on older databases.
    const GLOBAL_OLDER_BASIS: i64 = 14;
    /// World migrations through this version: the older schema basis, whose
    /// last migration adds the gather-node layer column.
    const WORLD_OLDER_BASIS: i64 = 55;
    /// Fixed synthetic ids of the upgrade tests (never a real account).
    const ACCOUNT_ID: Uuid = Uuid::from_u128(0xA001);
    /// Fixed synthetic character id of the upgrade tests.
    const CHARACTER_ID: Uuid = Uuid::from_u128(0xB002);
    /// Fixed synthetic group id; bit 0 of its first byte is set, as older
    /// random ids had it, so migration 0095 must clear that bit.
    const GROUP_ID: Uuid = Uuid::from_bytes([
        0x03, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xAA, 0xBB, 0xCC, 0xDD, 0xEE,
        0xFF,
    ]);
    const DISCORD_ID: &str = "synthetic-discord-id";
    const PLAIN_EMAIL: &str = "Synthetic@Example.invalid";

    /// A test seal: the bytes reversed, and the lower-case text as the key.
    fn test_seal(text: &str) -> Result<Sealed, DbError> {
        Ok(Sealed {
            sealed: text.bytes().rev().collect(),
            key: text.to_lowercase().into_bytes(),
        })
    }

    async fn applied_versions(pool: &PgPool) -> Vec<i64> {
        sqlx::query_scalar("SELECT version FROM _sqlx_migrations WHERE success ORDER BY version")
            .fetch_all(pool)
            .await
            .expect("applied versions")
    }

    #[tokio::test]
    async fn schema_check_fails_before_and_passes_after_migration() {
        let (before, after, again) = with_test_schema(async |pool| {
            let before = check_schema(pool, &GLOBAL_MIGRATOR).await;
            GLOBAL_MIGRATOR.run(pool).await.expect("migrate");
            let after = check_schema(pool, &GLOBAL_MIGRATOR).await;
            GLOBAL_MIGRATOR.run(pool).await.expect("migrate again");
            let again = check_schema(pool, &GLOBAL_MIGRATOR).await;
            (before, after, again)
        })
        .await;
        assert!(matches!(
            before,
            Err(DbError::SchemaNotCurrent {
                found: NO_MIGRATION,
                ..
            })
        ));
        assert!(after.is_ok());
        assert!(again.is_ok());
    }

    #[tokio::test]
    async fn world_schema_is_separate() {
        let result = with_test_schema(async |pool| {
            WORLD_MIGRATOR.run(pool).await.expect("migrate world");
            check_schema(pool, &WORLD_MIGRATOR).await
        })
        .await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn fresh_schemas_apply_every_migration_once_and_rerun_cleanly() {
        let (global_first, global_second) = with_test_schema(async |pool| {
            GLOBAL_MIGRATOR.run(pool).await.expect("migrate global");
            let first = applied_versions(pool).await;
            assert!(check_schema(pool, &GLOBAL_MIGRATOR).await.is_ok());
            GLOBAL_MIGRATOR
                .run(pool)
                .await
                .expect("migrate global again");
            let second = applied_versions(pool).await;
            assert!(check_schema(pool, &GLOBAL_MIGRATOR).await.is_ok());
            (first, second)
        })
        .await;
        let (world_first, world_second) = with_test_schema(async |pool| {
            WORLD_MIGRATOR.run(pool).await.expect("migrate world");
            let first = applied_versions(pool).await;
            assert!(check_schema(pool, &WORLD_MIGRATOR).await.is_ok());
            WORLD_MIGRATOR.run(pool).await.expect("migrate world again");
            let second = applied_versions(pool).await;
            assert!(check_schema(pool, &WORLD_MIGRATOR).await.is_ok());
            (first, second)
        })
        .await;
        let expected = |migrator: &Migrator| {
            migrator
                .iter()
                .map(|migration| migration.version)
                .collect::<Vec<_>>()
        };
        assert_eq!(global_first, expected(&GLOBAL_MIGRATOR));
        assert_eq!(
            global_second, global_first,
            "a second global run applies nothing new"
        );
        assert_eq!(world_first, expected(&WORLD_MIGRATOR));
        assert_eq!(
            world_second, world_first,
            "a second world run applies nothing new"
        );
    }

    #[tokio::test]
    async fn global_upgrade_from_the_older_basis_keeps_synthetic_rows() {
        let email_enc: Vec<u8> = vec![0xE1, 0x01, 0x02];
        let email_hash: Vec<u8> = vec![0xE2, 0x03, 0x04];
        let code_hash: Vec<u8> = vec![0xC1, 0x05, 0x06];
        with_test_schema(async |pool| {
            GLOBAL_MIGRATOR
                .run_to(GLOBAL_OLDER_BASIS, pool)
                .await
                .expect("older global basis");
            let before = check_schema(pool, &GLOBAL_MIGRATOR).await;
            assert!(matches!(
                before,
                Err(DbError::SchemaNotCurrent {
                    found: GLOBAL_OLDER_BASIS,
                    ..
                })
            ));
            sqlx::query(
                "INSERT INTO account (account_id, display_name, email_enc, email_hash) \
                 VALUES ($1, 'Synthetic Player', $2, $3)",
            )
            .bind(ACCOUNT_ID)
            .bind(&email_enc)
            .bind(&email_hash)
            .execute(pool)
            .await
            .expect("synthetic account");
            sqlx::query("INSERT INTO account_earn (account_id, active_ms) VALUES ($1, 1234)")
                .bind(ACCOUNT_ID)
                .execute(pool)
                .await
                .expect("synthetic earn row");
            sqlx::query(
                "INSERT INTO account_recovery_code (account_id, code_hash) VALUES ($1, $2)",
            )
            .bind(ACCOUNT_ID)
            .bind(&code_hash)
            .execute(pool)
            .await
            .expect("synthetic recovery code");
            sqlx::query(
                "INSERT INTO discord_login (discord_user_id, account_id, email, \
                 email_verified) VALUES ($1, $2, $3, true)",
            )
            .bind(DISCORD_ID)
            .bind(ACCOUNT_ID)
            .bind(PLAIN_EMAIL)
            .execute(pool)
            .await
            .expect("synthetic discord login");

            let sealed_now = migrate_global(pool, test_seal).await.expect("upgrade");
            assert_eq!(sealed_now, 1, "the one plain email is sealed");
            assert!(check_schema(pool, &GLOBAL_MIGRATOR).await.is_ok());

            type AccountRow = (String, Option<Vec<u8>>, Option<Vec<u8>>, bool);
            let account: AccountRow = sqlx::query_as(
                "SELECT display_name, email_enc, email_hash, banned FROM account \
                 WHERE account_id = $1",
            )
            .bind(ACCOUNT_ID)
            .fetch_one(pool)
            .await
            .expect("account after upgrade");
            assert_eq!(
                account,
                (
                    "Synthetic Player".to_owned(),
                    Some(email_enc.clone()),
                    Some(email_hash),
                    false
                )
            );
            let active_ms: i64 =
                sqlx::query_scalar("SELECT active_ms FROM account_earn WHERE account_id = $1")
                    .bind(ACCOUNT_ID)
                    .fetch_one(pool)
                    .await
                    .expect("earn row after upgrade");
            assert_eq!(active_ms, 1234);

            let sealed = test_seal(PLAIN_EMAIL).expect("test seal");
            type DiscordRow = (Option<Vec<u8>>, Option<Vec<u8>>, bool, Vec<String>);
            let discord: DiscordRow = sqlx::query_as(
                "SELECT email_sealed, email_key, email_verified, guild_role_ids \
                 FROM discord_login WHERE discord_user_id = $1",
            )
            .bind(DISCORD_ID)
            .fetch_one(pool)
            .await
            .expect("discord login after upgrade");
            assert_eq!(
                discord,
                (Some(sealed.sealed), Some(sealed.key), true, Vec::new())
            );
            let plain_column: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM information_schema.columns \
                 WHERE table_schema = current_schema() AND table_name = 'discord_login' \
                 AND column_name = 'email')",
            )
            .fetch_one(pool)
            .await
            .expect("plain email column");
            assert!(!plain_column, "the plain email column is dropped");

            let new_codes: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM account_recovery_code WHERE account_id = $1",
            )
            .bind(ACCOUNT_ID)
            .fetch_one(pool)
            .await
            .expect("new recovery code table");
            assert_eq!(new_codes, 0, "the new table starts empty");
            let kept_code: Vec<u8> = sqlx::query_scalar(
                "SELECT code_hash FROM account_recovery_code_undying \
                 WHERE account_id = $1",
            )
            .bind(ACCOUNT_ID)
            .fetch_one(pool)
            .await
            .expect("renamed recovery code table keeps the old row");
            assert_eq!(kept_code, code_hash);

            for table in ["login_ban", "account_totp"] {
                let exists: bool = sqlx::query_scalar(
                    "SELECT EXISTS (SELECT 1 FROM information_schema.tables \
                     WHERE table_schema = current_schema() AND table_name = $1)",
                )
                .bind(table)
                .fetch_one(pool)
                .await
                .expect("table after upgrade");
                assert!(exists, "{table} is created by the upgrade");
            }

            let sealed_again = migrate_global(pool, test_seal)
                .await
                .expect("upgrade again");
            assert_eq!(sealed_again, 0, "a second upgrade has nothing to seal");
            assert!(check_schema(pool, &GLOBAL_MIGRATOR).await.is_ok());
        })
        .await;
    }

    #[tokio::test]
    async fn world_upgrade_from_the_older_basis_keeps_synthetic_rows() {
        let gde_ref: Vec<u8> = vec![0xA7; 16];
        assert_eq!(GROUP_ID.into_bytes()[0] & 1, 1, "the group id starts odd");
        let mut dynamic = GROUP_ID.into_bytes();
        dynamic[0] &= 0xFE;
        let dynamic_group = Uuid::from_bytes(dynamic);
        with_test_schema(async |pool| {
            WORLD_MIGRATOR
                .run_to(WORLD_OLDER_BASIS, pool)
                .await
                .expect("older world basis");
            let before = check_schema(pool, &WORLD_MIGRATOR).await;
            assert!(matches!(
                before,
                Err(DbError::SchemaNotCurrent {
                    found: WORLD_OLDER_BASIS,
                    ..
                })
            ));
            sqlx::query(
                "INSERT INTO player_character (character_id, account_id, name, appearance) \
                 VALUES ($1, $2, 'Synthetic Hero', '{\"synthetic\":true}'::jsonb)",
            )
            .bind(CHARACTER_ID)
            .bind(ACCOUNT_ID)
            .execute(pool)
            .await
            .expect("synthetic character");
            sqlx::query(
                "INSERT INTO world_gather_node \
                 (level, gde_ref, point, x, y, z, respawn_at_unix_ms) \
                 VALUES ('synthetic-level', $1, 7, 1.5, 2.5, 3.5, 123456789)",
            )
            .bind(&gde_ref)
            .execute(pool)
            .await
            .expect("synthetic gather node");
            sqlx::query(
                "INSERT INTO social_group (group_id, leader_id, voice_channel) \
                 VALUES ($1, $2, 'synthetic-voice')",
            )
            .bind(GROUP_ID)
            .bind(CHARACTER_ID)
            .execute(pool)
            .await
            .expect("synthetic group");
            sqlx::query("INSERT INTO social_group_member (character_id, group_id) VALUES ($1, $2)")
                .bind(CHARACTER_ID)
                .bind(GROUP_ID)
                .execute(pool)
                .await
                .expect("synthetic group member");

            WORLD_MIGRATOR.run(pool).await.expect("upgrade");
            assert!(check_schema(pool, &WORLD_MIGRATOR).await.is_ok());
            WORLD_MIGRATOR.run(pool).await.expect("upgrade again");
            assert!(check_schema(pool, &WORLD_MIGRATOR).await.is_ok());

            type CharacterRow = (
                String,
                serde_json::Value,
                Option<i32>,
                i64,
                Vec<String>,
                bool,
            );
            let character: CharacterRow = sqlx::query_as(
                "SELECT name, appearance, layer, layer_moved_ms, pushed_objectives, \
                 inside_home IS NULL FROM player_character WHERE character_id = $1",
            )
            .bind(CHARACTER_ID)
            .fetch_one(pool)
            .await
            .expect("character after upgrade");
            assert_eq!(
                character,
                (
                    "Synthetic Hero".to_owned(),
                    serde_json::json!({"synthetic": true}),
                    None,
                    0,
                    Vec::new(),
                    true
                )
            );

            type GatherRow = (i16, i32, i64);
            let gather: GatherRow = sqlx::query_as(
                "SELECT layer, point, respawn_at_unix_ms FROM world_gather_node \
                 WHERE level = 'synthetic-level'",
            )
            .fetch_one(pool)
            .await
            .expect("gather node after upgrade");
            assert_eq!(gather, (1, 7, 123_456_789));

            let group: Uuid =
                sqlx::query_scalar("SELECT group_id FROM social_group WHERE leader_id = $1")
                    .bind(CHARACTER_ID)
                    .fetch_one(pool)
                    .await
                    .expect("group after upgrade");
            assert_eq!(group, dynamic_group, "migration 0095 clears the odd bit");
            let member: Uuid = sqlx::query_scalar(
                "SELECT group_id FROM social_group_member WHERE character_id = $1",
            )
            .bind(CHARACTER_ID)
            .fetch_one(pool)
            .await
            .expect("group member after upgrade");
            assert_eq!(member, dynamic_group);
            let old_groups: i64 =
                sqlx::query_scalar("SELECT count(*) FROM social_group WHERE group_id = $1")
                    .bind(GROUP_ID)
                    .fetch_one(pool)
                    .await
                    .expect("old group id");
            assert_eq!(old_groups, 0);
        })
        .await;
    }
}
