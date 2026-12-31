//! The Model Context Protocol of one connection, without its socket: what a
//! line of the client asks for. It answers by itself what tells nothing of
//! the user (`initialize`, `ping`, `tools/list`), so that an assistant starts
//! at once; a tool call goes to the viewer, which says when the user has not
//! accepted the connection yet. The relay (`shim`) reads its client with the
//! same code, and so says the same without a viewer.

use aurora_json_rpc::rpc::{self, Decoded, Incoming, RpcError};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde_json::{Value, json};

/// The protocol versions served, newest first. 2025-03-26 is left out: it
/// makes a server take batches, which this one refuses.
pub const VERSIONS: [&str; 3] = ["2025-11-25", "2025-06-18", "2024-11-05"];
/// The longest name kept of a client.
const MAX_NAME: usize = 256;

/// What does not change while the server runs.
#[derive(Debug, Clone)]
pub struct About {
    pub version: String,
    /// What the assistant is told once, at the start.
    pub instructions: &'static str,
    /// The `tools` array of `tools/list`.
    pub tools: Value,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    Nothing,
    Reply(String),
    /// The client said who it is: the reply, and the name to show the user.
    Open {
        client: String,
        reply: String,
    },
    Call {
        id: Value,
        tool: String,
        arguments: Value,
    },
    /// The client gave up on a request.
    Cancel(Value),
}

#[derive(Debug, Default)]
pub struct Protocol {
    open: bool,
}

impl Protocol {
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Never panics, whatever the line.
    pub fn read(&mut self, about: &About, line: &str) -> Action {
        match rpc::decode(line) {
            Decoded::Message(Incoming::Request { id, method, params }) => self.request(about, id, &method, params),
            Decoded::Message(Incoming::Notification { method, params }) => match method.as_str() {
                "notifications/cancelled" => params.get("requestId").map_or(Action::Nothing, |id| Action::Cancel(id.clone())),
                _ => Action::Nothing,
            },
            // the server asks the client nothing
            Decoded::Message(Incoming::Response { .. }) => Action::Nothing,
            Decoded::Reply(why) => Action::Reply(rpc::error(&Value::Null, &why)),
            Decoded::Ignored => malformed(line),
        }
    }

    fn request(&mut self, about: &About, id: Value, method: &str, params: Value) -> Action {
        let refuse = |why: RpcError| Action::Reply(rpc::error(&id, &why));
        if id.is_null() {
            return refuse(RpcError::invalid_request("The id is null"));
        }
        match method {
            "ping" => Action::Reply(rpc::response(&id, json!({}))),
            "initialize" if self.open => refuse(RpcError::invalid_request("Already initialized")),
            "initialize" => {
                self.open = true;
                let asked = params.get("protocolVersion").and_then(Value::as_str);
                let version = VERSIONS.iter().find(|v| Some(**v) == asked).unwrap_or(&VERSIONS[0]);
                let name = params.pointer("/clientInfo/name").and_then(Value::as_str).unwrap_or_default();
                Action::Open {
                    client: rpc::truncate(name, MAX_NAME).to_owned(),
                    reply: rpc::response(
                        &id,
                        json!({
                            "protocolVersion": version,
                            "capabilities": { "tools": { "listChanged": false } },
                            "serverInfo": { "name": "aurora-viewer", "version": about.version },
                            "instructions": about.instructions,
                        }),
                    ),
                }
            }
            _ if !self.open => refuse(RpcError::invalid_request("Not initialized")),
            "tools/list" => Action::Reply(rpc::response(&id, json!({ "tools": about.tools }))),
            "tools/call" => call(id, params),
            _ => refuse(RpcError::method_not_found(method)),
        }
    }
}

