-- SPDX-License-Identifier: AGPL-3.0-or-later
-- Admin site sessions that survive a restart of mists-admin. Only the SHA-256 of the
-- cookie token is stored. Expired rows are deleted on the next open or lookup.

CREATE TABLE admin_session (
    token_hash BYTEA PRIMARY KEY,
    account_id UUID NOT NULL REFERENCES account (account_id) ON DELETE CASCADE,
    username TEXT NOT NULL CHECK (username <> ''),
    rank TEXT NOT NULL CHECK (rank IN ('csr', 'game_master', 'head_admin')),
    expires_at TIMESTAMPTZ NOT NULL
);

CREATE INDEX admin_session_expires_idx ON admin_session (expires_at);

-- Player self-service sessions on the admin site. Same token-hash rule as admin_session.
CREATE TABLE player_session (
    token_hash BYTEA PRIMARY KEY,
    account_id UUID NOT NULL REFERENCES account (account_id) ON DELETE CASCADE,
    username TEXT NOT NULL CHECK (username <> ''),
    expires_at TIMESTAMPTZ NOT NULL
);

CREATE INDEX player_session_expires_idx ON player_session (expires_at);
