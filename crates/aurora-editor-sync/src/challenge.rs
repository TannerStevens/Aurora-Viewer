// Original copyright notices of the code this file ports or follows, from the
// Second Life viewer and Firestorm sources (indra/):
//   llcommon/llfile.cpp, llcommon/llfile.h, newview/llscripteditorws.cpp
//     Copyright (C) 2010-2025, Linden Research, Inc.
//     originally LGPL 2.1 only
// Firestorm's changes to these sources: Copyright (C) The Phoenix Firestorm
// Project, Inc. Translated to Rust and modified by the Aurora Viewer
// contributors from October 2026 on (dates in the Git history). LGPL 2.1 code
// is distributed here under GPL-3.0-or-later.
// See NOTICE.md.

//! What a client proves itself with: a secret written to a new file only the
//! user can read. The client is told the file's path and answers with what
//! it says; a program of another account of the computer, or a web page,
//! cannot read it.
//!
//! Port of LLScriptEditorWSConnection::writeChallenge / writeUserOnlyFile
//! (indra/newview/llscripteditorws.cpp, originally LGPL 2.1): 128 random
//! bits from the system's generator, written as a UUID to
//! `sl_script_challenge_<random id>.tmp` in the temp folder, created new
//! (never over an existing file or through a link), readable by the user
//! alone (Windows: a protected DACL with the user's SID only; elsewhere
//! 0600), and removed once answered, whatever the answer. The answer is
//! compared in constant time (stricter).

pub use aurora_json_rpc::private_files::{create_user_only, create_user_only_dir};
use serde_json::Value;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use uuid::Uuid;

pub struct Challenge {
    secret: Uuid,
    path: PathBuf,
}

impl Challenge {
    /// Writes a new challenge in the system's temp folder.
    pub fn create() -> io::Result<Challenge> {
        Challenge::create_in(&std::env::temp_dir())
    }

    pub fn create_in(dir: &Path) -> io::Result<Challenge> {
        let mut bytes = [0u8; 16];
        getrandom::fill(&mut bytes).map_err(|e| io::Error::other(e.to_string()))?;
        let secret = Uuid::from_bytes(bytes);
        // named for nothing it holds: the name goes to whoever connects
        let path = dir.join(format!("sl_script_challenge_{}.tmp", Uuid::new_v4()));
        let mut file = create_user_only(&path)?;
        let written = file
            .write_all(secret.hyphenated().to_string().as_bytes())
            .and_then(|()| file.sync_all());
        drop(file);
        if let Err(e) = written {
            let _ = fs::remove_file(&path);
            return Err(e);
        }
        Ok(Challenge { secret, path })
    }

    /// The path told to the client (`challenge` of `session.handshake`).
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Whether the client's `challenge_response` is what the file says.
    /// Legacy reads it with `asUUID()`: any spelling of the same UUID is
    /// taken, a trailing newline too.
    pub fn answered_by(&self, answer: Option<&Value>) -> bool {
        let Some(Value::String(text)) = answer else {
            return false;
        };
        let Ok(given) = Uuid::parse_str(text.trim()) else {
            return false;
        };
        given
            .as_bytes()
            .iter()
            .zip(self.secret.as_bytes())
            .fold(0u8, |acc, (a, b)| acc | (a ^ b))
            == 0
    }
}

impl Drop for Challenge {
    fn drop(&mut self) {
        // whatever the answer, the file has done its work
        let _ = fs::remove_file(&self.path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn dir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("aurora-editor-sync-test-{}", Uuid::new_v4()));
        fs::create_dir(&dir).expect("test folder");
        dir
    }

    #[test]
    fn the_file_holds_the_secret_and_goes_away_with_the_challenge() {
        let dir = dir();
        let challenge = Challenge::create_in(&dir).expect("challenge");
        let path = challenge.path().to_path_buf();
        let name = path.file_name().and_then(|n| n.to_str()).expect("name");
        assert!(name.starts_with("sl_script_challenge_") && name.ends_with(".tmp"));
        let text = fs::read_to_string(&path).expect("readable by its user");
        assert!(challenge.answered_by(Some(&json!(text))));
        assert!(challenge.answered_by(Some(&json!(format!("{}\n", text.to_uppercase())))));
        assert!(!challenge.answered_by(Some(&json!(Uuid::new_v4().to_string()))));
        assert!(!challenge.answered_by(Some(&json!(Uuid::nil().to_string()))));
        assert!(!challenge.answered_by(Some(&json!(""))));
        assert!(!challenge.answered_by(Some(&json!(1))));
        assert!(!challenge.answered_by(Some(&json!(null))));
        assert!(!challenge.answered_by(Some(&json!([text]))));
        assert!(!challenge.answered_by(None));
        drop(challenge);
        assert!(!path.exists());
        let _ = fs::remove_dir(&dir);
    }

    #[test]
    fn two_challenges_never_share_a_secret_or_a_file() {
        let dir = dir();
        let a = Challenge::create_in(&dir).expect("a");
        let b = Challenge::create_in(&dir).expect("b");
        assert_ne!(a.path(), b.path());
        assert_ne!(a.secret, b.secret);
        let b_text = fs::read_to_string(b.path()).expect("b");
        assert!(!a.answered_by(Some(&json!(b_text))));
        drop((a, b));
        let _ = fs::remove_dir(&dir);
    }
}
