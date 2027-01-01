// SPDX-License-Identifier: AGPL-3.0-or-later
//! `GET /launcher/client-patch`: the signed interface bundle. A missing file is 404. A serial
//! lower than the last one this server published is refused, so a rolled-back file cannot
//! downgrade launchers that already applied a newer serial.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::extract::State;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;

/// Path of the launcher route.
pub const CLIENT_PATCH_PATH: &str = "/launcher/client-patch";

/// Bundle file and the serial floor kept next to it.
#[derive(Clone)]
pub struct ClientPatchState {
    bundle: PathBuf,
    published_serial: Arc<Mutex<u64>>,
}

/// Router for the bundle, or an empty router when no path is configured.
pub fn client_patch_router(bundle: Option<PathBuf>) -> Router {
    let Some(bundle) = bundle else {
        return Router::new();
    };
    let published = read_serial(&serial_path(&bundle)).unwrap_or(0);
    Router::new()
        .route(CLIENT_PATCH_PATH, get(serve_bundle))
        .with_state(ClientPatchState {
            bundle,
            published_serial: Arc::new(Mutex::new(published)),
        })
}

async fn serve_bundle(State(state): State<ClientPatchState>) -> Response {
    let bytes = match std::fs::read(&state.bundle) {
        Ok(bytes) => bytes,
        Err(_) => return StatusCode::NOT_FOUND.into_response(),
    };
    let serial = read_serial(&state.bundle.with_extension("serial")).unwrap_or(0);
    let mut published = state
        .published_serial
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    if serial > 0 && serial < *published {
        tracing::warn!(
            serial,
            published = *published,
            "client-patch serial went backwards; refusing the bundle"
        );
        return StatusCode::NOT_FOUND.into_response();
    }
    if serial > *published {
        *published = serial;
        let _ = std::fs::write(serial_path(&state.bundle), format!("{serial}\n"));
    }
    ([(header::CONTENT_TYPE, "application/json")], bytes).into_response()
}

fn serial_path(bundle: &Path) -> PathBuf {
    bundle.with_extension("published-serial")
}

fn read_serial(path: &Path) -> Option<u64> {
    std::fs::read_to_string(path).ok()?.trim().parse().ok()
}
