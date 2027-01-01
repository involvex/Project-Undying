// SPDX-License-Identifier: AGPL-3.0-or-later
//! The census of the recorded client fields (design 5.2): over retail ledgers, for each client
//! type of the allow table ([`nw_rep_client::rewrite::class_of`]) and each field the bot sends as
//! recorded, is the field constant within a connection, and different between connections
//! (session-bound)? And is it equal to an identity value of its connection: the own entity
//! (the entity of the first 1589), a `ClientAddEntryMsg` id from the server (type 164), or the
//! session bytes of a client message? A session-bound field the bot sends as recorded is
//! "cannot yet": its source is Unknown.
//!
//! Besides the named fields, every 8 and 16 bytes of each body after the facet header are
//! checked against the identity values (the "window" table), so an identity value hidden in a
//! part whose layout is Unknown shows too.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;

use nw_capture::{
    CLIENT_TO_SERVER, CaptureError, ConnectionId, RawMessage, connection_messages, connections,
};
use nw_messages::{
    BodyCodec, CLIENT_ADD_ENTRY_MSG_TYPE_INDEX, ClientAddEntryMsg, ClientInputMsg, InputPosition,
    InputRecord, RAW_ID_LEN, RECEIVE_INPUT_FROM_CLIENT_TYPE_INDEX,
};
use nw_reflect::{Envelope, decode_client_message, decode_server_messages};
use nw_rep_client::rewrite::{FACET_HEADER_LEN, RewriteError, class_of, own_entity, target_form};

/// Bytes of an 8-byte identity value (an entity, or half of an id).
const HALF_ID_LEN: usize = RAW_ID_LEN / 2;
/// The most offsets listed for one window hit.
const LISTED_OFFSETS: usize = 8;

/// The field of every client message: its 16 session bytes.
const SESSION_FIELD: &str = "session";

/// What one connection holds of one field.
#[derive(Debug, Clone, PartialEq, Eq)]
enum ConnectionValue {
    /// One value in every message of the connection.
    One(Vec<u8>),
    /// More than one.
    Many,
}

/// One field over all connections.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FieldStats {
    /// Connections that sent the field.
    pub connections: u32,
    /// Connections in which it took more than one value.
    pub varies_within: u32,
    /// The values of the connections in which it was constant.
    pub constant_values: BTreeSet<Vec<u8>>,
    /// Values equal to an identity value of their connection, by identity name.
    pub identity_hits: BTreeMap<String, u64>,
}

/// What the census says of a field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// More than one value in at least one connection.
    VariesWithin,
    /// Constant, but seen in one connection only: between connections is not known.
    OneConnection,
    /// One value in every connection, the same in all.
    ConstantEverywhere,
    /// One value in each connection, not the same in all.
    SessionBound,
}

impl FieldStats {
    /// The verdict.
    pub fn verdict(&self) -> Verdict {
        if self.varies_within > 0 {
            Verdict::VariesWithin
        } else if self.connections <= 1 {
            Verdict::OneConnection
        } else if self.constant_values.len() == 1 {
            Verdict::ConstantEverywhere
        } else {
            Verdict::SessionBound
        }
    }
}

/// Identity values found at a byte offset of bodies of one type.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WindowHits {
    /// Messages with the hit.
    pub messages: u64,
    /// Body offsets of the hits (after the facet header), the first ones.
    pub offsets: BTreeSet<usize>,
}

/// The census of some ledgers.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Census {
    /// Ledgers read.
    pub ledgers: usize,
    /// Connections read.
    pub connections: usize,
    /// The fields, by type and field name.
    pub fields: BTreeMap<(u64, &'static str), FieldStats>,
    /// Identity values inside the bodies, by type and identity name.
    pub windows: BTreeMap<(u64, String), WindowHits>,
    /// Client types outside the allow table, with their messages.
    pub other_types: BTreeMap<u64, u64>,
    /// What did not read, one line each.
    pub notes: Vec<String>,
}

/// The identity values of one connection: name and bytes, none all zero.
#[derive(Debug, Default)]
struct Identities {
    values: Vec<(String, Vec<u8>)>,
}

