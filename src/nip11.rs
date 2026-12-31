//! NIP-11: リレーの情報（JSON）

use serde_json::json;
use worker::{Response, Result};

use crate::limits::*;

pub fn response(owner_pubkey: &str, commit: &str) -> Result<Response> {
    let body = json!({
        "name": "relay.rikiyaota.kyoto",
        "description": "A personal relay that stores only its owner's events. Anyone can read.",
        "pubkey": owner_pubkey,
        "supported_nips": [1, 9, 11, 40, 70],
        "software": "https://github.com/RikiyaOta/nostr-relay",
        "version": format!("{}+{commit}", env!("CARGO_PKG_VERSION")),
        "limitation": {
            "max_message_length": MAX_MESSAGE_BYTES,
            "max_subscriptions": MAX_SUBSCRIPTIONS,
            "max_filters": MAX_FILTERS,
            "max_subid_length": MAX_SUBSCRIPTION_ID_CHARS,
            "max_limit": MAX_LIMIT,
            "default_limit": MAX_LIMIT,
            "created_at_upper_limit": MAX_FUTURE_SECONDS,
            "auth_required": false,
            "payment_required": false,
            "restricted_writes": true,
        },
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
