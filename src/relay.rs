//! リレー本体の Durable Object。WebSocket を Hibernation API で受け、メッセージを処理する。
//!
//! ログに出してよいのは id、kind、件数、エラーの種類まで。content と接続元 IP は出さない。

use std::cell::RefCell;
use std::collections::HashMap;

use serde_json::{Value, json};
use worker::{
    Date, DurableObject, Env, Request, Response, Result, State, WebSocket,
    WebSocketIncomingMessage, WebSocketPair, console_error, console_log, durable_object, js_sys,
};

use crate::event::Event;
use crate::filter::Filter;
use crate::limits::*;
use crate::store::{Saved, Store};
use crate::subscription::{Connection, RateLimit, Subscription};

/// クラス名を変えると、保存したイベントが消えるか見えなくなる（AGENTS.md）
#[durable_object]
pub struct Relay {
    state: State,
    store: Store,
    owner: String,
    rate_limits: RefCell<HashMap<u64, RateLimit>>,
}

impl DurableObject for Relay {
    fn new(state: State, env: Env) -> Self {
        // 失敗したら動かさない。壊れた状態で書き込みを受けないため
        let store = Store::open(state.storage()).expect("スキーマの準備に失敗した");
        let owner = env.var("OWNER_PUBKEY").expect("OWNER_PUBKEY がない");
        let relay = Self {
            store,
            owner: owner.to_string(),
            rate_limits: RefCell::default(),
            state,
        };
        let connections: Vec<_> = relay.connections().collect();
        console_log!(
            "start: connections={} subscriptions={}",
            connections.len(),
            connections
                .iter()
                .map(|(_, c)| c.subscriptions.len())
                .sum::<usize>()
        );
        relay
    }

    async fn fetch(&self, _req: Request) -> Result<Response> {
        if self.state.get_websockets().len() >= MAX_CONNECTIONS {
            return Response::error("too many connections", 503);
        }
        let pair = WebSocketPair::new()?;
        self.state.accept_web_socket(&pair.server);
        let connection = Connection {
            id: (js_sys::Math::random() * (1u64 << 53) as f64) as u64,
            ..Connection::default()
        };
        store_connection(&pair.server, &connection)?;
        Response::from_websocket(pair.client)
    }

    async fn websocket_message(
        &self,
        ws: WebSocket,
        message: WebSocketIncomingMessage,
    ) -> Result<()> {
        let connection = load_connection(&ws);
        let allowed = self.allow(connection.id);
        match message {
            WebSocketIncomingMessage::String(text) if text.len() > MAX_MESSAGE_BYTES => {
                send(&ws, &notice("invalid: message is too large"));
            }
            WebSocketIncomingMessage::String(text) => match serde_json::from_str(&text) {
                Ok(Value::Array(message)) => self.handle(&ws, connection, &message, allowed),
                _ => send(&ws, &notice("invalid: message is not a JSON array")),
            },
            WebSocketIncomingMessage::Binary(_) => {
                send(&ws, &notice("invalid: binary messages are not supported"));
            }
        }
        Ok(())
    }

    async fn websocket_close(
        &self,
        ws: WebSocket,
        _code: usize,
        _reason: String,
        _was_clean: bool,
    ) -> Result<()> {
        self.forget(&ws);
        Ok(())
    }

    async fn websocket_error(&self, ws: WebSocket, _error: worker::Error) -> Result<()> {
        self.forget(&ws);
        Ok(())
    }
}

impl Relay {
    fn connections(&self) -> impl Iterator<Item = (WebSocket, Connection)> {
        self.state.get_websockets().into_iter().map(|ws| {
            let connection = load_connection(&ws);
            (ws, connection)
        })
    }

    fn allow(&self, connection_id: u64) -> bool {
        let now = Date::now().as_millis() as f64;
        self.rate_limits
            .borrow_mut()
            .entry(connection_id)
            .or_insert_with(|| RateLimit::new(now))
            .allow(now)
    }

    fn forget(&self, ws: &WebSocket) {
        self.rate_limits
            .borrow_mut()
            .remove(&load_connection(ws).id);
    }

