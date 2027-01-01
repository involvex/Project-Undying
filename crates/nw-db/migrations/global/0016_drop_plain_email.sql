-- SPDX-License-Identifier: AGPL-3.0-or-later
-- Drops the plain Discord email. `edge-http migrate` seals every plain email after migration
-- 0015 and before this one; a plain email that is not sealed stops this migration, so no email
-- is lost when another tool runs the migrations. No-op when the column is already gone.

DO $$
BEGIN
    IF EXISTS (
        SELECT 1 FROM information_schema.columns
        WHERE table_schema = 'public'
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
