// Original copyright notices of the code this file ports or follows, from the
// Second Life viewer and Firestorm sources (indra/):
//   newview/llinventoryfilter.cpp, newview/llinventoryfilter.h
//     Copyright (C) 2010, Linden Research, Inc.
//     originally LGPL 2.1 only
// Firestorm's changes to these sources: Copyright (C) The Phoenix Firestorm
// Project, Inc. Translated to Rust and modified by the Aurora Viewer
// contributors from October 2026 on (dates in the Git history). LGPL 2.1 code
// is distributed here under GPL-3.0-or-later.
// See NOTICE.md.

//! Advanced inventory search: a tree of rules joined by All / Any and
//! negated by Not, built from menus, never typed as an expression. The
//! Legacy Viewer has no such search: its filters (LLInventoryFilter,
//! indra/newview/llinventoryfilter.cpp) are all ANDed and its text is a
//! plain substring. Each of those filters is a rule here, so they can be
//! ORed or negated; quick search keeps the Legacy Viewer behaviour.
//!
//! Text rules compile once per query to `regex` patterns built from the
//! escaped value, so a value never acts as a pattern of its own. Tag rules
//! (Aurora's own tags, `world/inventory/tags.rs`) compile to the set of tags
//! they name.

use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

use super::view::Age;
use crate::world::inventory::tags::{TagId, TagPath, Tags};
use crate::world::inventory::{Inventory, actions as rules};
use aurora_net::inventory::InvItem;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Field {
    #[default]
    Name,
    Description,
    Creator,
    Uuid,
    /// The name of the folder holding the item.
    Folder,
    Type,
    Permissions,
    Worn,
    Link,
    Coalesced,
    Date,
    /// One of the user's own tags, by path or pattern.
    Tag,
    /// Has a tag at all.
    Tagged,
}

impl Field {
    pub const ALL: [Field; 13] = [
        Field::Name,
        Field::Description,
        Field::Creator,
        Field::Uuid,
        Field::Folder,
        Field::Tag,
        Field::Tagged,
        Field::Type,
        Field::Permissions,
        Field::Worn,
        Field::Link,
        Field::Coalesced,
        Field::Date,
    ];

    pub fn is_text(self) -> bool {
        matches!(
            self,
            Field::Name | Field::Description | Field::Creator | Field::Uuid | Field::Folder | Field::Tag
        )
    }

    /// The operators a text rule of this field offers; none for the others.
    /// A tag is a path, not a text: it is named (with what is under it) or
    /// matched by a pattern.
    pub fn ops(self) -> &'static [Op] {
        match self {
            Field::Tag => &[Op::Is, Op::Pattern],
            f if f.is_text() => &Op::ALL,
            _ => &[],
        }
    }

    /// Whether a folder can satisfy the rule: folders have a name, an id and
    /// a parent, nothing else (the Legacy Viewer's folders match by name).
    fn applies_to_folders(self) -> bool {
        matches!(self, Field::Name | Field::Uuid | Field::Folder)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Op {
    #[default]
    Contains,
    /// A whole word, like quick search's `"word"`.
    Is,
    StartsWith,
    EndsWith,
    /// `*` any run of characters, `?` one character; the whole value.
    Pattern,
    /// Ends in a number, after the value if one is given.
    EndsInNumber,
    /// Holds a version (`v2`, `1.2`, `v1.2.3`), after the value if given.
    HasVersion,
}

impl Op {
    pub const ALL: [Op; 7] = [
        Op::Contains,
        Op::Is,
        Op::StartsWith,
        Op::EndsWith,
        Op::Pattern,
        Op::EndsInNumber,
        Op::HasVersion,
    ];

    /// Whether the rule needs a value to mean anything.
    pub fn needs_value(self) -> bool {
        !matches!(self, Op::EndsInNumber | Op::HasVersion)
    }
}

/// One condition. Text fields use `op` and `text`; Type and Permissions
/// use `bits` (inventory types, or the required M/C/T rights); Date uses
/// `age` and `hours`; Worn, Link and Coalesced are true or false, `not`
/// turning them around.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Rule {
    pub field: Field,
    pub op: Op,
    pub text: String,
    pub bits: u32,
    pub age: Age,
    pub hours: u32,
    pub not: bool,
}

impl Default for Rule {
    fn default() -> Self {
        Self {
            field: Field::Name,
            op: Op::Contains,
            text: String::new(),
            bits: 0,
            age: Age::Newer,
            hours: 24,
            not: false,
        }
    }
}

impl Rule {
    pub fn text(field: Field, op: Op, text: &str) -> Self {
        Self {
            field,
            op,
            text: text.to_string(),
            ..Self::default()
        }
    }

    pub fn of(field: Field) -> Self {
        let op = match field {
            Field::Tag => Op::Is,
            _ => Op::Contains,
        };
        Self {
            field,
            op,
            ..Self::default()
        }
    }

    /// The operator the rule means: a Tag rule carrying one its field does
    /// not offer (a hand-edited file) is "is or under".
    pub fn effective_op(&self) -> Op {
        if self.field == Field::Tag && self.op != Op::Pattern {
            Op::Is
        } else {
            self.op
        }
    }