fn call(id: Value, params: Value) -> Action {
    let Value::Object(mut params) = params else {
        return Action::Reply(rpc::error(&id, &RpcError::invalid_params("`name` is missing")));
    };
    let Some(Value::String(tool)) = params.remove("name") else {
        return Action::Reply(rpc::error(&id, &RpcError::invalid_params("`name` is missing")));
    };
    let arguments = params.remove("arguments").unwrap_or_else(|| json!({}));
    Action::Call { id, tool, arguments }
}

/// JSON that is no message of the protocol. A client that waits for its id
/// is told; one that sent an odd answer is not.
fn malformed(line: &str) -> Action {
    let value: Value = serde_json::from_str(line).unwrap_or_default();
    if value.is_object() && value.get("method").is_none() && (value.get("result").is_some() || value.get("error").is_some()) {
        return Action::Nothing;
    }
    Action::Reply(rpc::error(&id_in(&value), &RpcError::invalid_request("")))
}

fn id_in(value: &Value) -> Value {
    let id = value.get("id").filter(|id| id.is_string() || id.is_number());
    id.cloned().unwrap_or(Value::Null)
}

/// The id of a message, for an answer to one that is not read further; null
/// when it has none.
pub fn id_of(line: &str) -> Value {
    id_in(&serde_json::from_str(line).unwrap_or_default())
}

/// A picture of an answer, as the file it is.
#[derive(Clone, PartialEq, Eq)]
pub struct Image {
    pub mime: &'static str,
    pub data: Vec<u8>,
}

impl std::fmt::Debug for Image {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Image({}, {} bytes)", self.mime, self.data.len())
    }
}

