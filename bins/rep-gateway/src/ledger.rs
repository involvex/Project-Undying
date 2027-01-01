// SPDX-License-Identifier: AGPL-3.0-or-later
//! The client ledgers (light client bot plan, step 2): with `client_ledger_dir` set, each
//! connection writes its plain carrier datagrams to its own capture ledger, in the `nw-capture`
//! format of the retail ledgers. The client's datagrams are written after DTLS decryption, the
//! gateway's before DTLS encryption, as a client writes its own ledger
//! (`nw_rep_client::rep::RepClient::with_ledger`). The ledger only writes what passes: it changes
//! no datagram and no step of the connection. Off by default.
//!
//! The record context is the connection id, so `retail-bot census` and the capture tools read
//! the file as one connection, `<connection id>:0`.

use std::fs::OpenOptions;
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use nw_capture::LedgerWriter;
use nw_common::time::unix_ms;

/// The end of every client ledger file name.
pub const LEDGER_FILE_SUFFIX: &str = ".ledger.bin";

/// Where a connection's ledger goes.
pub type LedgerOut = Box<dyn Write + Send>;

/// The ledger of one connection.
pub struct ConnectionLedger {
    writer: LedgerWriter<LedgerOut>,
    context: u64,
}

impl ConnectionLedger {
    /// A ledger into `out` whose records carry `context`.
    pub fn new(context: u64, out: LedgerOut) -> Self {
        Self {
            writer: LedgerWriter::new(out),
            context,
        }
    }

    /// Writes one plain carrier datagram with the time now.
    ///
    /// # Errors
    ///
    /// Returns the write error.
    pub fn record(&mut self, direction: u32, datagram: &[u8]) -> io::Result<()> {
        self.writer
            .record(unix_ms(), direction, self.context, datagram)
    }

    /// Writes out what is buffered.
    ///
    /// # Errors
    ///
    /// Returns the flush error.
    pub fn flush(&mut self) -> io::Result<()> {
        self.writer.flush()
    }
}

/// The folder of the client ledgers; each worker has a copy.
#[derive(Debug, Clone)]
pub struct ClientLedgers {
    dir: Arc<PathBuf>,
}

impl ClientLedgers {
    /// The ledgers in `dir`; the folder is made when it is missing.
    ///
    /// # Errors
    ///
    /// Returns the error of making the folder.
    pub fn create(dir: &Path) -> io::Result<Self> {
        std::fs::create_dir_all(dir)?;
        Ok(Self {
            dir: Arc::new(dir.to_path_buf()),
        })
    }

    /// The file of `connection` that starts at `start_ms`: `<start_ms>-<connection>.ledger.bin`,
    /// so a folder listing is in time order.
    pub fn path_of(&self, connection: u64, start_ms: u64) -> PathBuf {
        self.dir
            .join(format!("{start_ms}-{connection}{LEDGER_FILE_SUFFIX}"))
    }

    /// A new ledger for `connection`. A file that cannot be made is logged and the connection
    /// goes on with no ledger.
    pub fn open(&self, connection: u64) -> Option<ConnectionLedger> {
        let path = self.path_of(connection, unix_ms());
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => {
                tracing::info!(connection, path = %path.display(), "client ledger started");
                Some(ConnectionLedger::new(
                    connection,
                    Box::new(BufWriter::new(file)),
                ))
            }
            Err(error) => {
                tracing::warn!(connection, path = %path.display(), %error, "no client ledger");
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use nw_capture::{CLIENT_TO_SERVER, SERVER_TO_CLIENT, parse_ledger};

    use super::*;

    const CONNECTION: u64 = 42;
    const START_MS: u64 = 1_792_695_960_990;
    const CLIENT_DATAGRAM: [u8; 3] = [1, 2, 3];
    const SERVER_DATAGRAM: [u8; 2] = [4, 5];

    #[test]
    fn a_connection_ledger_file_reads_back_with_its_context() {
        let dir = tempfile::tempdir().expect("dir");
        let ledgers = ClientLedgers::create(&dir.path().join("client-ledgers")).expect("create");
        let mut ledger = ledgers.open(CONNECTION).expect("ledger");
        ledger
            .record(CLIENT_TO_SERVER, &CLIENT_DATAGRAM)
            .expect("client record");
        ledger
            .record(SERVER_TO_CLIENT, &SERVER_DATAGRAM)
            .expect("server record");
        ledger.flush().expect("flush");
        let files: Vec<PathBuf> = std::fs::read_dir(dir.path().join("client-ledgers"))
            .expect("list")
            .map(|entry| entry.expect("entry").path())
            .collect();
        assert_eq!(files.len(), 1);
        let name = files[0].file_name().expect("name").to_string_lossy();
        assert!(name.ends_with(&format!("-{CONNECTION}{LEDGER_FILE_SUFFIX}")));
        let bytes = std::fs::read(&files[0]).expect("read");
        let records = parse_ledger(&bytes).expect("parse");
        let read: Vec<(u32, u64, &[u8])> = records
            .iter()
            .map(|record| (record.direction, record.context, record.datagram))
            .collect();
        assert_eq!(
            read,
            vec![
                (CLIENT_TO_SERVER, CONNECTION, &CLIENT_DATAGRAM[..]),
                (SERVER_TO_CLIENT, CONNECTION, &SERVER_DATAGRAM[..]),
            ]
        );
        assert!(records.iter().all(|record| record.time_ms >= START_MS));
    }

    #[test]
    fn a_file_name_is_its_start_and_connection() {
        let ledgers = ClientLedgers {
            dir: Arc::new(PathBuf::from("ledgers")),
        };
        assert_eq!(
            ledgers.path_of(CONNECTION, START_MS),
            Path::new("ledgers").join(format!("{START_MS}-{CONNECTION}{LEDGER_FILE_SUFFIX}"))
        );
    }

    #[test]
    fn a_taken_file_name_gives_no_ledger() {
        let dir = tempfile::tempdir().expect("dir");
        let blocked = dir.path().join("not-a-folder");
        std::fs::write(&blocked, b"file").expect("file");
        let ledgers = ClientLedgers {
            dir: Arc::new(blocked),
        };
        assert!(ledgers.open(CONNECTION).is_none());
    }
}