impl Identities {
    fn add(&mut self, name: &str, bytes: &[u8]) {
        if bytes.iter().all(|byte| *byte == 0)
            || self.values.iter().any(|(_, known)| known == bytes)
        {
            return;
        }
        self.values.push((name.to_owned(), bytes.to_vec()));
    }

    /// A 16-byte id, its halves, and each half reversed.
    fn add_id(&mut self, name: &str, id: &[u8; RAW_ID_LEN]) {
        self.add(name, id);
        for (half, bytes) in ["first half", "second half"]
            .into_iter()
            .zip(id.chunks(HALF_ID_LEN))
        {
            self.add(&format!("{name} {half}"), bytes);
            let reversed: Vec<u8> = bytes.iter().rev().copied().collect();
            self.add(&format!("{name} {half} reversed"), &reversed);
        }
    }

    fn name_of(&self, bytes: &[u8]) -> Option<&str> {
        self.values
            .iter()
            .find(|(_, known)| known == bytes)
            .map(|(name, _)| name.as_str())
    }
}

/// The census of one connection while it is read.
#[derive(Debug, Default)]
struct ConnectionCensus {
    values: HashMap<(u64, &'static str), ConnectionValue>,
}

impl ConnectionCensus {
    fn note(&mut self, key: (u64, &'static str), value: Vec<u8>) {
        self.values
            .entry(key)
            .and_modify(|known| {
                if *known != ConnectionValue::One(value.clone()) {
                    *known = ConnectionValue::Many;
                }
            })
            .or_insert(ConnectionValue::One(value));
    }
}

impl Census {
    /// Adds every connection of `ledger`, named `name` in the notes.
    ///
    /// # Errors
    ///
    /// Returns [`CaptureError`] when a record of the ledger is broken.
    pub fn add_ledger(&mut self, name: &str, ledger: &[u8]) -> Result<(), CaptureError> {
        self.ledgers += 1;
        for span in connections(ledger)? {
            let read = connection_messages(ledger, span.id)?;
            for failure in &read.failures {
                self.notes.push(format!(
                    "{name} {}: stream stopped at record {}: {}",
                    connection_name(span.id),
                    failure.record,
                    failure.reason
                ));
            }
            self.add_connection(name, span.id, &read.messages);
        }
        Ok(())
    }

    fn add_connection(&mut self, name: &str, id: ConnectionId, messages: &[RawMessage]) {
        self.connections += 1;
        let here = format!("{name} {}", connection_name(id));
        let identities = self.identities(&here, messages);
        let mut census = ConnectionCensus::default();
        for message in messages
            .iter()
            .filter(|message| message.direction == CLIENT_TO_SERVER)
        {
            if let Err(reason) = self.add_message(&mut census, &identities, message) {
                self.notes
                    .push(format!("{here}: record {}: {reason}", message.record));
            }
        }
        for (key, value) in census.values {
            let stats = self.fields.entry(key).or_default();
            stats.connections += 1;
            match value {
                ConnectionValue::One(value) => {
                    stats.constant_values.insert(value);
                }
                ConnectionValue::Many => stats.varies_within += 1,
            }
        }
    }

    /// The identity values of a connection.
    fn identities(&mut self, here: &str, messages: &[RawMessage]) -> Identities {
        let mut identities = Identities::default();
        let entity = match own_entity(messages) {
            Ok(entity) => Some(entity),
            Err(error @ RewriteError::EntityNotConstant { first, .. }) => {
                self.notes.push(format!("{here}: own entity: {error}"));
                Some(first)
            }
            Err(RewriteError::NoInput) => None,
            Err(error) => {
                self.notes.push(format!("{here}: own entity: {error}"));
                None
            }
        };
        if let Some(entity) = entity {
            identities.add("own entity", &entity.to_be_bytes());
            identities.add("own entity reversed", &entity.to_le_bytes());
        }
        for message in messages {
            if message.direction == CLIENT_TO_SERVER {
                if let Ok(framed) = decode_client_message(&message.payload) {
                    identities.add_id(SESSION_FIELD, &framed.session);
                }
                continue;
            }
            let Ok(envelopes) = decode_server_messages(&message.payload) else {
                continue;
            };
            for bytes in envelopes {
                let Ok(envelope) = Envelope::decode(bytes) else {
                    continue;
                };
                if envelope.type_index() != Some(CLIENT_ADD_ENTRY_MSG_TYPE_INDEX) {
                    continue;
                }
                if let Ok(entry) = ClientAddEntryMsg::decode(&envelope.body) {
                    identities.add_id("add-entry id", &entry.entry_id);
                }
            }
        }
        identities
    }

