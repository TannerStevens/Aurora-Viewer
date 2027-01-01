//! The query language of `inventory_search`: a tree of rules in JSON, and the
//! flat arguments, which are a short form of the same tree. What is read here
//! is checked in full, since a rule left out would find more than what was
//! asked: whatever is not understood is refused, by the number of its node
//! (the outermost is 1, the others follow in the order they are written).
//!
//! A tree is told back in three ways: to the assistant as it was understood
//! (`ran`), to the user as an outline (`outline`), and to the window's matcher
//! as rules (`relations`).

use super::{MATCHES, RIGHTS, Read, TYPES, acquired, flag, id, number, words};
use crate::ui::inventory::smart::{self, Field, Op, Rule};
use crate::ui::inventory::view::Age;
use crate::world::inventory::tags::{TagPath, Tags};
use aurora_mcp::Refusal;
use aurora_mcp::output::Output;
use aurora_mcp::result_set::{Condition, ConditionValue, ResultSet, SAMPLE};
use aurora_mcp::spec::EntityKind;
use serde_json::Value;
use uuid::Uuid;

/// The longest text searched for, in characters.
pub const MAX_TEXT: usize = 200;
const MAX_NODES: u16 = 64;
const MAX_DEPTH: usize = 8;
pub const MAX_DAYS: i64 = 36_500;

/// The fields that hold a text. The flat argument `in` says `folder` for the
/// last one, which is an argument of its own there.
const TEXTS: [(&str, Field); 3] = [
    ("name", Field::Name),
    ("description", Field::Description),
    ("folder_name", Field::Folder),
];
/// The operators of a text: those of the flat argument `match`, and the two
/// that need no value.
const BARE: [(&str, Op); 2] = [("ends_in_number", Op::EndsInNumber), ("has_version", Op::HasVersion)];
const NAMED: [(&str, Named); 3] = [("inside", Named::Inside), ("outside", Named::Outside), ("either", Named::Either)];
const DEPTHS: [(&str, bool); 2] = [("direct", true), ("any", false)];

/// How a tag is looked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TagMatch {
    /// That tag, or one under it.
    Branch,
    /// That very tag.
    Own,
    /// Each tag whose whole path matches, and no other under it.
    Pattern,
}

/// Those that are said by a word of their own in a tree.
const TAG_MATCHES: [(&str, TagMatch); 2] = [("own", TagMatch::Own), ("pattern", TagMatch::Pattern)];

/// The user's tags, or why a rule cannot be about them now.
pub type TagsNow<'a> = Result<&'a Tags, Refusal>;

/// Where the folder is whose name an entry has: it holds the entry, at any
/// depth, or it does not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Named {
    Inside,
    Outside,
    Either,
}

