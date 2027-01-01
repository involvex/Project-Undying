-- SPDX-License-Identifier: AGPL-3.0-or-later
-- A stored group id and raid group id has the dynamic form: bit 0 of its first byte clear. The id
-- goes out as the GdeRef of the group entity's card, and the client (FUN_146167060, with the
-- default javelin.offline-id-version 2 and javelin.enable-offline-capitals on) takes an id with
-- that bit set as a level (offline) object and shows no group. Observed: the 377 distinct group
-- entity ids of the retail group cards (127 ledgers) all have the bit clear. Ids made before this
-- migration came from plain random UUIDs, half of them with the bit set. The raid entity ids
-- (player_raid.raid_entity) always had the dynamic form.

CREATE FUNCTION pg_temp.as_dynamic_id(id UUID) RETURNS UUID AS $$
    SELECT encode(set_byte(uuid_send(id), 0, get_byte(uuid_send(id), 0) & 254), 'hex')::UUID
$$ LANGUAGE SQL IMMUTABLE;

ALTER TABLE social_group_member DROP CONSTRAINT social_group_member_group_id_fkey;
UPDATE social_group SET group_id = pg_temp.as_dynamic_id(group_id)
    WHERE group_id <> pg_temp.as_dynamic_id(group_id);
UPDATE social_group_member SET group_id = pg_temp.as_dynamic_id(group_id)
    WHERE group_id <> pg_temp.as_dynamic_id(group_id);
ALTER TABLE social_group_member ADD CONSTRAINT social_group_member_group_id_fkey
    FOREIGN KEY (group_id) REFERENCES social_group (group_id) ON DELETE CASCADE;

UPDATE player_raid SET group_ids = ARRAY(
    SELECT pg_temp.as_dynamic_id(stored.id)
    FROM unnest(group_ids) WITH ORDINALITY AS stored (id, place)
    ORDER BY stored.place
);

DROP FUNCTION pg_temp.as_dynamic_id(UUID);
