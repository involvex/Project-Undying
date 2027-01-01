-- SPDX-License-Identifier: AGPL-3.0-or-later
-- Sealed contact data, login bans and authenticator tables used by blighted-emu login/admin.
-- PU LAN databases already applied 0012-0014 (earn, account security, TOTP on account). This
-- migration adds the blighted columns and tables without recreating PU objects.
-- A sealed value is AES-256-GCM text that only a holder of the machine's contact key file
-- opens (edge-http and the admin site). Its key column is a keyed hash (HMAC-SHA256).

ALTER TABLE discord_login
    ADD COLUMN IF NOT EXISTS email_sealed BYTEA NULL,
    ADD COLUMN IF NOT EXISTS email_key BYTEA NULL;

CREATE INDEX IF NOT EXISTS discord_login_email_key_idx ON discord_login (email_key);

ALTER TABLE account
    ADD COLUMN IF NOT EXISTS last_address_sealed BYTEA NULL,
    ADD COLUMN IF NOT EXISTS last_address_key BYTEA NULL,
    ADD COLUMN IF NOT EXISTS last_address_at TIMESTAMPTZ NULL;

CREATE INDEX IF NOT EXISTS account_last_address_key_idx ON account (last_address_key);

CREATE TABLE IF NOT EXISTS login_ban (
    kind TEXT NOT NULL CHECK (kind IN ('address', 'email', 'discord')),
    value_key BYTEA NOT NULL,
    value_sealed BYTEA NOT NULL,
    reason TEXT NOT NULL CHECK (reason <> ''),
    banned_by UUID NULL,
    banned_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (kind, value_key)
);

CREATE TABLE IF NOT EXISTS account_totp (
    account_id UUID PRIMARY KEY REFERENCES account (account_id) ON DELETE CASCADE,
    secret_sealed BYTEA NOT NULL,
    confirmed_at TIMESTAMPTZ NULL,
    last_step BIGINT NULL
);

-- PU 0013 created account_recovery_code with code_hash. blighted login reads code_key.
-- Keep the PU table under a side name and create the blighted table when needed.
DO $$
BEGIN
    IF EXISTS (
        SELECT 1 FROM information_schema.columns
        WHERE table_schema = 'public'
          AND table_name = 'account_recovery_code'
          AND column_name = 'code_hash'
    ) AND NOT EXISTS (
        SELECT 1 FROM information_schema.columns
        WHERE table_schema = 'public'
          AND table_name = 'account_recovery_code'
          AND column_name = 'code_key'
    ) THEN
        ALTER TABLE account_recovery_code RENAME TO account_recovery_code_undying;
    END IF;
END
$$;

CREATE TABLE IF NOT EXISTS account_recovery_code (
    account_id UUID NOT NULL REFERENCES account (account_id) ON DELETE CASCADE,
    code_key BYTEA NOT NULL,
    used_at TIMESTAMPTZ NULL,
    PRIMARY KEY (account_id, code_key)
);
