//! 自分専用の Nostr リレー。Cloudflare に依存する入口（Worker）だけをここに置く。

mod event;
mod filter;
mod limits;
mod nip11;
mod relay;
mod status;
mod store;
mod subscription;

use worker::{Context, Env, Method, Request, Response, Result, event};

/// リレーの Durable Object。1個だけ使う。
/// 名前を変えると、保存したイベントが見えなくなる（AGENTS.md）
const RELAY_BINDING: &str = "RELAY";
const RELAY_OBJECT: &str = "main";
const LOCATION_HINT: &str = "apac";

const GUIDE: &str =
    "rikiyaota's personal Nostr relay. Connect with a Nostr client: wss://relay.rikiyaota.kyoto\n";

#[event(fetch)]
async fn fetch(req: Request, env: Env, _ctx: Context) -> Result<Response> {
    if req.path() != "/" {
        return Response::error("not found", 404);
    }
    if header(&req, "Upgrade")?.eq_ignore_ascii_case("websocket") {
        let stub = env
            .durable_object(RELAY_BINDING)?
            .get_by_name_with_location_hint(RELAY_OBJECT, LOCATION_HINT)?;
        return stub.fetch_with_request(req).await;
    }
    if req.method() == Method::Options {
        return nip11::with_cors(Response::empty()?.with_status(204));
    }
    if header(&req, "Accept")?.contains("application/nostr+json") {
        return nip11::response(
            &env.var("OWNER_PUBKEY")?.to_string(),
            &env.var("COMMIT")?.to_string(),
        );
    }
    Response::ok(GUIDE)
}

fn header(req: &Request, name: &str) -> Result<String> {
    Ok(req.headers().get(name)?.unwrap_or_default())
}