    /// Follows a renamed tag: a Tag rule naming `from`, or something under
    /// it, names `to`. A pattern follows when it is written under `from`
    /// (`clothing.*`); one starting with a wildcard stays as typed. True when
    /// the rule changed.
    fn rename_tag(&mut self, from: &TagPath, to: &TagPath) -> bool {
        if self.field != Field::Tag {
            return false;
        }
        let value = match self.effective_op() {
            Op::Pattern => tag_pattern(&self.text),
            _ => match TagPath::parse(&self.text) {
                Ok(path) => path.as_str().to_owned(),
                Err(_) => return false,
            },
        };
        let Some(rest) = value
            .strip_prefix(from.as_str())
            .filter(|rest| rest.is_empty() || rest.starts_with('.'))
        else {
            return false;
        };
        self.text = format!("{to}{rest}");
        true
    }

    /// A rule that would match everything is left out of its group: an
    /// empty text, no type or right chosen, or Date with no age.
    pub fn is_blank(&self) -> bool {
        match self.field {
            // whatever its operator says, a tag rule needs its tag
            Field::Tag => self.text.trim().is_empty(),
            f if f.is_text() => self.op.needs_value() && self.text.trim().is_empty(),
            Field::Type | Field::Permissions => self.bits == 0,
            Field::Date => self.age == Age::Any,
            _ => false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Node {
    Rule(Rule),
    Group(Group),
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Group {
    /// Any rule matches (OR); otherwise all of them (AND).
    pub any: bool,
    pub not: bool,
    pub nodes: Vec<Node>,
}

impl Group {
    fn is_blank(&self) -> bool {
        self.nodes.iter().all(|node| match node {
            Node::Rule(rule) => rule.is_blank(),
            Node::Group(group) => group.is_blank(),
        })
    }

    fn rename_tag(&mut self, from: &TagPath, to: &TagPath) -> bool {
        let mut changed = false;
        for node in &mut self.nodes {
            changed |= match node {
                Node::Rule(rule) => rule.rename_tag(from, to),
                Node::Group(group) => group.rename_tag(from, to),
            };
        }
        if changed {
            // two tags merged: a rule for each is now the same rule twice
            let mut seen: Vec<Rule> = Vec::new();
            self.nodes.retain(|node| match node {
                Node::Rule(rule) if rule.field == Field::Tag => {
                    let new = !seen.contains(rule);
                    seen.extend(new.then(|| rule.clone()));
                    new
                }
                _ => true,
            });
        }
        changed
    }

    fn uses(&self, field: Field) -> bool {
        self.nodes.iter().any(|node| match node {
            Node::Rule(rule) => rule.field == field && !rule.is_blank(),
            Node::Group(group) => group.uses(field),
        })
    }

    /// Whether a folder can be a result: every rule of an All group must
    /// speak about folders, one rule of an Any group is enough (quick search
    /// on All gives "name or description or…", and folders match by name).
    fn only_folder_fields(&self) -> bool {
        let mut nodes = self
            .nodes
            .iter()
            .filter(|node| match node {
                Node::Rule(rule) => !rule.is_blank(),
                Node::Group(group) => !group.is_blank(),
            })
            .peekable();
        if nodes.peek().is_none() {
            return true;
        }
        let speaks = |node: &Node| match node {
            Node::Rule(rule) => rule.field.applies_to_folders(),
            Node::Group(group) => group.only_folder_fields(),
        };
        if self.any { nodes.any(speaks) } else { nodes.all(speaks) }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SmartQuery {
    pub root: Group,
}

impl SmartQuery {
    pub fn is_empty(&self) -> bool {
        self.root.is_blank()
    }

    pub fn uses(&self, field: Field) -> bool {
        self.root.uses(field)
    }

    /// Whether the results depend on the tags.
    pub fn uses_tags(&self) -> bool {
        self.uses(Field::Tag) || self.uses(Field::Tagged)
    }

    /// Rewrites the Tag rules after the tag `from` became `to`
    /// (`Tags::take_renames`); true when one changed.
    pub fn rename_tag(&mut self, from: &TagPath, to: &TagPath) -> bool {
        self.root.rename_tag(from, to)
    }

    /// Everything tagged `path` or under it.
    #[cfg(test)]
    pub fn tagged_under(path: &TagPath) -> Self {
        let mut query = Self::default();
        query.root.nodes.push(Node::Rule(Rule::text(Field::Tag, Op::Is, path.as_str())));
        query
    }

    /// Exactly these items, by their inventory ids: "Show in inventory" of
    /// a rezzed object when several items share its name.
    pub fn items(ids: &[Uuid]) -> Self {
        let mut query = Self::default();
        query.root.any = true;
        query.root.nodes = ids
            .iter()
            .map(|id| Node::Rule(Rule::text(Field::Uuid, Op::Pattern, &id.to_string())))
            .collect();
        query
    }

    /// The advanced search a quick search stands for, so switching keeps
    /// what was typed: `a+b` is all of its words, `"word"` a whole word,
    /// the All field any of the text fields.
    pub fn from_quick(text: &str, field: super::view::SearchField) -> Self {
        use super::view::SearchField;
        let text = text.trim();
        let mut query = Self::default();
        if text.is_empty() {
            return query;
        }
        let words: Vec<(Op, &str)> = match text.strip_prefix('"').and_then(|t| t.strip_suffix('"')) {
            Some(exact) => vec![(Op::Is, exact)],
            None => text
                .split('+')
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .map(|t| (Op::Contains, t))
                .collect(),
        };
        let fields: &[Field] = match field {
            SearchField::Name => &[Field::Name],
            SearchField::Description => &[Field::Description],
            SearchField::Creator => &[Field::Creator],
            SearchField::Uuid => &[Field::Uuid],
            SearchField::All => &[Field::Name, Field::Description, Field::Creator, Field::Uuid],
        };
        for (op, word) in words {
            if let [field] = fields {
                query.root.nodes.push(Node::Rule(Rule::text(*field, op, word)));
            } else {
                query.root.nodes.push(Node::Group(Group {
                    any: true,
                    not: false,
                    nodes: fields.iter().map(|f| Node::Rule(Rule::text(*f, op, word))).collect(),
                }));
            }
        }
        query
    }
}

/// What a rule can look at, for one inventory entry. Text is lowercased,
/// as the view cache stores it; item facts are the link's original's.
pub struct Subject<'a> {
    pub id: Uuid,
    pub folder: bool,
    pub name: &'a str,
    pub desc: &'a str,
    pub parent_name: &'a str,
    pub creator: Uuid,
    /// Inventory type, with snapshots (17) counted as textures (6).
    pub kind: i32,
    pub owner_mask: u32,
    pub worn: bool,
    pub linked: bool,
    pub coalesced: bool,
    pub date: i64,
    /// Whose tags the entry shows (`tags::subject`); None for a folder, and
    /// when the query asks nothing about tags.
    pub tag_subject: Option<Uuid>,
}

/// A tag pattern as the user means it: case and spaces as in a tag's path.
fn tag_pattern(text: &str) -> String {
    let segments: Vec<String> = text
        .to_lowercase()
        .split('.')
        .map(|segment| segment.split_whitespace().collect::<Vec<_>>().join("-"))
        .collect();
    segments.join(".")
}

/// The tags a Tag rule names: the one its path spells, or those its pattern
/// matches. What is under a named path is not listed.
fn named_tags(rule: &Rule, tags: &Tags) -> Vec<TagId> {
    match rule.effective_op() {
        Op::Pattern => tags.glob(&tag_pattern(&rule.text)),
        _ => TagPath::parse(&rule.text)
            .ok()
            .and_then(|path| tags.find(&path))
            .into_iter()
            .collect(),
    }
}

/// A Tag rule naming no tag there is: it matches nothing, and is shown as
/// such. Not before the tags are read, when every tag would seem unknown.
pub fn tag_unknown(rule: &Rule, tags: &Tags) -> bool {
    rule.field == Field::Tag && !rule.is_blank() && tags.ready() && named_tags(rule, tags).is_empty()
}

/// The texts of an entry the rules look at, lowercased.
#[derive(Clone, Copy, Default)]
pub struct Texts<'a> {
    pub name: &'a str,
    pub desc: &'a str,
    /// The name of the folder that holds it.
    pub parent_name: &'a str,
}

impl<'a> Subject<'a> {
    /// What the rules see of an item: its own name and place, the facts of
    /// its original when it is a link. For the window's advanced search and
    /// Agent Link's (`mcp/inventory.rs`): one reading of an item.
    pub fn item(inv: &Inventory, it: &InvItem, texts: Texts<'a>, worn: &HashSet<Uuid>, date: i64) -> Subject<'a> {
        let original_id = rules::original(inv, it.id).unwrap_or(it.id);
        let original = inv.items.get(&original_id).unwrap_or(it);
        Subject {
            id: it.id,
            folder: false,
            name: texts.name,
            desc: texts.desc,
            parent_name: texts.parent_name,
            creator: original.creator,
            kind: if original.inv_type == 17 { 6 } else { original.inv_type },
            owner_mask: rules::held(inv, original),
            worn: worn.contains(&original_id),
            linked: matches!(it.asset_type, 24 | 25),
            coalesced: original.asset_type == 6 && original.flags & super::OBJECT_HAS_MULTIPLE_ITEMS != 0,
            date,
            // (asked for by the caller that reads tags: the window's view)
            tag_subject: None,
        }
    }
}

enum Test {
    Text(Field, Regex),
    /// Creators whose name matched, resolved once per query.
    Creators(HashSet<Uuid>),
    Types(u32),
    Rights(u32),
    Worn,
    Link,
    Coalesced,
    Newer(i64),
    Older(i64),
    /// Holds one of these tags.
    Tags(HashSet<TagId>),
    Tagged,
}

impl Test {
    fn applies_to_folders(&self) -> bool {
        matches!(self, Test::Text(field, _) if field.applies_to_folders())
    }
}

enum Compiled {
    Test(Test, bool),
    Group { any: bool, not: bool, nodes: Vec<Compiled> },
}

/// A query ready to run over many entries: patterns built, creator names and
/// tags resolved once, then shared by the parallel filter.
pub struct Matcher<'a> {
    root: Compiled,
    folders: bool,
    tags: &'a Tags,
}

impl<'a> Matcher<'a> {
    /// `names` are the known creator names; `recent` is the Recent cutoff
    /// (Date "since logout"); `time` the clock, rounded to the minute so
    /// relative dates do not change the query every frame.
    pub fn new(query: &SmartQuery, names: &HashMap<Uuid, String>, recent: i64, time: i64, tags: &'a Tags) -> Self {
        let lowered: Vec<(Uuid, String)> = if query.uses(Field::Creator) {
            names.iter().map(|(id, name)| (*id, name.to_lowercase())).collect()
        } else {
            Vec::new()
        };
        Self {
            root: compile_group(&query.root, &lowered, recent, time / 60 * 60, tags),
            folders: query.root.only_folder_fields(),
            tags,
        }
    }

    pub fn matches(&self, subject: &Subject) -> bool {
        // A folder is a result only when every rule could speak about it;
        // otherwise "not a texture" would list every folder.
        if subject.folder && !self.folders {
            return false;
        }
        eval(&self.root, subject, self.tags)
    }
}

fn compile_group(group: &Group, names: &[(Uuid, String)], recent: i64, time: i64, tags: &Tags) -> Compiled {
    let nodes = group
        .nodes
        .iter()
        .filter_map(|node| match node {
            Node::Rule(rule) if rule.is_blank() => None,
            Node::Rule(rule) => compile_rule(rule, names, recent, time, tags).map(|test| Compiled::Test(test, rule.not)),
            Node::Group(group) if group.is_blank() => None,
            Node::Group(group) => Some(compile_group(group, names, recent, time, tags)),
        })
        .collect();
    Compiled::Group {
        any: group.any,
        not: group.not,
        nodes,
    }
}

fn compile_rule(rule: &Rule, names: &[(Uuid, String)], recent: i64, time: i64, tags: &Tags) -> Option<Test> {
    Some(match rule.field {
        Field::Type => Test::Types(rule.bits),
        Field::Permissions => Test::Rights(rule.bits),
        Field::Worn => Test::Worn,
        Field::Link => Test::Link,
        Field::Coalesced => Test::Coalesced,
        Field::Tag => {
            let named = named_tags(rule, tags);
            Test::Tags(match rule.effective_op() {
                Op::Pattern => named.into_iter().collect(),
                // the tag and all that is under it
                _ => named.into_iter().flat_map(|tag| tags.subtree(tag)).collect(),
            })
        }
        Field::Tagged => Test::Tagged,
        Field::Date => match rule.age {
            Age::Any => return None,
            Age::SinceLogout => Test::Newer(recent),
            Age::Newer => Test::Newer(time - i64::from(rule.hours.min(876_000)) * 3600),
            Age::Older => Test::Older(time - i64::from(rule.hours.min(876_000)) * 3600),
        },
        // a creator given by key (Find similar) needs no known name
        Field::Creator if rule.op == Op::Is && Uuid::parse_str(rule.text.trim()).is_ok() => {
            Test::Creators(Uuid::parse_str(rule.text.trim()).into_iter().collect())
        }
        field => {
            let pattern = match pattern(rule.op, &rule.text.trim().to_lowercase()) {
                Ok(pattern) => pattern,
                Err(err) => {
                    // Escaped values cannot fail; only the size limit can.
                    log::warn!("advanced inventory search: rule skipped: {err}");
                    return None;
                }
            };
            if field == Field::Creator {
                Test::Creators(names.iter().filter(|(_, name)| pattern.is_match(name)).map(|(id, _)| *id).collect())
            } else {
                Test::Text(field, pattern)
            }
        }
    })
}

/// The pattern of a text rule. The value is escaped: only the fragments
/// added here are pattern syntax.
pub fn pattern(op: Op, value: &str) -> Result<Regex, regex::Error> {
    let v = regex::escape(value);
    let source = match op {
        Op::Contains => v,
        Op::Is => format!(r"(?:^|\s){v}(?:\s|$)"),
        Op::StartsWith => format!("^{v}"),
        Op::EndsWith => format!("{v}$"),
        Op::Pattern => format!("^{}$", v.replace(r"\*", ".*").replace(r"\?", ".")),
        Op::EndsInNumber => format!(r"{v}.*\d\)?\s*$"),
        Op::HasVersion => format!(r"{v}.*(?:\bv\d+(?:\.\d+)*\b|\b\d+(?:\.\d+)+\b)"),
    };
    regex::RegexBuilder::new(&format!("(?s){source}")).size_limit(1 << 20).build()
}

fn eval(node: &Compiled, s: &Subject, tags: &Tags) -> bool {
    match node {
        // a rule that cannot speak about folders is false for one, negated
        // or not: in an Any group the other rules decide
        Compiled::Test(test, _) if s.folder && !test.applies_to_folders() => false,
        Compiled::Test(test, not) => run(test, s, tags) != *not,
        Compiled::Group { any, not, nodes } => {
            let hit = if nodes.is_empty() {
                true
            } else if *any {
                nodes.iter().any(|n| eval(n, s, tags))
            } else {
                nodes.iter().all(|n| eval(n, s, tags))
            };
            hit != *not
        }
    }
}

fn run(test: &Test, s: &Subject, tags: &Tags) -> bool {
    let held = || s.tag_subject.map_or(&[][..], |id| tags.of(id));
    match test {
        Test::Text(field, pattern) => match field {
            Field::Name => pattern.is_match(s.name),
            Field::Description => !s.folder && pattern.is_match(s.desc),
            Field::Uuid => pattern.is_match(&s.id.to_string()),
            Field::Folder => pattern.is_match(s.parent_name),
            _ => false,
        },
        Test::Creators(ids) => !s.folder && ids.contains(&s.creator),
        Test::Types(bits) => !s.folder && (0..32).contains(&s.kind) && bits & (1_u32 << s.kind) != 0,
        Test::Rights(bits) => !s.folder && s.owner_mask & bits == *bits,
        Test::Worn => !s.folder && s.worn,
        Test::Link => !s.folder && s.linked,
        Test::Coalesced => !s.folder && s.coalesced,
        Test::Newer(cutoff) => s.date > 0 && s.date >= *cutoff,
        Test::Older(cutoff) => s.date > 0 && s.date <= *cutoff,
        Test::Tags(wanted) => !s.folder && held().iter().any(|tag| wanted.contains(tag)),
        Test::Tagged => !s.folder && !held().is_empty(),
    }
}

/// A name without its trailing version or number and the punctuation
/// before it ("Velvet Jacket v2.1" → "velvet jacket"), for Find similar.
pub fn name_stem(name: &str) -> String {
    static TAIL: std::sync::LazyLock<Regex> =
        std::sync::LazyLock::new(|| Regex::new(r"(?i)[\s\-_.#(\[]*(?:v?\d+(?:\.\d+)*[a-z]?)[)\]]?\s*$").expect("static pattern"));
    let lower = name.trim().to_lowercase();
    let stem = TAIL.replace(&lower, "");
    let stem = stem.trim();
    if stem.is_empty() { lower } else { stem.to_string() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::inventory::tags::{Change, Snapshot};

    fn subject(name: &str) -> Subject<'_> {
        Subject {
            id: Uuid::from_u128(7),
            folder: false,
            name,
            desc: "",
            parent_name: "",
            creator: Uuid::nil(),
            kind: 6,
            owner_mask: 0,
            worn: false,
            linked: false,
            coalesced: false,
            date: 1000,
            tag_subject: None,
        }
    }

    /// A matcher over no tags, for the rules that ask nothing about them.
    fn matcher(query: &SmartQuery, names: &HashMap<Uuid, String>, recent: i64, time: i64) -> Matcher<'static> {
        Matcher::new(query, names, recent, time, Box::leak(Box::new(Tags::memory())))
    }

    fn one(rule: Rule) -> SmartQuery {
        SmartQuery {
            root: Group {
                nodes: vec![Node::Rule(rule)],
                ..Group::default()
            },
        }
    }

    fn hit(rule: Rule, name: &str) -> bool {
        matcher(&one(rule), &HashMap::new(), 0, 0).matches(&subject(name))
    }

    #[test]
    fn text_ops_match_as_named_and_values_are_never_patterns() {
        assert!(hit(Rule::text(Field::Name, Op::Contains, "Jack"), "velvet jacket"));
        assert!(hit(Rule::text(Field::Name, Op::Is, "jacket"), "velvet jacket v2"));
        assert!(!hit(Rule::text(Field::Name, Op::Is, "jack"), "velvet jacket"));
        assert!(hit(Rule::text(Field::Name, Op::StartsWith, "velvet"), "velvet jacket"));
        assert!(!hit(Rule::text(Field::Name, Op::StartsWith, "jacket"), "velvet jacket"));
        assert!(hit(Rule::text(Field::Name, Op::EndsWith, "jacket"), "velvet jacket"));
        assert!(hit(Rule::text(Field::Name, Op::Pattern, "v*t ja?ket"), "velvet jacket"));
        assert!(!hit(Rule::text(Field::Name, Op::Pattern, "velvet"), "velvet jacket"));
        // Pattern syntax in a value is literal text.
        assert!(hit(Rule::text(Field::Name, Op::Contains, "a.b*"), "x a.b* y"));
        assert!(!hit(Rule::text(Field::Name, Op::Contains, "a.b*"), "axbbb"));
        assert!(!hit(Rule::text(Field::Name, Op::Pattern, "a.c"), "abc"));
        assert!(hit(Rule::text(Field::Name, Op::Contains, "(1)"), "copy (1)"));
    }

    #[test]
    fn numbers_and_versions_are_recognised_after_an_optional_value() {
        let number = |text: &str, name: &str| hit(Rule::text(Field::Name, Op::EndsInNumber, text), name);
        assert!(number("", "box 12"));
        assert!(number("", "box (3)"));
        assert!(!number("", "box"));
        assert!(number("box", "box 4"));
        assert!(!number("hat", "box 4"));
        let version = |text: &str, name: &str| hit(Rule::text(Field::Name, Op::HasVersion, text), name);
        assert!(version("", "hud v2"));
        assert!(version("", "hud 1.2.3 (boxed)"));
        assert!(version("hud", "hud v1.4"));
        assert!(!version("", "hud 2"));
        assert!(!version("", "velvet"));
    }

    #[test]
    fn groups_join_rules_with_all_any_and_not() {
        let rule = |t: &str| Node::Rule(Rule::text(Field::Name, Op::Contains, t));
        let query = |any, not, nodes| SmartQuery {
            root: Group { any, not, nodes },
        };
        let run = |q: &SmartQuery, name: &str| matcher(q, &HashMap::new(), 0, 0).matches(&subject(name));
        let both = query(false, false, vec![rule("hat"), rule("red")]);
        assert!(run(&both, "red hat"));
        assert!(!run(&both, "red shoe"));
        let either = query(true, false, vec![rule("hat"), rule("shoe")]);
        assert!(run(&either, "red shoe"));
        assert!(!run(&either, "red coat"));
        let neither = query(true, true, vec![rule("hat"), rule("shoe")]);
        assert!(run(&neither, "red coat"));
        let mut not_red = Rule::text(Field::Name, Op::Contains, "red");
        not_red.not = true;
        let nested = query(
            false,
            false,
            vec![
                Node::Rule(not_red),
                Node::Group(Group {
                    any: true,
                    not: false,
                    nodes: vec![rule("hat"), rule("shoe")],
                }),
            ],
        );
        assert!(run(&nested, "blue hat"));
        assert!(!run(&nested, "red hat"));
        assert!(!run(&nested, "blue coat"));
    }

    #[test]
    fn blank_rules_are_left_out_and_an_empty_query_matches_everything() {
        let blank = Rule::text(Field::Name, Op::Contains, "  ");
        assert!(blank.is_blank());
        assert!(one(blank.clone()).is_empty());
        let either = SmartQuery {
            root: Group {
                any: true,
                not: false,
                nodes: vec![Node::Rule(blank), Node::Rule(Rule::text(Field::Name, Op::Contains, "hat"))],
            },
        };
        // The blank rule must not make the OR match everything.
        let m = matcher(&either, &HashMap::new(), 0, 0);
        assert!(m.matches(&subject("hat")));
        assert!(!m.matches(&subject("shoe")));
        assert!(matcher(&SmartQuery::default(), &HashMap::new(), 0, 0).matches(&subject("anything")));
    }

    #[test]
    fn creator_given_by_key_needs_no_name() {
        let key = Uuid::from_u128(7);
        let m = matcher(&one(Rule::text(Field::Creator, Op::Is, &key.to_string())), &HashMap::new(), 0, 0);
        let mut s = subject("hat");
        s.creator = key;
        assert!(m.matches(&s));
        s.creator = Uuid::from_u128(8);
        assert!(!m.matches(&s));
    }

    #[test]
    fn creators_resolve_by_name_once_and_item_facts_are_rules() {
        let alice = Uuid::from_u128(1);
        let names = HashMap::from([(alice, "Alice Doe".to_string()), (Uuid::from_u128(2), "Bob".to_string())]);
        let m = matcher(&one(Rule::text(Field::Creator, Op::StartsWith, "alice")), &names, 0, 0);
        let mut s = subject("hat");
        s.creator = alice;
        assert!(m.matches(&s));
        s.creator = Uuid::from_u128(2);
        assert!(!m.matches(&s));

        let mut types = Rule::of(Field::Type);
        types.bits = 1 << 0;
        assert!(!hit(types.clone(), "hat"));
        types.bits |= 1 << 6;
        assert!(hit(types, "hat"));
        let mut rights = Rule::of(Field::Permissions);
        rights.bits = 0b11;
        let mut s = subject("hat");
        s.owner_mask = 0b111;
        assert!(matcher(&one(rights), &HashMap::new(), 0, 0).matches(&s));
        let mut worn = Rule::of(Field::Worn);
        worn.not = true;
        assert!(hit(worn, "hat"));
        let mut old = Rule::of(Field::Date);
        old.age = Age::Older;
        old.hours = 1;
        assert!(matcher(&one(old), &HashMap::new(), 0, 7200).matches(&subject("hat")));
    }

    #[test]
    fn folders_match_only_rules_that_can_speak_about_them() {
        let mut folder = subject("hats");
        folder.folder = true;
        assert!(matcher(&one(Rule::text(Field::Name, Op::Contains, "hat")), &HashMap::new(), 0, 0).matches(&folder));
        let mut not_texture = Rule::of(Field::Type);
        not_texture.bits = 1 << 0;
        not_texture.not = true;
        assert!(!matcher(&one(not_texture.clone()), &HashMap::new(), 0, 0).matches(&folder));
        // quick search on All, taken to advanced: folders still match by name
        let all = SmartQuery::from_quick("hat", super::super::view::SearchField::All);
        assert!(matcher(&all, &HashMap::new(), 0, 0).matches(&folder));
        // in an Any group, a negated rule folders cannot have stays false
        let mut any = one(Rule::text(Field::Name, Op::Contains, "shoe"));
        any.root.any = true;
        any.root.nodes.push(Node::Rule(not_texture));
        assert!(!matcher(&any, &HashMap::new(), 0, 0).matches(&folder));
    }

    #[test]
    fn quick_search_converts_to_rules() {
        use super::super::view::SearchField;
        assert!(SmartQuery::from_quick(" ", SearchField::Name).is_empty());
        let q = SmartQuery::from_quick("red+hat", SearchField::Name);
        assert_eq!(q.root.nodes.len(), 2);
        let m = matcher(&q, &HashMap::new(), 0, 0);
        assert!(m.matches(&subject("red top hat")));
        assert!(!m.matches(&subject("red shoe")));
        let exact = SmartQuery::from_quick("\"hat\"", SearchField::Name);
        assert_eq!(exact.root.nodes, [Node::Rule(Rule::text(Field::Name, Op::Is, "hat"))]);
        let all = SmartQuery::from_quick("hat", SearchField::All);
        let Node::Group(group) = &all.root.nodes[0] else {
            panic!("All is a group")
        };
        assert!(group.any && group.nodes.len() == 4);
    }

    fn path(text: &str) -> TagPath {
        TagPath::parse(text).unwrap()
    }

    /// Items 1 to 5 tagged `clothing`, `clothing.accessory.necklace`,
    /// `clothing-old`, `jewelry.necklace` and nothing.
    fn tagged() -> Tags {
        let mut tags = Tags::memory();
        for (item, tag) in [
            (1, "clothing"),
            (2, "clothing.accessory.necklace"),
            (3, "clothing-old"),
            (4, "jewelry.necklace"),
        ] {
            let items = vec![(Uuid::from_u128(item), Snapshot::default())];
            tags.apply(Change::Assign { items, tag: path(tag) }).unwrap();
        }
        tags.apply(Change::Create { tag: path("empty") }).unwrap();
        tags
    }

    /// The items of 1 to 5 the query keeps.
    fn kept(query: &SmartQuery, tags: &Tags) -> Vec<u128> {
        let names = HashMap::new();
        let matcher = Matcher::new(query, &names, 0, 0, tags);
        (1..=5)
            .filter(|item| {
                let mut s = subject("x");
                s.tag_subject = Some(Uuid::from_u128(*item));
                matcher.matches(&s)
            })
            .collect()
    }

    fn tag_rule(op: Op, value: &str) -> Rule {
        Rule::text(Field::Tag, op, value)
    }

    #[test]
    fn a_tag_rule_takes_the_tag_and_what_is_under_it() {
        let tags = tagged();
        let is = |value: &str| kept(&one(tag_rule(Op::Is, value)), &tags);
        assert_eq!(is("clothing"), [1, 2], "not clothing-old, which only starts alike");
        assert_eq!(is(" Clothing.* "), [1, 2], "as a typed tag is read");
        assert_eq!(is("clothing.accessory"), [2]);
        assert_eq!(is("empty"), Vec::<u128>::new());
        assert_eq!(is("cloth"), Vec::<u128>::new(), "a path is whole");
        assert_eq!(is("cloth*"), Vec::<u128>::new(), "a wildcard is no part of a tag");
        for op in [Op::Contains, Op::EndsInNumber] {
            let rule = tag_rule(op, "clothing");
            assert_eq!(rule.effective_op(), Op::Is);
            assert_eq!(kept(&one(rule), &tags), [1, 2], "another operator is read as is or under");
        }
    }

    #[test]
    fn a_tag_pattern_matches_whole_paths() {
        let tags = tagged();
        let pattern = |value: &str| kept(&one(tag_rule(Op::Pattern, value)), &tags);
        assert_eq!(pattern("clothing"), [1]);
        assert_eq!(pattern("Clothing.*"), [2], "strictly under");
        assert_eq!(pattern("*.necklace"), [2, 4]);
        assert_eq!(pattern("clothing?old"), [3]);
        assert_eq!(pattern("nothing*"), Vec::<u128>::new());
    }

    #[test]
    fn unknown_and_negated_tags_and_tagged_entries() {
        let tags = tagged();
        let unknown = tag_rule(Op::Is, "hats");
        assert!(tag_unknown(&unknown, &tags));
        assert!(!tag_unknown(&tag_rule(Op::Is, "empty"), &tags), "a tag of no item is known");
        assert!(!tag_unknown(&tag_rule(Op::Pattern, "*.necklace"), &tags));
        assert!(tag_unknown(&tag_rule(Op::Pattern, "*.ring"), &tags));
        assert!(!tag_unknown(&tag_rule(Op::Is, " "), &tags), "a blank rule says nothing");
        assert_eq!(kept(&one(unknown.clone()), &tags), Vec::<u128>::new());
        let mut not = unknown;
        not.not = true;
        assert_eq!(kept(&one(not), &tags), [1, 2, 3, 4, 5]);
        assert_eq!(kept(&one(Rule::of(Field::Tagged)), &tags), [1, 2, 3, 4]);
        let mut untagged = Rule::of(Field::Tagged);
        untagged.not = true;
        assert!(!untagged.is_blank());
        assert_eq!(kept(&one(untagged), &tags), [5]);
        assert_eq!(Rule::of(Field::Tag).op, Op::Is);
        assert!(Rule::of(Field::Tag).is_blank());
        assert!(
            tag_rule(Op::HasVersion, "").is_blank(),
            "no operator makes a tag rule without a tag"
        );
    }

    #[test]
    fn folders_never_match_a_tag_rule() {
        let tags = tagged();
        let mut folder = subject("x");
        folder.folder = true;
        folder.tag_subject = Some(Uuid::from_u128(1));
        let mut not = tag_rule(Op::Is, "clothing");
        not.not = true;
        for rule in [tag_rule(Op::Is, "clothing"), not, Rule::of(Field::Tagged)] {
            let query = one(rule);
            assert!(query.uses_tags());
            assert!(!Matcher::new(&query, &HashMap::new(), 0, 0, &tags).matches(&folder));
        }
        assert!(!one(Rule::of(Field::Tag)).uses_tags(), "a blank rule asks nothing");
    }

    #[test]
    fn tag_rules_follow_a_rename() {
        let renamed = |op: Op, value: &str| {
            let mut query = one(tag_rule(op, value));
            let changed = query.rename_tag(&path("clothing"), &path("wear.old"));
            let Node::Rule(rule) = &query.root.nodes[0] else { panic!("a rule") };
            assert_eq!(changed, rule.text != value, "{value}");
            rule.text.clone()
        };
        assert_eq!(renamed(Op::Is, "clothing"), "wear.old");
        assert_eq!(renamed(Op::Is, "Clothing.Accessory"), "wear.old.accessory");
        assert_eq!(renamed(Op::Contains, "clothing"), "wear.old");
        assert_eq!(renamed(Op::Is, "clothing-old"), "clothing-old");
        assert_eq!(renamed(Op::Pattern, "clothing"), "wear.old");
        assert_eq!(renamed(Op::Pattern, "clothing.*"), "wear.old.*");
        assert_eq!(renamed(Op::Pattern, "clothing.*.necklace"), "wear.old.*.necklace");
        assert_eq!(renamed(Op::Pattern, "*.clothing"), "*.clothing");
        assert_eq!(renamed(Op::Pattern, "clothing*"), "clothing*");

        // in a nested group too, and only in Tag rules
        let mut query = SmartQuery::default();
        query.root.nodes = vec![
            Node::Rule(Rule::text(Field::Name, Op::Is, "clothing")),
            Node::Group(Group {
                nodes: vec![Node::Rule(tag_rule(Op::Is, "clothing"))],
                ..Group::default()
            }),
        ];
        assert!(query.rename_tag(&path("clothing"), &path("wear")));
        assert_eq!(query.root.nodes[0], Node::Rule(Rule::text(Field::Name, Op::Is, "clothing")));
        let mut wanted = SmartQuery::tagged_under(&path("wear"));
        assert_eq!(query.root.nodes[1], Node::Group(wanted.root.clone()));
        assert!(!wanted.rename_tag(&path("clothing"), &path("x")));
    }

    #[test]
    fn tag_rules_survive_a_save() {
        let mut query = SmartQuery::tagged_under(&path("clothing"));
        query.root.nodes.push(Node::Rule(Rule::of(Field::Tagged)));
        let saved = serde_json::to_string(&query).unwrap();
        assert_eq!(serde_json::from_str::<SmartQuery>(&saved).unwrap(), query);
    }

    #[test]
    fn name_stems_drop_trailing_versions_and_numbers() {
        assert_eq!(name_stem("Velvet Jacket v2.1"), "velvet jacket");
        assert_eq!(name_stem("Box (3)"), "box");
        assert_eq!(name_stem("HUD 1.2.3"), "hud");
        assert_eq!(name_stem("Hair_04"), "hair");
        assert_eq!(name_stem("Plain hat"), "plain hat");
        assert_eq!(name_stem("2024"), "2024");
    }

    #[test]
    fn items_query_matches_exactly_its_ids() {
        let (a, b) = (Uuid::from_u128(7), Uuid::from_u128(8));
        let m = matcher(&SmartQuery::items(&[a, b]), &HashMap::new(), 0, 0);
        let mut s = subject("chair");
        assert!(m.matches(&s));
        s.id = b;
        assert!(m.matches(&s));
        s.id = Uuid::from_u128(0x70);
        assert!(!m.matches(&s), "an id is matched whole, never as a part");
    }
}
