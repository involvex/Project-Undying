// SPDX-License-Identifier: GPL-3.0-or-later
//! Owner tool: make a signing key, print its public half, or sign a patch description.

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use nw_client_patch::builder::{build, keygen, parse_description, public_key_of, read_key};
use nw_client_patch::seal;

#[derive(Parser)]
#[command(name = "nw-client-patch", about = "Sign client interface patches.")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Writes a new private key. Refuses to overwrite.
    Keygen {
        /// Where to write the key.
        path: PathBuf,
    },
    /// Prints the public key as 64 hex digits.
    PublicKey {
        /// The key file from `keygen`.
        path: PathBuf,
    },
    /// Builds and signs a bundle from a patch description and the player's assets folder.
    Sign {
        /// Patch description (TOML).
        description: PathBuf,
        /// The game `assets` folder.
        assets: PathBuf,
        /// The key file from `keygen`.
        key: PathBuf,
        /// Where to write the signed bundle JSON.
        out: PathBuf,
    },
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), String> {
    match Cli::parse().command {
        Command::Keygen { path } => {
            let public = keygen(&path).map_err(|error| error.to_string())?;
            println!("{}", hex_of(&public));
            Ok(())
        }
        Command::PublicKey { path } => {
            let pkcs8 = read_key(&path).map_err(|error| error.to_string())?;
            let public = public_key_of(&pkcs8)?;
            println!("{}", hex_of(&public));
            Ok(())
        }
        Command::Sign {
            description,
            assets,
            key,
            out,
        } => {
            let text = std::fs::read_to_string(&description).map_err(|error| error.to_string())?;
            let parsed = parse_description(&text).map_err(|error| error.to_string())?;
            let (manifest, notes) = build(&parsed, &assets).map_err(|error| error.to_string())?;
            for note in notes {
                eprintln!("{note}");
            }
            let pkcs8 = read_key(&key).map_err(|error| error.to_string())?;
            let bundle = seal(&manifest, &pkcs8).map_err(|error| error.to_string())?;
            std::fs::write(&out, bundle).map_err(|error| error.to_string())?;
            let serial_path = out.with_extension("serial");
            std::fs::write(&serial_path, format!("{}\n", manifest.serial))
                .map_err(|error| error.to_string())?;
            println!("wrote {} serial {}", out.display(), manifest.serial);
            Ok(())
        }
    }
}

fn hex_of(public: &[u8; 32]) -> String {
    public.iter().map(|byte| format!("{byte:02x}")).collect()
}
