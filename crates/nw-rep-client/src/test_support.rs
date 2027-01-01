// SPDX-License-Identifier: AGPL-3.0-or-later
//! An in-process server for the tests of a [`crate::rep::RepClient`]: DTLS and the carrier only,
//! with no sockets. The caller passes datagrams between the two sides.

use std::net::SocketAddr;
use std::sync::LazyLock;

use nw_carrier::{Connection, Event, MESSAGE_CHANNEL, Message, ReceiveLimits};
use nw_dtls::{COOKIE_SECRET_LEN, DtlsServerConfig, DtlsSession, Identity, self_signed_identity};
use nw_reflect::{
    Envelope, LoginToken, REGISTRATION_RESPONSE_OBSERVED_FLAGS, REGISTRATION_STATUS_AUTHORIZED,
    RegistrationResponseMsg, TypeId, decode_client_message, encode_server_messages,
};

/// The DTLS record size of the test sides.
pub const MTU: u32 = 1200;
/// The carrier clock of a test server at its start.
pub const START_MS: u64 = 10_000;
/// The cookie secret of the test server.
const SECRET: [u8; COOKIE_SECRET_LEN] = [3; COOKIE_SECRET_LEN];
/// The client address the test server takes.
const PEER: &str = "192.0.2.20:50000";
const TEST_NAME: &str = "test-rep";
const VALID_DAYS: u32 = 30;

/// One server identity for every test (RSA key generation is slow).
pub static IDENTITY: LazyLock<Identity> =
    LazyLock::new(|| self_signed_identity(TEST_NAME, VALID_DAYS).expect("identity"));

/// A minimal server: DTLS and the carrier only.
pub struct TestServer {
    dtls: DtlsSession,
    carrier: Connection,
}

impl Default for TestServer {
    fn default() -> Self {
        Self::new()
    }
}

impl TestServer {
    /// A server that waits for the client's handshake.
    pub fn new() -> Self {
        let config =
            DtlsServerConfig::new(&IDENTITY.certificate_pem, &IDENTITY.private_key_pem, SECRET)
                .expect("server config");
        let mut carrier = Connection::server(START_MS);
        carrier.set_receive_limits(ReceiveLimits::REGISTRATION);
        Self {
            dtls: DtlsSession::accept(&config, PEER.parse::<SocketAddr>().expect("peer"), MTU)
                .expect("accept"),
            carrier,
        }
    }

    /// The carrier messages of one datagram from the client, as the carrier delivered them.
    pub fn receive_messages(&mut self, now: u64, datagram: &[u8]) -> Vec<Message> {
        let mut messages = Vec::new();
        for plaintext in self.dtls.receive(datagram).expect("server dtls") {
            for event in self
                .carrier
                .receive(now, &plaintext)
                .expect("server carrier")
            {
                if let Event::Message(message) = event {
                    messages.push(message);
                }
            }
        }
        messages
    }

    /// The client envelopes of one datagram from the client.
    pub fn receive(&mut self, now: u64, datagram: &[u8]) -> Vec<Envelope> {
        self.receive_messages(now, datagram)
            .iter()
            .map(|message| {
                let client = decode_client_message(&message.payload).expect("client message");
                Envelope::decode(client.envelope).expect("envelope")
            })
            .collect()
    }

    /// Queues a message of `type_index` on the message channel, reliable.
    pub fn send(&mut self, type_index: u64, body: Vec<u8>) {
        self.send_on(MESSAGE_CHANNEL, true, type_index, body);
    }

    /// Queues a message of `type_index` on `channel`.
    pub fn send_on(&mut self, channel: u8, reliable: bool, type_index: u64, body: Vec<u8>) {
        let envelope = Envelope::message(TypeId::FileSlot(type_index), body)
            .encode()
            .expect("envelope");
        let payload = encode_server_messages(&[&envelope]).expect("payload");
        self.carrier
            .send(channel, reliable, &payload)
            .expect("send");
    }

    /// The datagrams to send to the client now.
    pub fn poll(&mut self, now: u64) -> Vec<Vec<u8>> {
        self.dtls.poll_timer().expect("timer");
        if self.dtls.is_established() {
            for datagram in self.carrier.poll(now).expect("carrier poll") {
                self.dtls.send(&datagram).expect("dtls send");
            }
        }
        self.dtls.take_transmit()
    }
}

/// A made-up login token.
pub fn token() -> LoginToken {
    LoginToken {
        ticket_id: b"ticket".to_vec(),
        signature: b"signature".to_vec(),
        ..LoginToken::default()
    }
}

/// The gateway's answer to an admitted registration.
pub fn authorized() -> RegistrationResponseMsg {
    RegistrationResponseMsg {
        uint32_at_0x8: REGISTRATION_STATUS_AUTHORIZED,
        uint64: 1,
        bytes_at_0x18: b"TOKEN".to_vec(),
        bytes_at_0x38: b"version".to_vec(),
        bytes_at_0x58: REGISTRATION_RESPONSE_OBSERVED_FLAGS,
    }
}

/// A writer into a buffer the test keeps (a ledger the test reads back).
#[derive(Debug, Clone, Default)]
pub struct SharedBuffer(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

impl SharedBuffer {
    /// The bytes written so far.
    pub fn bytes(&self) -> Vec<u8> {
        self.0.lock().expect("buffer").clone()
    }
}

impl std::io::Write for SharedBuffer {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().expect("buffer").extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
