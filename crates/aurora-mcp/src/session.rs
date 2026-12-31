//! One connection of one assistant: what the user granted it. Everything
//! here ends with it; nothing is remembered for the next one.

use crate::budget::{Bucket, Limits};
use crate::core::ConnectionId;
use crate::result_set::ResultSets;
use crate::spec::Scope;
use crate::{Now, one_line};
use std::collections::HashSet;

/// The longest name of a client shown.
pub(crate) const CLIENT_NAME: usize = 64;

/// The user's choices for the session. Everything is off until they say so.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Grants {
    accepted: bool,
    scopes: HashSet<Scope>,
    world_read: bool,
    texts_of_others: bool,
    friends_and_places: bool,
    small_changes: bool,
}

/// A choice the user makes apart from the connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    /// Read the world where they may build.
    WorldRead,
    /// With the names and descriptions of what others own there. Has no
    /// effect without [`Choice::WorldRead`].
    TextsOfOthers,
    /// Calling cards and landmarks in the results of the inventory.
    FriendsAndPlaces,
    /// Small changes of the inventory without asking each time, up to
    /// [`crate::budget::SOFT_CAP`] things since the user's last approval.
    SmallChanges,
    /// A group of tools a provider added.
    Scope(Scope),
}

impl Choice {
    pub fn name(self) -> &'static str {
        match self {
            Choice::WorldRead => "world_read",
            Choice::TextsOfOthers => "texts_of_others",
            Choice::FriendsAndPlaces => "friends_and_places",
            Choice::SmallChanges => "small_changes",
            Choice::Scope(scope) => scope.0,
        }
    }
}

impl Grants {
    /// The user accepted the connection: the tools of the core's own scopes.
    pub fn accept(&mut self) {
        self.accepted = true;
        self.scopes.extend(Scope::BUILT_IN);
    }

    pub fn set(&mut self, choice: Choice, on: bool) {
        match choice {
            Choice::WorldRead => self.world_read = on,
            Choice::TextsOfOthers => self.texts_of_others = on,
            Choice::FriendsAndPlaces => self.friends_and_places = on,
            Choice::SmallChanges => self.small_changes = on,
            Choice::Scope(scope) if on => {
                self.scopes.insert(scope);
            }
            Choice::Scope(scope) => {
                self.scopes.remove(&scope);
            }
        }
    }

    pub fn accepted(&self) -> bool {
        self.accepted
    }
    pub fn has(&self, scope: Scope) -> bool {
        self.accepted && self.scopes.contains(&scope)
    }
    pub fn world_read(&self) -> bool {
        self.accepted && self.world_read
    }
    pub fn texts_of_others(&self) -> bool {
        self.world_read() && self.texts_of_others
    }
    pub fn friends_and_places(&self) -> bool {
        self.accepted && self.friends_and_places
    }
    pub fn small_changes(&self) -> bool {
        self.accepted && self.small_changes
    }
}

#[derive(Debug)]
pub struct Session {
    /// Never given twice in a login: what the user answers is this request,
    /// not the one that took its place.
    pub(crate) id: u64,
    pub(crate) connection: ConnectionId,
    client: String,
    number: u32,
    /// When it asked for the connection.
    pub(crate) since: Now,
    pub grants: Grants,
    pub(crate) requests: Bucket,
    pub(crate) sets: ResultSets,
}

impl Session {
    pub(crate) fn new(id: u64, connection: ConnectionId, client: &str, number: u32, limits: &Limits, now: Now) -> Session {
        Session {
            id,
            connection,
            client: one_line(client, CLIENT_NAME),
            number,
            since: now,
            grants: Grants::default(),
            requests: Bucket::new(limits.requests_per_second, limits.request_burst, now.instant),
            sets: ResultSets::default(),
        }
    }

    /// The name the client gives itself: shown as its own claim.
    pub fn client(&self) -> &str {
        &self.client
    }

    pub fn id(&self) -> u64 {
        self.id
    }

    /// The viewer's number for this connection: two of one name are told
    /// apart by it.
    pub fn number(&self) -> u32 {
        self.number
    }

    /// When it asked, in seconds since 1970, UTC.
    pub fn since(&self) -> u64 {
        self.since.unix
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_is_granted_before_the_connection_is_accepted() {
        let mut grants = Grants::default();
        for choice in [
            Choice::WorldRead,
            Choice::TextsOfOthers,
            Choice::FriendsAndPlaces,
            Choice::SmallChanges,
        ] {
            grants.set(choice, true);
        }
        grants.set(Choice::Scope(Scope::INVENTORY), true);
        assert!(!grants.world_read() && !grants.texts_of_others() && !grants.friends_and_places() && !grants.small_changes());
        assert!(!grants.has(Scope::INVENTORY));
        grants.accept();
        assert!(grants.world_read() && grants.texts_of_others() && grants.friends_and_places());
    }

    #[test]
    fn accepting_grants_the_built_in_scopes_and_no_choice() {
        let mut grants = Grants::default();
        grants.accept();
        assert!(Scope::BUILT_IN.into_iter().all(|s| grants.has(s)));
        assert!(!grants.world_read() && !grants.friends_and_places() && !grants.small_changes());
        let tags = Scope("tags");
        assert!(!grants.has(tags));
        grants.set(Choice::Scope(tags), true);
        assert!(grants.has(tags));
        grants.set(Choice::Scope(tags), false);
        assert!(!grants.has(tags));
    }

    #[test]
    fn the_texts_of_others_need_the_world() {
        let mut grants = Grants::default();
        grants.accept();
        grants.set(Choice::TextsOfOthers, true);
        assert!(!grants.texts_of_others());
        grants.set(Choice::WorldRead, true);
        assert!(grants.texts_of_others());
        grants.set(Choice::WorldRead, false);
        assert!(!grants.texts_of_others());
    }

    #[test]
    fn a_client_name_is_one_short_line() {
        let now = Now {
            instant: std::time::Instant::now(),
            unix: 0,
        };
        let name = format!("Some\n\u{202e}Client\u{200b}{}", "x".repeat(200));
        let session = Session::new(1, 1, &name, 1, &Limits::default(), now);
        assert!(session.client().starts_with("SomeClientxxx"));
        assert_eq!(session.client().chars().count(), CLIENT_NAME);
    }
}
