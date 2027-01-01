//! What a call acts on: the items inside folders, and the sets named inside
//! an argument.

use super::*;
use crate::refusal::MissingSet;

fn ids(list: &[u128]) -> Vec<Uuid> {
    list.iter().copied().map(Uuid::from_u128).collect()
}

/// What the viewer was given to act on.
fn given(t: &Test) -> Vec<Uuid> {
    let call = t.viewer.seen.as_ref().expect("a call");
    call.selection().expect("things").ids.to_vec()
}

#[test]
fn folders_stand_for_the_items_inside() {
    let mut t = Test::new();
    t.viewer.inside = Ok(ids(&[7, 8, 7]));
    let folders = json!({ "folders": [Uuid::from_u128(0xF0).to_string(), Uuid::from_u128(0xF1).to_string()] });
    t.pending("gather", folders);
    assert_eq!(t.viewer.told(), ["inside 2".to_owned(), "prepare j1".to_owned()]);
    assert_eq!(given(&t), ids(&[7, 8]), "each once");
    // the request says where they come from
    let prompt = t.core.prompts().next().expect("a request").1;
    let line = &prompt.query[0].line;
    assert_eq!(line.label, "in_folders");
    let some = ids(&[0xF0, 0xF1]);
    assert_eq!(line.value, Shown::Things { count: 2, some });
}

#[test]
fn folders_are_read_strictly() {
    let mut t = Test::new();
    t.viewer.inside = Ok(ids(&[7]));
    let folder = Uuid::from_u128(0xF0).to_string();
    for wrong in [
        json!({}),
        json!({ "folders": folder.as_str() }),
        json!({ "folders": ["hats"] }),
        json!({ "folders": [folder.as_str()], "ids": [folder.as_str()] }),
        json!({ "folders": [folder.as_str()], "set": "s1" }),
    ] {
        assert!(matches!(t.refused("gather", wrong.clone()), Refusal::BadArguments(_)), "{wrong}");
    }
    assert!(t.viewer.told().is_empty());
    let many: Vec<_> = (0..=MAX_LISTED as u128).map(|n| Uuid::from_u128(n).to_string()).collect();
    assert_eq!(t.refused("gather", json!({ "folders": many })), Refusal::TooManyIds);
    // another tool does not take them
    let other = json!({ "folders": [folder.as_str()] });
    assert!(matches!(t.refused("tag", other.clone()), Refusal::BadArguments(_)));

    t.viewer.inside = Ok(Vec::new());
    assert!(
        matches!(t.refused("gather", other.clone()), Refusal::BadArguments(_)),
        "nothing in there"
    );
    t.viewer.inside = Ok((0..=MAX_IDS as u128).map(Uuid::from_u128).collect());
    assert_eq!(t.refused("gather", other.clone()), Refusal::TooManyIds);
    // not loaded: the viewer's own words
    t.viewer.inside = Err(Refusal::Tool("still loading"));
    assert_eq!(t.refused("gather", other), Refusal::Tool("still loading"));
}

#[test]
fn folders_are_looked_into_again_when_a_waiting_request_is_shown() {
    let mut t = Test::new();
    t.viewer.inside = Ok(ids(&[7]));
    let shown = t.pending("tag", Test::one_item());
    let folders = json!({ "folders": [Uuid::from_u128(0xF0).to_string()] });
    let behind = t.queued("gather", folders.clone());
    let last = t.queued("gather", folders);
    // the change before it moved one more in
    t.viewer.inside = Ok(ids(&[7, 8]));
    t.answer(shown, true);
    t.poll(10);
    assert_eq!(given(&t), ids(&[7, 8]));
    assert_eq!(t.core.prompts().next().expect("a request").0, behind);
    // and one whose folders are gone says so
    t.viewer.inside = Err(Refusal::Tool("gone"));
    t.answer(behind, false);
    t.poll(10);
    assert_eq!(*t.state(last), State::Failed(Refusal::Tool("gone")));
}

#[test]
fn sets_named_inside_an_argument_are_resolved() {
    let mut t = Test::new();
    t.done("search", json!({}));
    let named = json!({ "where": { "all": [
        { "in_set": "s1" },
        { "not": { "in_set": "s1" } },
        // not a handle: for the tool to say
        { "in_set": ["s9"] },
        { "name": { "contains": "s8" } },
    ] } });
    t.done("narrow", named);
    let call = t.viewer.seen.take().expect("the call");
    let [(handle, set)] = call.sets() else {
        panic!("once: {:?}", call.sets());
    };
    assert_eq!((handle.as_str(), set.ids().len()), ("s1", 214));

    let unknown = json!({ "where": { "any": [{ "in_set": "s7" }] } });
    assert_eq!(t.refused("narrow", unknown), Refusal::UnknownSet(MissingSet::NeverMade(7)));
    assert!(t.viewer.seen.is_none(), "the viewer does not hear of it");
}
