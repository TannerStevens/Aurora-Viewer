//! What the two ends prove to each other before a word of MCP is said: that
//! both read the file only the user can read. The secret itself never
//! crosses the connection, so a program that took over the port of a viewer
//! that is gone learns nothing from a stale file's reader.
//!
//! Three lines of JSON:
//! 1. the viewer: `{"aurora":"agent-link","v":1,"nonce":…}`;
//! 2. the client: `{"nonce":…,"proof":HMAC(secret, "client" both nonces)}`;
//! 3. the viewer: `{"proof":HMAC(secret, "server" both nonces)}`, or
//!    `{"refused":"busy"}` with it when too many assistants are connected.
//!
//! The role is part of what is signed: a proof cannot be sent back as the
//! other side's.

use hmac::{Hmac, KeyInit, Mac};
use serde_json::{Value, json};
use sha2::Sha256;
use std::io;

const BYTES: usize = 32;
/// The version of these three lines.
const VERSION: u64 = 1;
/// The longest of them.
pub const MAX_LINE: usize = 1024;

fn random() -> io::Result<[u8; BYTES]> {
    let mut bytes = [0u8; BYTES];
    getrandom::fill(&mut bytes).map_err(|e| io::Error::other(e.to_string()))?;
    Ok(bytes)
}

fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn from_hex(text: &str) -> Option<[u8; BYTES]> {
    let digits = text.as_bytes();
    if digits.len() != BYTES * 2 {
        return None;
    }
    let mut bytes = [0u8; BYTES];
    for (byte, pair) in bytes.iter_mut().zip(digits.as_chunks::<2>().0) {
        let digit = |d: u8| char::from(d).to_digit(16);
        *byte = (digit(pair[0])? * 16 + digit(pair[1])?) as u8;
    }
    Some(bytes)
}

/// What the discovery file holds: new at each start of the server, never
/// shown nor logged.
#[derive(Clone)]
pub struct Secret([u8; BYTES]);

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(…)")
    }
}

impl Secret {
    pub fn new() -> io::Result<Secret> {
        random().map(Secret)
    }
    pub fn from_hex(text: &str) -> Option<Secret> {
        from_hex(text).map(Secret)
    }
    pub fn to_hex(&self) -> String {
        to_hex(&self.0)
    }

    /// None only for a key HMAC cannot take, which it never says of 32 bytes.
    fn mac(&self, role: Role, server: &[u8; BYTES], client: &[u8; BYTES]) -> Option<Hmac<Sha256>> {
        let mut mac = Hmac::<Sha256>::new_from_slice(&self.0).ok()?;
        mac.update(role.label());
        mac.update(server);
        mac.update(client);
        Some(mac)
    }

    fn prove(&self, role: Role, server: &[u8; BYTES], client: &[u8; BYTES]) -> String {
        self.mac(role, server, client)
            .map(|mac| to_hex(&mac.finalize().into_bytes()))
            .unwrap_or_default()
    }

    /// Compared in constant time.
    fn check(&self, role: Role, server: &[u8; BYTES], client: &[u8; BYTES], proof: &Value) -> bool {
        let given = proof.as_str().and_then(from_hex);
        given.is_some_and(|given| self.mac(role, server, client).is_some_and(|mac| mac.verify_slice(&given).is_ok()))
    }
}

#[derive(Clone, Copy)]
enum Role {
    Client,
    Server,
}

impl Role {
    fn label(self) -> &'static [u8] {
        match self {
            Role::Client => b"aurora agent link 1 client\0",
            Role::Server => b"aurora agent link 1 server\0",
        }
    }
}

/// The viewer's side.
pub struct Challenge {
    nonce: [u8; BYTES],
}

impl Challenge {
    pub fn new() -> io::Result<Challenge> {
        Ok(Challenge { nonce: random()? })
    }

    pub fn line(&self) -> String {
        json!({ "aurora": "agent-link", "v": VERSION, "nonce": to_hex(&self.nonce) }).to_string()
    }

    /// The viewer's last line, once the client has proved itself. None: it
    /// did not.
    pub fn answer(&self, secret: &Secret, line: &str, busy: bool) -> Option<String> {
        let given: Value = serde_json::from_str(line).ok()?;
        let client = from_hex(given.get("nonce")?.as_str()?)?;
        if !secret.check(Role::Client, &self.nonce, &client, given.get("proof")?) {
            return None;
        }
        let mut reply = json!({ "proof": secret.prove(Role::Server, &self.nonce, &client) });
        if busy {
            reply["refused"] = json!("busy");
        }
        Some(reply.to_string())
    }
}