#[derive(Debug, Clone)]
pub enum Node {
    All(Vec<Node>),
    Any(Vec<Node>),
    Not(Box<Node>),
    Text {
        field: (&'static str, Field),
        op: (&'static str, Op),
        /// Empty: the operator alone.
        text: String,
    },
    Types(Vec<(&'static str, i32)>),
    Rights(Vec<(&'static str, u32)>),
    Worn(bool),
    Link(bool),
    Coalesced(bool),
    /// A path as the tags write it, or the pattern as it was given.
    Tag(TagMatch, String),
    /// Has a tag at all.
    Tagged(bool),
    NewerThan(i64),
    OlderThan(i64),
    /// The id, and as it was written.
    Id(Uuid, String),
    /// In the same folder as an item that matches.
    Beside(Box<Node>),
    /// In a folder that matches: the one that holds it, or any above.
    Inside {
        direct: bool,
        of: Box<Node>,
    },
    NamedAsFolder(&'static str, Named),
    InSet(String, ResultSet),
}

/// What a tree looks at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Over {
    Items,
    Folders,
}

/// Reads `where`. `sets`: those it names, which the core has resolved.
pub fn read(tree: &Value, over: Over, sets: &[(String, ResultSet)], tags: TagsNow<'_>) -> Read<Node> {
    Reader { nodes: 0, sets, tags }.node(tree, over, false, 1)
}

/// A text as it is searched for: never trimmed. Spaces alone are no search.
pub fn text(value: &str) -> Result<&str, &'static str> {
    if value.chars().count() > MAX_TEXT {
        Err("A text is longer than 200 characters.")
    } else if value.trim().is_empty() {
        Err("A text holds nothing but spaces.")
    } else {
        Ok(value)
    }
}

/// Whether the matcher can take the rule.
pub fn compiles(op: Op, text: &str) -> Result<(), &'static str> {
    match smart::pattern(op, &text.to_lowercase()) {
        Ok(_) => Ok(()),
        Err(_) => Err("A text is too complex a pattern."),
    }
}

/// The tag, or the pattern of tags, that a text names: a wildcard makes it a
/// pattern. One that names no tag there is, is refused: it would find nothing,
/// and everything under a `not`.
pub fn tag(text: &str, tags: &Tags) -> Result<Node, &'static str> {
    let how = if TagPath::parse(text).is_err() && text.contains(['*', '?']) {
        TagMatch::Pattern
    } else {
        TagMatch::Branch
    };
    tag_as(how, text, tags)
}

fn tag_as(how: TagMatch, text: &str, tags: &Tags) -> Result<Node, &'static str> {
    if text.chars().count() > MAX_TEXT {
        return Err("A text is longer than 200 characters.");
    }
    let text = match (how, TagPath::parse(text)) {
        (TagMatch::Pattern, _) if text.trim().is_empty() => return Err("A text holds nothing but spaces."),
        (TagMatch::Pattern, _) => text.to_owned(),
        (_, Ok(path)) => path.as_str().to_owned(),
        _ => return Err("This is not the path of a tag, nor a pattern of one."),
    };
    let node = Node::Tag(how, text);
    match rule(&node) {
        Some(rule) if !smart::tag_unknown(&rule, tags) => Ok(node),
        _ if how == TagMatch::Pattern => Err("No tag of the user's matches this pattern: tags_list gives those there are."),
        _ => Err("There is no such tag: tags_list gives those there are."),
    }
}

struct Reader<'a> {
    nodes: u16,
    sets: &'a [(String, ResultSet)],
    tags: TagsNow<'a>,
}

impl Reader<'_> {
    /// `related`: inside a relation, which holds no other.
    fn node(&mut self, tree: &Value, over: Over, related: bool, depth: usize) -> Read<Node> {
        self.nodes += 1;
        let n = self.nodes;
        let wrong = |why| Refusal::BadNode(n, why);
        // the checks of the flat arguments, said of this node
        let here = |why| match why {
            Refusal::BadArguments(why) => Refusal::BadNode(n, why),
            why => why,
        };
        if n > MAX_NODES {
            return Err(wrong("`where` holds more than 64 nodes."));
        }
        if depth > MAX_DEPTH {
            return Err(wrong("`where` is more than 8 nodes deep."));
        }
        let Some(map) = tree.as_object() else {
            return Err(wrong("A node is an object, such as { \"name\": { \"contains\": \"hat\" } }."));
        };
        let Some((key, value)) = map.iter().find(|(key, _)| *key != "depth").filter(|_| {
            let allowed = if map.contains_key("inside") { 2 } else { 1 };
            map.len() == 1 || map.len() == allowed && map.contains_key("depth")
        }) else {
            return Err(wrong(
                "A node has one key only (`inside` may have `depth` beside it): join several with `all` or `any`.",
            ));
        };
        if over == Over::Folders && OF_ITEMS.contains(&key.as_str()) {
            return Err(wrong(
                "A folder has no such thing: this rule is about items, and folders are looked for here.",
            ));
        }
        if related && matches!(key.as_str(), "beside" | "inside" | "named_as_folder" | "in_set") {
            return Err(wrong("A relation cannot hold another one."));
        }
        let boolean = || {
            flag(tree, key)
                .map_err(here)?
                .ok_or(wrong("A value that must be true or false is not."))
        };
        let days = || {
            number(tree, key, 1..=MAX_DAYS)
                .map_err(here)?
                .ok_or(wrong("A number of days is missing."))
        };
        Ok(match key.as_str() {
            "all" | "any" => {
                let Some(list) = value.as_array() else {
                    return Err(wrong("`all` and `any` take a list of nodes."));
                };
                if list.is_empty() {
                    return Err(wrong("An empty group."));
                }
                let nodes = list
                    .iter()
                    .map(|node| self.node(node, over, related, depth + 1))
                    .collect::<Read<Vec<_>>>()?;
                if key == "all" { Node::All(nodes) } else { Node::Any(nodes) }
            }
            "not" => Node::Not(Box::new(self.node(value, over, related, depth + 1)?)),
            "type" => Node::Types(filled(words(tree, key, &TYPES).map_err(here)?).ok_or(wrong("An empty list."))?),
            "rights" => Node::Rights(filled(words(tree, key, &RIGHTS).map_err(here)?).ok_or(wrong("An empty list."))?),
            "worn" => Node::Worn(boolean()?),
            "link" => Node::Link(boolean()?),
            "coalesced" => Node::Coalesced(boolean()?),
            "tag" => {
                let tags = self.tags?;
                match value {
                    Value::String(text) => tag(text, tags).map_err(wrong)?,
                    value => {
                        let (how, text) = tag_operator(value).map_err(wrong)?;
                        tag_as(how, text, tags).map_err(wrong)?
                    }
                }
            }
            "tagged" => {
                self.tags?;
                Node::Tagged(boolean()?)
            }
            "newer_than_days" => Node::NewerThan(days()?),
            "older_than_days" => Node::OlderThan(days()?),
            "id" => match (id(tree, key).map_err(here)?, value.as_str()) {
                (Some(id), Some(written)) => Node::Id(id, written.to_owned()),
                _ => return Err(wrong("An id is not a UUID.")),
            },
            // the neighbours are items, whatever is looked for
            "beside" => Node::Beside(Box::new(self.node(value, Over::Items, true, depth + 1)?)),
            "inside" => {
                let direct = match map.get("depth") {
                    None => false,
                    Some(depth) => one_of(depth, &DEPTHS).ok_or(wrong("`depth` is \"direct\" or \"any\"."))?.1,
                };
                Node::Inside {
                    direct,
                    of: Box::new(self.node(value, Over::Folders, true, depth + 1)?),
                }
            }
            "named_as_folder" => {
                let (name, named) = one_of(value, &NAMED).ok_or(wrong("`named_as_folder` is \"inside\", \"outside\" or \"either\"."))?;
                Node::NamedAsFolder(name, named)
            }
            "in_set" => {
                let handle = value.as_str().ok_or(wrong("`in_set` takes the handle of a set, such as \"s1\"."))?;
                let (_, set) = self
                    .sets
                    .iter()
                    .find(|(known, _)| known == handle)
                    .ok_or(wrong("There is no such set."))?;
                match (set.kind(), over) {
                    (EntityKind::Item, Over::Items) | (EntityKind::Folder, Over::Folders) => {}
                    (EntityKind::Folder, _) => return Err(wrong("This set holds folders, and items are looked for.")),
                    _ => return Err(wrong("This set holds items, and folders are looked for.")),
                }
                Node::InSet(handle.to_owned(), set.clone())
            }
            key => {
                let Some(field) = TEXTS.iter().find(|(known, _)| *known == key) else {
                    return Err(wrong("An unknown key: see the description of `where`."));
                };
                let (op, text) = operator(value).map_err(wrong)?;
                Node::Text { field: *field, op, text }
            }
        })
    }
}

