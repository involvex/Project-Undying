-- SPDX-License-Identifier: AGPL-3.0-or-later
-- Completes migrations 0015 and 0016 outside the public schema. Their
-- information_schema checks name the literal schema `public`, so on a
-- database whose search_path schema is another one (the private test
-- schemas) the plain-email drop and the recovery-code table rename never
-- ran, while every other statement followed the search path. This
-- migration repeats just those two steps against the current schema.
--
-- On a database already migrated in the public schema both steps find
-- their end state and do nothing: the plain column is already gone, and
-- the recovery-code table already has code_key. Editing 0015/0016
-- instead would change their checksums, and sqlx refuses every database
-- that already applied them.

DO $$
BEGIN
    -- Recovery codes: rename the code_hash table aside and create the
    -- code_key table, as migration 0015 meant to.
    IF EXISTS (
        SELECT 1 FROM information_schema.columns
        WHERE table_schema = current_schema()
          AND table_name = 'account_recovery_code'
          AND column_name = 'code_hash'
    ) AND NOT EXISTS (
        SELECT 1 FROM information_schema.columns
        WHERE table_schema = current_schema()
          AND table_name = 'account_recovery_code'
          AND column_name = 'code_key'
    ) THEN
        ALTER TABLE account_recovery_code RENAME TO account_recovery_code_undying;
        CREATE TABLE account_recovery_code (
            account_id UUID NOT NULL REFERENCES account (account_id) ON DELETE CASCADE,
            code_key BYTEA NOT NULL,
            used_at TIMESTAMPTZ NULL,
            PRIMARY KEY (account_id, code_key)
        );
    END IF;

    -- Plain Discord email: drop it only when nothing unsealed remains, as
    -- migration 0016 meant to. `edge-http migrate` seals every plain
    -- email before the migrations past 0015 run.
    IF EXISTS (
        SELECT 1 FROM information_schema.columns
        WHERE table_schema = current_schema()
          AND table_name = 'discord_login'
          AND column_name = 'email'
    ) THEN
        IF EXISTS (
            SELECT 1 FROM discord_login WHERE email IS NOT NULL AND email_sealed IS NULL
        ) THEN
            RAISE EXCEPTION 'discord_login has plain emails that are not sealed: run edge-http migrate';
        END IF;
        DROP INDEX IF EXISTS discord_login_email_idx;
        ALTER TABLE discord_login DROP COLUMN email;
    END IF;
END
$$;