/// What the viewer's last line says to a client.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Accepted,
    /// As many assistants as it takes are connected to this viewer.
    Busy,
    /// Not a viewer that wrote the file.
    NotTheViewer,
}

/// The client's side.
pub struct Answer {
    server: [u8; BYTES],
    client: [u8; BYTES],
}

impl Answer {
    /// Reads the viewer's first line. None: something else is on that port.
    pub fn to(line: &str) -> Option<Answer> {
        let hello: Value = serde_json::from_str(line).ok()?;
        if hello.get("aurora")?.as_str()? != "agent-link" || hello.get("v")?.as_u64()? != VERSION {
            return None;
        }
        Some(Answer {
            server: from_hex(hello.get("nonce")?.as_str()?)?,
            client: random().ok()?,
        })
    }

    pub fn line(&self, secret: &Secret) -> String {
        json!({
            "nonce": to_hex(&self.client),
            "proof": secret.prove(Role::Client, &self.server, &self.client),
        })
        .to_string()
    }

    pub fn verdict(&self, secret: &Secret, line: &str) -> Verdict {
        let Ok(reply) = serde_json::from_str::<Value>(line) else {
            return Verdict::NotTheViewer;
        };
        let proof = reply.get("proof").unwrap_or(&Value::Null);
        if !secret.check(Role::Server, &self.server, &self.client, proof) {
            return Verdict::NotTheViewer;
        }
        match reply.get("refused") {
            None => Verdict::Accepted,
            Some(_) => Verdict::Busy,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_ends_prove_they_read_the_file() {
        let secret = Secret::new().expect("secret");
        let read = Secret::from_hex(&secret.to_hex()).expect("read back");
        let challenge = Challenge::new().expect("challenge");
        let answer = Answer::to(&challenge.line()).expect("answer");
        let last = challenge.answer(&secret, &answer.line(&read), false).expect("proved");
        assert_eq!(answer.verdict(&read, &last), Verdict::Accepted);
        let busy = challenge.answer(&secret, &answer.line(&read), true).expect("proved");
        assert_eq!(answer.verdict(&read, &busy), Verdict::Busy);
    }

    #[test]
    fn the_secret_never_crosses_the_connection() {
        let secret = Secret::new().expect("secret");
        let challenge = Challenge::new().expect("challenge");
        let answer = Answer::to(&challenge.line()).expect("answer");
        let last = challenge.answer(&secret, &answer.line(&secret), false).expect("proved");
        for line in [challenge.line(), answer.line(&secret), last] {
            assert!(!line.contains(&secret.to_hex()));
            assert!(line.len() <= MAX_LINE);
        }
        assert!(!format!("{secret:?}").contains(&secret.to_hex()));
    }

    #[test]
    fn another_secret_proves_nothing_either_way() {
        let (secret, other) = (Secret::new().expect("a"), Secret::new().expect("b"));
        let challenge = Challenge::new().expect("challenge");
        let answer = Answer::to(&challenge.line()).expect("answer");
        assert!(challenge.answer(&secret, &answer.line(&other), false).is_none());
        let forged = challenge.answer(&other, &answer.line(&other), false).expect("its own");
        assert_eq!(answer.verdict(&secret, &forged), Verdict::NotTheViewer);
    }

    #[test]
    fn a_proof_is_good_for_one_role_and_one_connection() {
        let secret = Secret::new().expect("secret");
        let challenge = Challenge::new().expect("challenge");
        let answer = Answer::to(&challenge.line()).expect("answer");
        let line = answer.line(&secret);
        // sent back to the client as the viewer's
        assert_eq!(answer.verdict(&secret, &line), Verdict::NotTheViewer);
        // replayed on another connection
        assert!(Challenge::new().expect("next").answer(&secret, &line, false).is_none());
    }

    #[test]
    fn malformed_lines_are_refused() {
        let secret = Secret::new().expect("secret");
        let challenge = Challenge::new().expect("challenge");
        for line in [
            "",
            "{",
            "null",
            "[]",
            "{}",
            "GET / HTTP/1.1",
            r#"{"nonce":"zz","proof":"zz"}"#,
            r#"{"nonce":1,"proof":2}"#,
        ] {
            assert!(challenge.answer(&secret, line, false).is_none(), "{line}");
            assert!(Answer::to(line).is_none(), "{line}");
            let answer = Answer::to(&challenge.line()).expect("answer");
            assert_eq!(answer.verdict(&secret, line), Verdict::NotTheViewer);
        }
        let newer = challenge.line().replace("\"v\":1", "\"v\":2");
        assert!(Answer::to(&newer).is_none());
        assert!(from_hex(&"é".repeat(32)).is_none());
    }
}
