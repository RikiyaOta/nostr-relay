//! NIP-11: リレーの情報（JSON）

use serde_json::json;
use worker::{Response, Result};

pub fn response(owner_pubkey: &str) -> Result<Response> {
    let body = json!({
        "name": "relay.rikiyaota.kyoto",
        "description": "A personal relay that stores only its owner's events. Anyone can read.",
        "pubkey": owner_pubkey,
        "supported_nips": [11],
        "software": "https://github.com/RikiyaOta/nostr-relay",
        "version": env!("CARGO_PKG_VERSION"),
        "limitation": { "restricted_writes": true },
    });
    let response = Response::ok(body.to_string())?;
    response
        .headers()
        .set("Content-Type", "application/nostr+json")?;
    with_cors(response)
}

pub fn with_cors(response: Response) -> Result<Response> {
    let headers = response.headers();
    headers.set("Access-Control-Allow-Origin", "*")?;
    headers.set("Access-Control-Allow-Headers", "*")?;
    headers.set("Access-Control-Allow-Methods", "GET, OPTIONS")?;
    Ok(response)
}
