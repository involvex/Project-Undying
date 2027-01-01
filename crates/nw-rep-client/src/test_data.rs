// SPDX-License-Identifier: AGPL-3.0-or-later
//! Made-up messages and ledgers for the tests. No byte here comes from a capture.

use nw_capture::test_support::{
    RELIABLE_START, TEST_TIME_MS, client_datagram_in, connect_request_datagram, envelope,
    record_at, server_datagram_at,
};
use nw_capture::{CLIENT_TO_SERVER, SERVER_TO_CLIENT, connection_messages, connections};
use nw_carrier::receiver::FIRST_RELIABLE_SEQUENCE;
use nw_messages::facet::component;
use nw_messages::{
    AlcState, BodyCodec, BundleGroup, BundleMember, CLIENT_ADD_ENTRY_MSG_TYPE_INDEX,
    ClientAddEntryMsg, ClientInputMsg, FacetHeader, InputPosition, LOCAL_PLAYER_INTEREST,
    MemberState, RAW_ID_LEN, RECEIVE_INPUT_FROM_CLIENT_TYPE_INDEX,
    REPLICATED_STATE_BUNDLE_TYPE_INDEX, ReplicatedStateBundle, Writer, wire::Reader,
};
use nw_reflect::{CLIENT_SESSION_LEN, encode_client_message};

use crate::own_state::{OwnStates, own_states};

/// A made-up own entity of the dynamic form (bit 0 of the first byte clear).
pub const ENTITY: u64 = 0x1234_5678_9abc_de00;
/// Another one.
pub const OTHER_ENTITY: u64 = 0x0fed_cba9_8765_4300;
/// Made-up session bytes.
pub const SESSION: [u8; CLIENT_SESSION_LEN] = [7; CLIENT_SESSION_LEN];
/// Other made-up session bytes.
pub const OTHER_SESSION: [u8; CLIENT_SESSION_LEN] = [9; CLIENT_SESSION_LEN];
/// Milliseconds between the records of a test ledger.
pub const STEP_MS: u64 = 10;
/// The member key of the own `ALCReplicatedState` (`nw_messages::BundleMember::component`).
pub const OWN_ALC_KEY: u64 = 16;
/// The bundle sequence and client context of a test bundle.
const BUNDLE_SEQUENCE: u64 = 1;
const CLIENT_CONTEXT: u8 = 1;
/// Slot-0 children of a test own state: the number's low byte, the body layer's state, the
/// number's high byte.
const NUMBER_LOW_CHILD: usize = 0;
const BODY_STATE_CHILD: usize = 13;
const NUMBER_HIGH_CHILD: usize = 25;
/// The slot-0 child of the movement flags (`dataBits`).
const DATA_BITS_CHILD: usize = 41;
/// The slot-select byte of slot 0 alone.
const SLOT_0: u8 = 1;
/// The second half of a test add-entry id.
const ENTRY_TAIL: [u8; RAW_ID_LEN / 2] = [3; RAW_ID_LEN / 2];

/// A framed client message of `type_index` with `body` and [`SESSION`].
pub fn framed(type_index: u64, body: Vec<u8>) -> Vec<u8> {
    encode_client_message(&SESSION, &envelope(type_index, body)).expect("frame")
}

/// A facet body: `header`, then `rest`.
pub fn with_header(header: FacetHeader, rest: &[u8]) -> Vec<u8> {
    let mut writer = Writer::new();
    header.write(&mut writer);
    writer.bytes(rest).finish()
}

/// The header of a call to the main-entity `component` of `entity`.
pub const fn main_header(component: u64, entity: u64) -> FacetHeader {
    FacetHeader {
        target: entity.wrapping_add(component),
        entity,
    }
}

/// A 1589 body of `entity` at (1, 2, 3).
pub fn input_body(entity: u64) -> Vec<u8> {
    let mut input =
        ClientInputMsg::position(InputPosition::from_metres(1.0, 2.0, 3.0).expect("finite"));
    input.component = entity.wrapping_add(component::ACTION_LIST);
    input.u64_at_8 = entity;
    input.encode().expect("input")
}

/// A 1589 envelope of `entity`.
pub fn input_envelope(entity: u64) -> Vec<u8> {
    envelope(RECEIVE_INPUT_FROM_CLIENT_TYPE_INDEX, input_body(entity))
}

/// A 164 body whose entry id names `entity` (its first 8 bytes, little-endian).
pub fn add_entry_body(entity: u64) -> Vec<u8> {
    let mut entry_id = [0; RAW_ID_LEN];
    entry_id[..RAW_ID_LEN / 2].copy_from_slice(&entity.to_le_bytes());
    entry_id[RAW_ID_LEN / 2..].copy_from_slice(&ENTRY_TAIL);
    ClientAddEntryMsg { entry_id }.encode().expect("entry")
}

/// A 164 envelope of [`add_entry_body`].
pub fn add_entry_envelope(entity: u64) -> Vec<u8> {
    envelope(CLIENT_ADD_ENTRY_MSG_TYPE_INDEX, add_entry_body(entity))
}