    fn handle(&self, ws: &WebSocket, connection: Connection, message: &[Value], allowed: bool) {
        const RATE_LIMITED: &str = "rate-limited: slow down";
        match message {
            [Value::String(kind), event] if kind == "EVENT" => {
                let id = event["id"].as_str().unwrap_or_default();
                let result = if allowed {
                    self.on_event(event)
                } else {
                    Err(RATE_LIMITED)
                };
                let (ok, reason) = match &result {
                    Ok((_, reason)) => (true, *reason),
                    Err(reason) => (false, *reason),
                };
                send(ws, &json!(["OK", id, ok, reason]).to_string());
                if let Ok((Some(event), _)) = &result {
                    self.broadcast(event);
                }
            }
            [Value::String(kind), Value::String(id), filters @ ..] if kind == "REQ" => {
                let result = if allowed {
                    self.on_req(ws, connection, id, filters)
                } else {
                    Err(RATE_LIMITED.to_owned())
                };
                if let Err(reason) = result {
                    send(ws, &json!(["CLOSED", id, reason]).to_string());
                }
            }
            [Value::String(kind), Value::String(id)] if kind == "CLOSE" => {
                // 頻度の上限を超えていても、購読を減らす CLOSE は受ける
                let mut connection = connection;
                connection.remove(id);
                if let Err(error) = store_connection(ws, &connection) {
                    console_error!("close failed: {error}");
                }
            }
            _ if !allowed => send(ws, &notice(RATE_LIMITED)),
            _ => send(ws, &notice("invalid: unknown or malformed message")),
        }
    }

    /// 受け入れたら、（購読者に配信するイベント, 理由）を返す
    fn on_event(
        &self,
        value: &Value,
    ) -> std::result::Result<(Option<Event>, &'static str), &'static str> {
        let event = Event::parse(value)?;
        let now = now();
        event.check(&self.owner, now)?;
        if event.is_ephemeral() {
            return Ok((Some(event), ""));
        }
        match self.store.save(&event, now) {
            Ok(Saved::Duplicate) => Ok((None, "duplicate: already have this event")),
            Ok(Saved::New { active }) => Ok((active.then_some(event), "")),
            Err(error) => {
                console_error!("save failed: id={} kind={}: {error}", event.id, event.kind);
                Err("error: could not save the event")
            }
        }
    }

    /// 保存済みのイベントと EOSE を送り、購読を attachment に保存する。
    /// Err は、購読を閉じる理由（CLOSED で送る）
    fn on_req(
        &self,
        ws: &WebSocket,
        mut connection: Connection,
        id: &str,
        filters: &[Value],
    ) -> std::result::Result<(), String> {
        // 同じ ID の REQ は、失敗したときも前の購読を置き換える（CLOSED を受けたクライアントと状態を合わせる）
        let before = connection.subscriptions.len();
        connection.remove(id);
        if connection.subscriptions.len() != before {
            store_connection(ws, &connection).map_err(internal_error)?;
        }

        if id.is_empty() || id.chars().count() > MAX_SUBSCRIPTION_ID_CHARS {
            return Err("invalid: subscription id must be 1 to 64 characters".into());
        }
        if filters.is_empty() || filters.len() > MAX_FILTERS {
            return Err(format!("invalid: 1 to {MAX_FILTERS} filters are allowed"));
        }
        if connection.subscriptions.len() >= MAX_SUBSCRIPTIONS {
            return Err(format!(
                "error: too many subscriptions (max {MAX_SUBSCRIPTIONS})"
            ));
        }
        let mut parsed = Vec::new();
        for filter in filters {
            parsed.extend(Filter::parse(filter, &self.owner)?);
        }

        for row in self.store.query(&parsed, now()).map_err(internal_error)? {
            send(ws, &event_message(id, &row.raw));
        }
        send(ws, &json!(["EOSE", id]).to_string());

        connection.subscriptions.push(Subscription {
            id: id.to_owned(),
            filters: parsed,
        });
        store_connection(ws, &connection).map_err(|_| "error: subscription too large".into())
    }

    fn broadcast(&self, event: &Event) {
        let raw = event.to_json();
        for (ws, connection) in self.connections() {
            for id in connection.matching(event) {
                send(&ws, &event_message(id, &raw));
            }
        }
    }
}

fn now() -> u64 {
    Date::now().as_millis() / 1000
}

fn notice(message: &str) -> String {
    json!(["NOTICE", message]).to_string()
}

/// 保存した JSON を、読み直さずにそのまま入れる
fn event_message(subscription_id: &str, raw: &str) -> String {
    format!(r#"["EVENT",{},{raw}]"#, json!(subscription_id))
}

fn internal_error(error: worker::Error) -> String {
    console_error!("req failed: {error}");
    "error: could not read events".into()
}

/// 相手がもう切断していることがあるので、送れなくても続ける
fn send(ws: &WebSocket, message: &str) {
    let _ = ws.send_with_str(message);
}

fn load_connection(ws: &WebSocket) -> Connection {
    ws.deserialize_attachment::<String>()
        .ok()
        .flatten()
        .and_then(|json| serde_json::from_str(&json).ok())
        .unwrap_or_default()
}

fn store_connection(ws: &WebSocket, connection: &Connection) -> Result<()> {
    let json = connection
        .to_attachment()
        .ok_or_else(|| worker::Error::from("attachment is too large"))?;
    ws.serialize_attachment(json)
}