    /// Adds the fields of one client message.
    fn add_message(
        &mut self,
        census: &mut ConnectionCensus,
        identities: &Identities,
        message: &RawMessage,
    ) -> Result<(), String> {
        let framed = decode_client_message(&message.payload).map_err(|error| error.to_string())?;
        let envelope = Envelope::decode(framed.envelope).map_err(|error| error.to_string())?;
        let Some(type_index) = envelope.type_index() else {
            return Err("an inline UUID type".to_owned());
        };
        if class_of(type_index).is_none() {
            *self.other_types.entry(type_index).or_default() += 1;
            return Ok(());
        }
        let mut fields = vec![(SESSION_FIELD, framed.session.to_vec())];
        let body = envelope.body.as_slice();
        if let (Some(target), Some(entity)) = (word(body, 0), word(body, HALF_ID_LEN)) {
            let form = target_form(target, entity)
                .map_or_else(|_| "unknown".to_owned(), |form| format!("{form:?}"));
            fields.push(("entity", entity.to_be_bytes().to_vec()));
            fields.push((
                "target less entity",
                target.wrapping_sub(entity).to_be_bytes().to_vec(),
            ));
            fields.push(("target form", form.into_bytes()));
        }
        if type_index == RECEIVE_INPUT_FROM_CLIENT_TYPE_INDEX {
            let input = ClientInputMsg::decode(body).map_err(|error| error.to_string())?;
            input_fields(&input, &mut fields);
        } else if let Some(rest) = body.get(FACET_HEADER_LEN..) {
            fields.push(("body after header", rest.to_vec()));
        }
        for (name, value) in fields {
            if let Some(identity) = identities.name_of(&value) {
                let stats = self.fields.entry((type_index, name)).or_default();
                *stats.identity_hits.entry(identity.to_owned()).or_default() += 1;
            }
            census.note((type_index, name), value);
        }
        self.scan_windows(type_index, body, identities);
        Ok(())
    }

    /// Every 8 and 16 bytes of `body` after the facet header against the identity values.
    fn scan_windows(&mut self, type_index: u64, body: &[u8], identities: &Identities) {
        let Some(rest) = body.get(FACET_HEADER_LEN..) else {
            return;
        };
        let mut found: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
        for (name, value) in &identities.values {
            for (offset, window) in rest.windows(value.len()).enumerate() {
                if window == value.as_slice() {
                    found.entry(name.as_str()).or_default().push(offset);
                }
            }
        }
        for (name, offsets) in found {
            let hits = self
                .windows
                .entry((type_index, name.to_owned()))
                .or_default();
            hits.messages += 1;
            for offset in offsets {
                if hits.offsets.len() < LISTED_OFFSETS {
                    hits.offsets.insert(offset);
                }
            }
        }
    }

    /// The census as tab-separated lines; the last part names each field the bot sends as
    /// recorded that is session-bound.
    pub fn render(&self) -> String {
        let mut out = String::new();
        // Writes to a `String` do not fail.
        let _ = self.write(&mut out);
        out
    }