/// What one test own state sends.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct OwnAlc {
    /// Child 0.
    pub number_low: Option<u8>,
    /// Child 25.
    pub number_high: Option<u8>,
    /// Child 13.
    pub body_state: Option<u64>,
    /// Child 41.
    pub data_bits: Option<u8>,
}

impl OwnAlc {
    /// The state body: slot 0 alone with the children it sends.
    pub fn state(self) -> AlcState {
        let present = [
            (NUMBER_LOW_CHILD, self.number_low.is_some()),
            (BODY_STATE_CHILD, self.body_state.is_some()),
            (NUMBER_HIGH_CHILD, self.number_high.is_some()),
            (DATA_BITS_CHILD, self.data_bits.is_some()),
        ]
        .into_iter()
        .filter(|(_, sent)| *sent)
        .fold(0_u64, |mask, (child, _)| mask | 1 << child);
        let mut writer = Writer::new();
        writer.u8(SLOT_0).wide_prefixed(present);
        if let Some(low) = self.number_low {
            writer.u8(low);
        }
        if let Some(state) = self.body_state {
            writer.prefixed(state).expect("small");
        }
        if let Some(high) = self.number_high {
            writer.u8(high);
        }
        if let Some(bits) = self.data_bits {
            writer.u8(bits);
        }
        let bytes = writer.finish();
        AlcState::read(&mut Reader::new(&bytes)).expect("walks")
    }

    /// A type 8 envelope of [`OwnAlc::bundle_body`].
    pub fn bundle_envelope(self) -> Vec<u8> {
        envelope(REPLICATED_STATE_BUNDLE_TYPE_INDEX, self.bundle_body())
    }

    /// A type 8 body with this state in the own player's group.
    pub fn bundle_body(self) -> Vec<u8> {
        own_bundle_body(vec![BundleMember {
            component: OWN_ALC_KEY,
            state: MemberState::Alc(self.state()),
        }])
    }
}

/// A type 8 body with `members` in the own player's group.
pub fn own_bundle_body(members: Vec<BundleMember>) -> Vec<u8> {
    let group = BundleGroup {
        interest: u64::from(LOCAL_PLAYER_INTEREST),
        members,
    };
    ReplicatedStateBundle::of_groups(BUNDLE_SEQUENCE, CLIENT_CONTEXT, Vec::new(), vec![group])
        .expect("bundle")
        .encode()
        .expect("bundle")
}

/// A test ledger in one capture context, written record by record.
#[derive(Debug)]
pub struct TestLedger {
    bytes: Vec<u8>,
    time_ms: u64,
    server_sequence: u16,
    client_sequence: u16,
}

impl Default for TestLedger {
    fn default() -> Self {
        Self {
            bytes: Vec::new(),
            time_ms: TEST_TIME_MS,
            server_sequence: RELIABLE_START,
            client_sequence: RELIABLE_START,
        }
    }
}

impl TestLedger {
    /// One server record with `envelopes`, [`STEP_MS`] after the last record.
    pub fn server(&mut self, envelopes: &[Vec<u8>]) -> &mut Self {
        let datagram = server_datagram_at(self.server_sequence, envelopes);
        self.server_sequence += 1;
        self.push(SERVER_TO_CLIENT, &datagram)
    }

    /// One client record with `envelopes` and `session`.
    pub fn client(
        &mut self,
        session: &[u8; CLIENT_SESSION_LEN],
        envelopes: &[Vec<u8>],
    ) -> &mut Self {
        let datagram = client_datagram_in(session, self.client_sequence, envelopes);
        self.client_sequence += u16::try_from(envelopes.len()).expect("small");
        self.push(CLIENT_TO_SERVER, &datagram)
    }

    /// A client connect request: the records after it are the next connection.
    pub fn reconnect(&mut self) -> &mut Self {
        self.server_sequence = FIRST_RELIABLE_SEQUENCE;
        self.push(CLIENT_TO_SERVER, &connect_request_datagram())
    }

    /// The ledger bytes.
    pub fn bytes(&self) -> Vec<u8> {
        self.bytes.clone()
    }

    fn push(&mut self, direction: u32, datagram: &[u8]) -> &mut Self {
        self.time_ms += STEP_MS;
        self.bytes
            .extend(record_at(self.time_ms, direction, datagram));
        self
    }
}

/// A ledger with one server record per state of `states`.
pub fn own_ledger(states: &[OwnAlc]) -> Vec<u8> {
    let mut ledger = TestLedger::default();
    for state in states {
        ledger.server(&[state.bundle_envelope()]);
    }
    ledger.bytes()
}

/// The own states of [`own_ledger`] of `states`.
pub fn own_states_of(states: &[OwnAlc]) -> OwnStates {
    let ledger = own_ledger(states);
    let span = connections(&ledger).expect("connections")[0];
    own_states(
        &connection_messages(&ledger, span.id)
            .expect("messages")
            .messages,
    )
}