/// The answer of a tool: a text block, then one image block for each picture,
/// in their order. One that failed or was refused is a result too, so that
/// the assistant reads why.
pub fn tool_result(id: &Value, body: &Value, images: &[Image], is_error: bool) -> String {
    let mut content = vec![json!({ "type": "text", "text": body.to_string() })];
    content.extend(
        images
            .iter()
            .map(|image| json!({ "type": "image", "data": BASE64.encode(&image.data), "mimeType": image.mime })),
    );
    rpc::response(id, json!({ "content": content, "isError": is_error }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn about() -> About {
        About {
            version: "1.2.3".into(),
            instructions: "Read this.",
            tools: json!([{ "name": "viewer_status" }]),
        }
    }

    fn reply(action: Action) -> Value {
        match action {
            Action::Reply(text) | Action::Open { reply: text, .. } => serde_json::from_str(&text).expect("json"),
            other => panic!("no reply: {other:?}"),
        }
    }

    fn opened() -> Protocol {
        let mut protocol = Protocol::default();
        protocol.read(&about(), r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#);
        protocol
    }

    #[test]
    fn a_client_starts_and_lists_the_tools() {
        let mut protocol = Protocol::default();
        let action = protocol.read(
            &about(),
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","clientInfo":{"name":"Assistant","version":"9"}}}"#,
        );
        assert!(matches!(&action, Action::Open { client, .. } if client == "Assistant"));
        let result = &reply(action)["result"];
        assert_eq!(result["protocolVersion"], "2025-06-18");
        assert_eq!(result["instructions"], "Read this.");
        assert_eq!(
            protocol.read(&about(), r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#),
            Action::Nothing
        );
        let tools = reply(protocol.read(&about(), r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#));
        assert_eq!(tools["result"]["tools"][0]["name"], "viewer_status");
    }

    #[test]
    fn a_version_that_is_not_served_gets_the_newest() {
        for asked in ["2025-03-26", "1999-01-01", ""] {
            let line = json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": { "protocolVersion": asked } }).to_string();
            let result = reply(Protocol::default().read(&about(), &line));
            assert_eq!(result["result"]["protocolVersion"], VERSIONS[0]);
        }
    }

    #[test]
    fn nothing_but_a_ping_comes_before_initialize() {
        let mut protocol = Protocol::default();
        let ping = reply(protocol.read(&about(), r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#));
        assert_eq!(ping["result"], json!({}));
        for method in ["tools/list", "tools/call", "resources/list"] {
            let line = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": { "name": "x" } }).to_string();
            assert_eq!(reply(protocol.read(&about(), &line))["error"]["code"], rpc::code::INVALID_REQUEST);
        }
        assert!(!protocol.is_open());
    }

    #[test]
    fn it_opens_once() {
        let mut protocol = opened();
        let again = protocol.read(&about(), r#"{"jsonrpc":"2.0","id":2,"method":"initialize"}"#);
        assert_eq!(reply(again)["error"]["code"], rpc::code::INVALID_REQUEST);
    }

    #[test]
    fn a_call_goes_to_the_viewer() {
        let mut protocol = opened();
        assert_eq!(
            protocol.read(
                &about(),
                r#"{"jsonrpc":"2.0","id":"a","method":"tools/call","params":{"name":"viewer_status"}}"#
            ),
            Action::Call {
                id: json!("a"),
                tool: "viewer_status".into(),
                arguments: json!({})
            }
        );
        for params in ["null", "[]", "{}", r#"{"name":1}"#] {
            let line = format!(r#"{{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{params}}}"#);
            assert_eq!(
                reply(protocol.read(&about(), &line))["error"]["code"],
                rpc::code::INVALID_PARAMS,
                "{params}"
            );
        }
        assert_eq!(
            protocol.read(
                &about(),
                r#"{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":"a"}}"#
            ),
            Action::Cancel(json!("a"))
        );
    }

    #[test]
    fn a_malformed_message_is_answered() {
        let mut protocol = opened();
        let id = |line: &str, protocol: &mut Protocol| {
            let reply = reply(protocol.read(&about(), line));
            assert!(reply["error"]["code"].is_i64(), "{line}");
            reply["id"].clone()
        };
        assert_eq!(id("{", &mut protocol), Value::Null);
        assert_eq!(id("[]", &mut protocol), Value::Null);
        assert_eq!(id("7", &mut protocol), Value::Null);
        assert_eq!(id(r#"{"id":5,"method":"ping"}"#, &mut protocol), json!(5));
        assert_eq!(
            id(r#"{"jsonrpc":"2.0","id":6,"method":"ping","params":"x"}"#, &mut protocol),
            json!(6)
        );
        assert_eq!(id(r#"{"jsonrpc":"2.0","id":{"a":1},"method":"ping"}"#, &mut protocol), Value::Null);
        assert_eq!(id(r#"{"jsonrpc":"2.0","id":null,"method":"ping"}"#, &mut protocol), Value::Null);
        assert_eq!(protocol.read(&about(), r#"{"jsonrpc":"1.0","id":1,"result":{}}"#), Action::Nothing);
    }

    #[test]
    fn a_refusal_is_a_result_the_assistant_reads() {
        let text = tool_result(&json!(4), &json!({ "refused": "x" }), &[], true);
        let value: Value = serde_json::from_str(&text).expect("json");
        assert_eq!(value["result"]["isError"], true);
        assert_eq!(value["result"]["content"][0]["text"], r#"{"refused":"x"}"#);
        assert_eq!(value["result"]["content"].as_array().map(Vec::len), Some(1));
    }

    #[test]
    fn pictures_follow_the_text_in_their_order() {
        let image = |data: &[u8]| Image {
            mime: "image/jpeg",
            data: data.to_vec(),
        };
        let text = tool_result(&json!(4), &json!({}), &[image(b"one"), image(&[0xff, 0xd8, 0xff])], false);
        let value: Value = serde_json::from_str(&text).expect("json");
        assert_eq!(
            value["result"],
            json!({ "content": [
                { "type": "text", "text": "{}" },
                { "type": "image", "data": "b25l", "mimeType": "image/jpeg" },
                { "type": "image", "data": "/9j/", "mimeType": "image/jpeg" },
            ], "isError": false })
        );
    }
}