    fn write(&self, out: &mut String) -> std::fmt::Result {
        writeln!(out, "# retail-bot census")?;
        writeln!(
            out,
            "ledgers\t{}\tconnections\t{}",
            self.ledgers, self.connections
        )?;
        writeln!(
            out,
            "type\tfield\tconnections\tverdict\tdistinct constant values\tidentity hits"
        )?;
        for ((type_index, name), stats) in &self.fields {
            writeln!(
                out,
                "{type_index}\t{name}\t{}\t{}\t{}\t{}",
                stats.connections,
                verdict_text(stats),
                stats.constant_values.len(),
                hits_text(&stats.identity_hits)
            )?;
        }
        writeln!(
            out,
            "type\tidentity in the body after the header\tmessages\toffsets"
        )?;
        for ((type_index, name), hits) in &self.windows {
            let offsets: Vec<String> = hits.offsets.iter().map(usize::to_string).collect();
            writeln!(
                out,
                "{type_index}\t{name}\t{}\t{}",
                hits.messages,
                offsets.join(",")
            )?;
        }
        writeln!(out, "client type outside the allow table\tmessages")?;
        for (type_index, messages) in &self.other_types {
            writeln!(out, "{type_index}\t{messages}")?;
        }
        for note in &self.notes {
            writeln!(out, "note\t{note}")?;
        }
        for (type_index, name) in self
            .fields
            .iter()
            .filter(|(_, stats)| stats.verdict() == Verdict::SessionBound)
            .map(|(key, _)| key)
        {
            writeln!(
                out,
                "cannot yet\t{type_index} {name} session-bound, source Unknown"
            )?;
        }
        Ok(())
    }
}

/// A big-endian `u64` at `at` of `body`.
fn word(body: &[u8], at: usize) -> Option<u64> {
    body.get(at..at + HALF_ID_LEN)
        .and_then(|bytes| bytes.try_into().ok())
        .map(u64::from_be_bytes)
}

/// The head fields of a 1589 and the fields of each of its records that the bot sends as
/// recorded.
fn input_fields(input: &ClientInputMsg, fields: &mut Vec<(&'static str, Vec<u8>)>) {
    let head = &input.head;
    let words = |values: &[u64]| -> Vec<u8> {
        values
            .iter()
            .flat_map(|value| value.to_be_bytes())
            .collect()
    };
    fields.extend([
        ("head steps 1 to 4", head.bytes_1_to_4.to_vec()),
        ("head step 5", words(&[head.step_5])),
        ("head step 6", words(&[head.steps_6_7[0]])),
        ("head step 7", words(&[head.steps_6_7[1]])),
        ("head step 8", vec![head.step_8]),
        (
            "head step 9 integer",
            head.step_9
                .prefixed
                .map_or_else(Vec::new, |value| words(&[value])),
        ),
        ("head step 9 u64", words(&[head.step_9.u64_at_end])),
        ("head step 10", vec![head.step_10]),
        ("head step 11", words(&[head.steps_11_to_13[0]])),
        ("head step 12", words(&[head.steps_11_to_13[1]])),
        ("head step 13", words(&[head.steps_11_to_13[2]])),
        ("head step 14", vec![head.step_14]),
        (
            "head step 15 pairs",
            head.step_15_pairs
                .iter()
                .flat_map(|pair| words(pair))
                .collect(),
        ),
        ("head step 15 tail", words(&head.step_15_tail)),
        ("head step 16", words(&[head.steps_16_17[0]])),
        ("head step 17", words(&[head.steps_16_17[1]])),
    ]);
    for record in &input.records {
        record_fields(record, fields);
    }
}

fn record_fields(record: &InputRecord, fields: &mut Vec<(&'static str, Vec<u8>)>) {
    let position = |at: InputPosition| -> Vec<u8> {
        [
            at.x.to_be_bytes().as_slice(),
            &at.y.to_be_bytes(),
            &at.z_raw.to_be_bytes(),
        ]
        .concat()
    };
    fields.push((
        "record counter",
        record.u16_after_mask.to_be_bytes().to_vec(),
    ));
    let optional: [(&'static str, Option<Vec<u8>>); 13] = [
        (
            "frame time (bit 5)",
            record.bit_5.map(|value| value.to_be_bytes().to_vec()),
        ),
        (
            "view (bit 6)",
            record
                .bit_6
                .map(|[yaw, pitch]| [yaw.to_be_bytes(), pitch.to_be_bytes()].concat()),
        ),
        ("position (bit 7)", record.bit_7.map(position)),
        (
            "row 1",
            record.row_1.map(|values| {
                values
                    .iter()
                    .flat_map(|value| value.to_be_bytes())
                    .collect()
            }),
        ),
        ("row 6", record.row_6.map(|bytes| bytes.to_vec())),
        ("row 10", record.row_10.map(position)),
        (
            "row 11",
            record.row_11.map(|values| {
                values
                    .iter()
                    .flat_map(|value| value.to_be_bytes())
                    .collect()
            }),
        ),
        (
            "row 12",
            record.row_12.map(|value| value.to_be_bytes().to_vec()),
        ),
        ("row 13", record.row_13.map(|value| vec![value])),
        ("row 14", record.row_14.map(|value| vec![value])),
        (
            "row 15",
            record.row_15.map(|value| value.to_be_bytes().to_vec()),
        ),
        (
            "row 16",
            record.row_16.map(|value| value.to_be_bytes().to_vec()),
        ),
        (
            "row 3 id",
            record
                .row_3_id
                .map(|(raw, id)| [raw.as_slice(), &id.to_be_bytes()].concat()),
        ),
    ];
    fields.extend(
        optional
            .into_iter()
            .filter_map(|(name, value)| value.map(|value| (name, value))),
    );
}

fn verdict_text(stats: &FieldStats) -> String {
    match stats.verdict() {
        Verdict::VariesWithin => format!(
            "varies within a connection ({} of {})",
            stats.varies_within, stats.connections
        ),
        Verdict::OneConnection => "constant in its one connection".to_owned(),
        Verdict::ConstantEverywhere => "constant everywhere".to_owned(),
        Verdict::SessionBound => "session-bound".to_owned(),
    }
}

fn hits_text(hits: &BTreeMap<String, u64>) -> String {
    let items: Vec<String> = hits
        .iter()
        .map(|(name, count)| format!("{name} x{count}"))
        .collect();
    items.join(", ")
}

fn connection_name(id: ConnectionId) -> String {
    format!("connection {}:{}", id.context, id.number)
}

#[cfg(test)]
mod tests {
    use nw_messages::FacetHeader;
    use nw_messages::client_options::CULL_LIMIT_TYPE_INDEX;
    use nw_messages::facet::component;

    use super::*;
    use nw_rep_client::rewrite::TargetForm;
    use nw_rep_client::test_data::{
        ENTITY, OTHER_ENTITY, OTHER_SESSION, SESSION, TestLedger, add_entry_envelope,
        input_envelope, main_header, with_header,
    };

    const CULL_PERCENT: u8 = 80;
    const EQUIP_TYPE_INDEX: u64 = nw_messages::facet::EQUIP_ITEM_TYPE_INDEX;

    fn cull_envelope(entity: u64) -> Vec<u8> {
        let header: FacetHeader = main_header(component::PLAYER, entity);
        nw_capture::test_support::envelope(
            CULL_LIMIT_TYPE_INDEX,
            with_header(header, &[CULL_PERCENT]),
        )
    }

    #[test]
    fn one_connection_gives_constant_fields_and_identity_hits() {
        let mut ledger = TestLedger::default();
        ledger
            .server(&[add_entry_envelope(ENTITY)])
            .client(&SESSION, &[input_envelope(ENTITY), cull_envelope(ENTITY)])
            .client(&SESSION, &[input_envelope(ENTITY)])
            .client(
                &SESSION,
                &[nw_capture::test_support::envelope(
                    EQUIP_TYPE_INDEX,
                    vec![0],
                )],
            );
        let mut census = Census::default();
        census.add_ledger("test", &ledger.bytes()).expect("ledger");
        assert_eq!((census.ledgers, census.connections), (1, 1));
        let entity = &census.fields[&(RECEIVE_INPUT_FROM_CLIENT_TYPE_INDEX, "entity")];
        assert_eq!(entity.verdict(), Verdict::OneConnection);
        assert_eq!(entity.identity_hits.get("own entity"), Some(&2));
        assert_eq!(
            entity.identity_hits.len(),
            1,
            "the add-entry id's first half is the own entity, named once"
        );
        let form = &census.fields[&(CULL_LIMIT_TYPE_INDEX, "target form")];
        let player = TargetForm::Main {
            component: component::PLAYER,
        };
        assert_eq!(
            form.constant_values.first(),
            Some(&format!("{player:?}").into_bytes())
        );
        assert_eq!(census.other_types.get(&EQUIP_TYPE_INDEX), Some(&1));
        let session = &census.fields[&(CULL_LIMIT_TYPE_INDEX, SESSION_FIELD)];
        assert_eq!(session.identity_hits.get(SESSION_FIELD), Some(&1));
        let text = census.render();
        assert!(text.contains("1589\tentity\t1\tconstant in its one connection\t1\town entity x2"));
        assert!(!text.contains("cannot yet"));
    }

    #[test]
    fn a_value_of_each_connection_is_session_bound() {
        let mut ledger = TestLedger::default();
        ledger
            .server(&[add_entry_envelope(ENTITY)])
            .client(&SESSION, &[input_envelope(ENTITY)])
            .reconnect()
            .server(&[add_entry_envelope(OTHER_ENTITY)])
            .client(&OTHER_SESSION, &[input_envelope(OTHER_ENTITY)]);
        let mut census = Census::default();
        census.add_ledger("test", &ledger.bytes()).expect("ledger");
        assert_eq!(census.connections, 2);
        let session = &census.fields[&(RECEIVE_INPUT_FROM_CLIENT_TYPE_INDEX, SESSION_FIELD)];
        assert_eq!(session.verdict(), Verdict::SessionBound);
        let form = &census.fields[&(RECEIVE_INPUT_FROM_CLIENT_TYPE_INDEX, "target form")];
        assert_eq!(form.verdict(), Verdict::ConstantEverywhere);
        let counter = &census.fields[&(RECEIVE_INPUT_FROM_CLIENT_TYPE_INDEX, "record counter")];
        assert_eq!(counter.connections, 2);
        assert!(
            census
                .render()
                .contains("cannot yet\t1589 session session-bound, source Unknown")
        );
    }

    #[test]
    fn an_identity_value_inside_a_body_is_found() {
        let mut rest = vec![CULL_PERCENT];
        rest.extend_from_slice(&ENTITY.to_be_bytes());
        let mut ledger = TestLedger::default();
        ledger.client(
            &SESSION,
            &[
                input_envelope(ENTITY),
                nw_capture::test_support::envelope(
                    CULL_LIMIT_TYPE_INDEX,
                    with_header(main_header(component::PLAYER, ENTITY), &rest),
                ),
            ],
        );
        let mut census = Census::default();
        census.add_ledger("test", &ledger.bytes()).expect("ledger");
        let hits = &census.windows[&(CULL_LIMIT_TYPE_INDEX, "own entity".to_owned())];
        assert_eq!(hits.messages, 1);
        assert_eq!(hits.offsets, BTreeSet::from([1]));
    }

    /// The census runs on one retail ledger and finds the 1589 entity equal to the own entity.
    #[cfg(feature = "local-data")]
    #[test]
    fn the_census_runs_on_a_retail_ledger() {
        use nw_rep_client::retail_ledgers::{NEWCHAR_LEDGER, read_retail_ledger};
        let Some(ledger) = read_retail_ledger(NEWCHAR_LEDGER) else {
            return;
        };
        let mut census = Census::default();
        census.add_ledger(NEWCHAR_LEDGER, &ledger).expect("ledger");
        let text = census.render();
        println!("{text}");
        let entity = &census.fields[&(RECEIVE_INPUT_FROM_CLIENT_TYPE_INDEX, "entity")];
        assert!(entity.identity_hits.contains_key("own entity"));
    }

    #[test]
    fn the_identity_of_a_connection_is_never_all_zero() {
        let mut identities = Identities::default();
        identities.add_id(SESSION_FIELD, &[0; RAW_ID_LEN]);
        assert!(identities.values.is_empty());
    }
}
