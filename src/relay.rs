//! リレー本体の Durable Object。
//! 今は署名を検証して応答するだけで、イベントはまだ保存しない。

use nostr::prelude::*;
use serde_json::{Value, json};
use worker::{
    DurableObject, Env, Request, Response, Result, State, WebSocket, WebSocketIncomingMessage,
    WebSocketPair, durable_object,
};

/// クラス名を変えると、保存したイベントが消えるか見えなくなる（AGENTS.md）
#[durable_object]
pub struct Relay {
    state: State,
}

impl DurableObject for Relay {
    fn new(state: State, _env: Env) -> Self {
        Self { state }
    }

    async fn fetch(&self, _req: Request) -> Result<Response> {
        let pair = WebSocketPair::new()?;
        self.state.accept_web_socket(&pair.server);
        Response::from_websocket(pair.client)
    }

    async fn websocket_message(
        &self,
        ws: WebSocket,
        message: WebSocketIncomingMessage,
    ) -> Result<()> {
        let reply = match message {
            WebSocketIncomingMessage::String(text) => reply(&text),
            WebSocketIncomingMessage::Binary(_) => notice("binary messages are not supported"),
        };
        ws.send_with_str(reply.to_string())
    }

    async fn websocket_close(
        &self,
        _ws: WebSocket,
        _code: usize,
        _reason: String,
        _was_clean: bool,
    ) -> Result<()> {
        Ok(())
    }

    async fn websocket_error(&self, _ws: WebSocket, _error: worker::Error) -> Result<()> {
        Ok(())
    }
}

fn notice(message: &str) -> Value {
    json!(["NOTICE", message])
}

fn reply(text: &str) -> Value {
    let Ok(Value::Array(message)) = serde_json::from_str(text) else {
        return notice("invalid: not a JSON array");
    };
    match message.as_slice() {
        [Value::String(kind), event] if kind == "EVENT" => {
            let id = event["id"].as_str().unwrap_or_default();
            let valid = Event::from_json(event.to_string()).is_ok_and(|e| e.verify().is_ok());
            let reason = if valid {
                "error: this relay does not store events yet"
            } else {
                "invalid: bad event id or signature"
            };
            json!(["OK", id, false, reason])
        }
        _ => notice("error: this relay is under construction"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;


    fn reason(event: &Value) -> String {
        reply(&json!(["EVENT", event]).to_string())[3]
            .as_str()
            .unwrap()
            .to_owned()
    }

    #[test]
    fn verifies_signature() {
        let event = EventBuilder::new(Kind::TextNote, "hello")
            .finalize(&Keys::generate())
            .unwrap();
        let mut value: Value = serde_json::from_str(&event.as_json()).unwrap();
        assert!(reason(&value).starts_with("error:"));
        value["content"] = json!("tampered");
        assert!(reason(&value).starts_with("invalid:"));
    }
}