/// The rules that only an item can meet.
const OF_ITEMS: [&str; 10] = [
    "description",
    "type",
    "rights",
    "worn",
    "link",
    "coalesced",
    "tag",
    "tagged",
    "newer_than_days",
    "older_than_days",
];

fn filled<T>(list: Vec<T>) -> Option<Vec<T>> {
    (!list.is_empty()).then_some(list)
}

fn one_of<T: Copy>(value: &Value, table: &[(&'static str, T)]) -> Option<(&'static str, T)> {
    table.iter().find(|(known, _)| value.as_str() == Some(known)).copied()
}

/// `{ "contains": "hat" }`, or `{ "has_version": true }`.
fn operator(value: &Value) -> Result<((&'static str, Op), String), &'static str> {
    const SHAPE: &str = "A text field takes one operator and its text, such as { \"name\": { \"contains\": \"hat\" } }.";
    let map = value.as_object().filter(|map| map.len() == 1).ok_or(SHAPE)?;
    let (key, value) = map.iter().next().ok_or(SHAPE)?;
    let bare = BARE.iter().find(|(known, _)| known == key);
    let op = bare
        .or_else(|| MATCHES.iter().find(|(known, _)| known == key))
        .ok_or("An unknown operator: see the description of `where`.")?;
    let wanted = match value {
        Value::Bool(true) if bare.is_some() => String::new(),
        Value::String(value) => text(value)?.to_owned(),
        _ => return Err(SHAPE),
    };
    compiles(op.1, &wanted)?;
    Ok((*op, wanted))
}

/// `{ "own": "object" }`, or `{ "pattern": "fit.*.petite" }`.
fn tag_operator(value: &Value) -> Result<(TagMatch, &str), &'static str> {
    const SHAPE: &str = "`tag` takes a path, { \"own\": path } or { \"pattern\": \"fit.*.petite\" }.";
    let map = value.as_object().filter(|map| map.len() == 1).ok_or(SHAPE)?;
    let (key, text) = map.iter().next().ok_or(SHAPE)?;
    let (_, how) = TAG_MATCHES.iter().find(|(known, _)| known == key).ok_or(SHAPE)?;
    Ok((*how, text.as_str().ok_or(SHAPE)?))
}

/// A text in one of several fields: what the flat arguments say.
pub fn in_fields(fields: &[(&'static str, Field)], op: (&'static str, Op), text: &str) -> Node {
    let mut nodes: Vec<Node> = fields
        .iter()
        .filter_map(|(_, field)| TEXTS.iter().find(|(_, known)| known == field))
        .map(|field| Node::Text {
            field: *field,
            op,
            text: text.to_owned(),
        })
        .collect();
    if nodes.len() == 1 { nodes.remove(0) } else { Node::Any(nodes) }
}

/// All of `nodes`, in one tree: the `all` of a tree among them gives its own.
/// None: nothing is asked, everything matches.
pub fn join(nodes: Vec<Node>) -> Option<Node> {
    let mut joined: Vec<Node> = nodes
        .into_iter()
        .flat_map(|node| match node {
            Node::All(nodes) => nodes,
            node => vec![node],
        })
        .collect();
    match joined.len() {
        0 => None,
        1 => joined.pop(),
        _ => Some(Node::All(joined)),
    }
}

/// The rule of the window a node stands for; None: a group or a relation.
pub fn rule(node: &Node) -> Option<Rule> {
    let yes = |field, yes: bool| Rule {
        not: !yes,
        ..Rule::of(field)
    };
    let date = |age, days: i64| Rule {
        age,
        hours: days as u32 * 24,
        ..Rule::of(Field::Date)
    };
    Some(match node {
        Node::Text { field, op, text } => Rule::text(field.1, op.1, text),
        Node::Types(types) => Rule {
            bits: types.iter().fold(0, |bits, (_, kind)| bits | 1 << kind),
            ..Rule::of(Field::Type)
        },
        Node::Rights(rights) => Rule {
            bits: rights.iter().fold(0, |bits, (_, right)| bits | right),
            ..Rule::of(Field::Permissions)
        },
        Node::Worn(on) => yes(Field::Worn, *on),
        Node::Link(on) => yes(Field::Link, *on),
        Node::Coalesced(on) => yes(Field::Coalesced, *on),
        // (a pattern without a wildcard is that very tag)
        Node::Tag(how, text) => {
            let op = if *how == TagMatch::Branch { Op::Is } else { Op::Pattern };
            Rule::text(Field::Tag, op, text)
        }
        Node::Tagged(on) => yes(Field::Tagged, *on),
        Node::NewerThan(days) => date(Age::Newer, *days),
        Node::OlderThan(days) => date(Age::Older, *days),
        Node::Id(id, _) => Rule::text(Field::Uuid, Op::Pattern, &id.to_string()),
        Node::All(_) | Node::Any(_) | Node::Not(_) | Node::Beside(_) | Node::Inside { .. } | Node::NamedAsFolder(..) | Node::InSet(..) => {
            return None;
        }
    })
}

impl Node {
    fn under(&self) -> &[Node] {
        match self {
            Node::All(nodes) | Node::Any(nodes) => nodes,
            Node::Not(node) | Node::Beside(node) | Node::Inside { of: node, .. } => std::slice::from_ref(node),
            _ => &[],
        }
    }

    /// Whether a rule on links is in it, at any depth.
    pub fn asks_for_links(&self) -> bool {
        matches!(self, Node::Link(_)) || self.under().iter().any(Node::asks_for_links)
    }

    /// Whether the rules of this tree, relations apart, read a description.
    pub fn reads_descriptions(&self) -> bool {
        match self {
            Node::Text { field, .. } => field.1 == Field::Description,
            Node::Beside(_) | Node::Inside { .. } => false,
            node => node.under().iter().any(Node::reads_descriptions),
        }
    }

    /// The same for the tags.
    pub fn reads_tags(&self) -> bool {
        match self {
            Node::Tag(..) | Node::Tagged(_) => true,
            Node::Beside(_) | Node::Inside { .. } => false,
            node => node.under().iter().any(Node::reads_tags),
        }
    }

    /// The tree as it was understood, in the same language.
    pub fn ran(&self) -> Output {
        let list = |nodes: &[Node]| Output::List(nodes.iter().map(Node::ran).collect());
        let (key, value) = match self {
            Node::All(nodes) => ("all", list(nodes)),
            Node::Any(nodes) => ("any", list(nodes)),
            Node::Not(node) => ("not", node.ran()),
            Node::Text { field, op, text } => {
                let text = if text.is_empty() {
                    Output::Bool(true)
                } else {
                    Output::Asked(text.clone())
                };
                (field.0, Output::Map(vec![(op.0, text)]))
            }
            Node::Types(types) => ("type", labels(types)),
            Node::Rights(rights) => ("rights", labels(rights)),
            Node::Worn(on) => ("worn", Output::Bool(*on)),
            Node::Link(on) => ("link", Output::Bool(*on)),
            Node::Coalesced(on) => ("coalesced", Output::Bool(*on)),
            Node::Tag(how, text) => {
                let text = Output::Asked(text.clone());
                match TAG_MATCHES.iter().find(|(_, known)| known == how) {
                    Some((name, _)) => ("tag", Output::Map(vec![(name, text)])),
                    None => ("tag", text),
                }
            }
            Node::Tagged(on) => ("tagged", Output::Bool(*on)),
            Node::NewerThan(days) => ("newer_than_days", Output::Int(*days)),
            Node::OlderThan(days) => ("older_than_days", Output::Int(*days)),
            Node::Id(_, written) => ("id", Output::Asked(written.clone())),
            Node::Beside(node) => ("beside", node.ran()),
            Node::Inside { direct, of } => {
                let depth = if *direct { DEPTHS[0].0 } else { DEPTHS[1].0 };
                return Output::Map(vec![("inside", of.ran()), ("depth", Output::Label(depth))]);
            }
            Node::NamedAsFolder(name, _) => ("named_as_folder", Output::Label(name)),
            Node::InSet(handle, _) => ("in_set", Output::Asked(handle.clone())),
        };
        Output::Map(vec![(key, value)])
    }

    /// The tree as lines for the user, `depth` in. `time`: now, in seconds
    /// since 1970.
    pub fn outline(&self, depth: u8, time: i64, into: &mut Vec<Condition>) {
        let mut note = |field, how, value| {
            into.push(Condition {
                how,
                ..Condition::new(field, value).at(depth)
            });
        };
        let yes = |on: bool| ConditionValue::Label(if on { "yes" } else { "no" });
        match self {
            Node::All(_) => note("all_of", "", ConditionValue::Bare),
            Node::Any(_) => note("any_of", "", ConditionValue::Bare),
            Node::Not(_) => note("not", "", ConditionValue::Bare),
            Node::Text { field, op, text } if text.is_empty() => note(field.0, op.0, ConditionValue::Bare),
            Node::Text { field, op, text } => note(field.0, op.0, ConditionValue::Words(text.clone())),
            Node::Types(types) => several("type", "any_of", types, depth, into),
            Node::Rights(rights) => several("right", "all_of", rights, depth, into),
            Node::Worn(on) => note("worn", "", yes(*on)),
            Node::Link(on) => note("link", "", yes(*on)),
            Node::Coalesced(on) => note("coalesced", "", yes(*on)),
            Node::Tag(how, text) => {
                let how = match how {
                    TagMatch::Branch => "branch",
                    TagMatch::Own => "own",
                    TagMatch::Pattern => "pattern",
                };
                note("tag", how, ConditionValue::Words(text.clone()));
            }
            Node::Tagged(on) => note("tagged", "", yes(*on)),
            Node::NewerThan(days) => note("acquired_after", "", ConditionValue::Day(acquired(time, *days))),
            Node::OlderThan(days) => note("acquired_before", "", ConditionValue::Day(acquired(time, *days))),
            Node::Id(id, _) => note("id", "", things(&[*id])),
            Node::Beside(_) => note("beside", "", ConditionValue::Bare),
            Node::Inside { direct: true, .. } => note("inside_directly", "", ConditionValue::Bare),
            Node::Inside { direct: false, .. } => note("inside", "", ConditionValue::Bare),
            Node::NamedAsFolder(name, _) => note("named_as_folder", "", ConditionValue::Label(name)),
            Node::InSet(_, set) => note("in_set", "", things(set.ids())),
        }
        for node in self.under() {
            node.outline(depth + 1, time, into);
        }
    }
}

/// The names of the fields that matched.
pub fn names_of(fields: &[Field]) -> Vec<&'static str> {
    let matched = |(name, field): &(&'static str, Field)| fields.contains(field).then_some(*name);
    TEXTS.iter().filter_map(matched).collect()
}

fn labels<T>(table: &[(&'static str, T)]) -> Output {
    Output::List(table.iter().map(|(name, _)| Output::Label(name)).collect())
}

/// One word on a line of its own; several under what joins them.
fn several<T>(field: &'static str, joined: &'static str, list: &[(&'static str, T)], depth: u8, into: &mut Vec<Condition>) {
    let under = if list.len() > 1 {
        into.push(Condition::new(joined, ConditionValue::Bare).at(depth));
        depth + 1
    } else {
        depth
    };
    into.extend(
        list.iter()
            .map(|(name, _)| Condition::new(field, ConditionValue::Label(name)).at(under)),
    );
}

fn things(ids: &[Uuid]) -> ConditionValue {
    ConditionValue::Things {
        count: ids.len(),
        some: ids.iter().take(SAMPLE).copied().collect(),
    }
}
