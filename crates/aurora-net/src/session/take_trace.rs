//! `take-trace:` lines of the log: what the viewer sends when it takes
//! objects, what the simulator then says of the items that arrive, and what an
//! object of ours says of the item it was rezzed from (`docs/TESTING.md`, "Take
//! trace"). The one take traced on the grid came back under a transaction of
//! the simulator's own: an arrival does not name the take it answers.
//! Log only: nothing depends on it.

use super::*;
use crate::build::{ObjectProps, derez};
use std::collections::VecDeque;

/// Takes remembered, and objects of one selection logged.
const TAKES: usize = 16;
const OBJECTS: usize = 4;

/// The transactions of the last takes of this session.
#[derive(Default)]
pub(super) struct TakeTrace {
    sent: VecDeque<Uuid>,
}

impl TakeTrace {
    fn remember(&mut self, transaction: Uuid) {
        if self.sent.contains(&transaction) {
            return;
        }
        if self.sent.len() == TAKES {
            self.sent.pop_front();
        }
        self.sent.push_back(transaction);
    }

    fn knows(&self, transaction: Uuid) -> bool {
        !transaction.is_nil() && self.sent.contains(&transaction)
    }

    /// A DeRezObject packet: the takes only.
    pub(super) fn sent(&mut self, destination: u8, transaction: Uuid, objects: usize) {
        let kind = match destination {
            derez::TAKE_INTO_AGENT_INVENTORY => "take",
            derez::ACQUIRE_TO_AGENT_INVENTORY => "take-copy",
            _ => return,
        };
        self.remember(transaction);
        log::info!("take-trace: sent {kind} transaction={transaction} objects={objects}");
    }

    /// An item of the server update `message` that answers no request of the
    /// viewer's. `callback` where the message has one. `echoes_take` is only
    /// about the transaction: false does not say that no take brought it.
    pub(super) fn arrived(&self, message: &str, transaction: Uuid, callback: u32, item: Uuid) {
        log::info!(
            "take-trace: arrived {message} transaction={transaction} callback={callback} item={item} echoes_take={}",
            self.knows(transaction)
        );
    }
}

/// The objects of `agent` in a selection's properties, with where they were
/// rezzed from.
pub(super) fn selected(agent: Uuid, objects: &[ObjectProps]) {
    let ours = objects
        .iter()
        .filter(|o| o.owner_id == agent && !(o.item_id.is_nil() && o.from_task_id.is_nil()));
    for o in ours.take(OBJECTS) {
        log::info!(
            "take-trace: selected object={} from_item={} from_folder={} from_task={}",
            o.object_id,
            o.item_id,
            o.folder_id,
            o.from_task_id
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_takes_are_known_and_no_other() {
        let mut trace = TakeTrace::default();
        let id = |n: usize| Uuid::from_u128(n as u128 + 1);
        // the packets of one take share its transaction
        trace.sent(derez::TAKE_INTO_AGENT_INVENTORY, id(0), 250);
        trace.sent(derez::TAKE_INTO_AGENT_INVENTORY, id(0), 3);
        trace.sent(derez::ACQUIRE_TO_AGENT_INVENTORY, id(1), 1);
        trace.sent(derez::TRASH, id(2), 1);
        trace.sent(derez::RETURN_TO_OWNER, id(3), 1);
        assert_eq!(trace.sent.len(), 2);
        assert!(trace.knows(id(0)) && trace.knows(id(1)));
        assert!(!trace.knows(id(2)) && !trace.knows(id(3)));
        // an arrival without one is not the take of none
        trace.remember(Uuid::nil());
        assert!(!trace.knows(Uuid::nil()));
        for n in 10..10 + TAKES {
            trace.remember(id(n));
        }
        assert_eq!(trace.sent.len(), TAKES);
        assert!(!trace.knows(id(0)) && !trace.knows(id(1)));
        assert!(trace.knows(id(10)) && trace.knows(id(9 + TAKES)));
    }
}
