//! What a search finds: its rules run through the inventory window's matcher
//! (`ui::inventory::smart`), after each of its relations (the items beside,
//! the folders around) was worked out as the entries that satisfy it. So a
//! search costs a few passes over the inventory, never items by items, and a
//! relation stands under `any` and `not` like a rule.
//!
//! A relation looks only at what the search looks at, and never at what is
//! withheld: it finds no calling card and no landmark while they are not
//! shared, so that no answer tells of one.

use super::query::{self, Named, Node, Over};
use super::{Links, Look, Read, is_link};
use crate::ui::inventory::smart::{Field, Input, Matcher, Subject, Texts};
use crate::world::inventory::{Folder, actions, tags};
use aurora_mcp::Refusal;
use aurora_net::inventory::InvItem;
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

/// Where one search looks.
pub(super) struct Space<'a> {
    look: &'a Look<'a>,
    scope: &'a HashSet<Uuid>,
    /// The items there, links as the search wants them.
    items: Vec<&'a InvItem>,
    folders: Vec<&'a Folder>,
    /// The names of the folders there and of those that hold them, in lower
    /// case.
    names: HashMap<Uuid, String>,
    time: i64,
}

/// The items of a folder that match: an entry is not beside itself.
#[derive(Clone, Copy)]
enum Matches {
    One(Uuid),
    Several,
}

impl<'a> Space<'a> {
    pub fn new(look: &'a Look<'a>, scope: &'a HashSet<Uuid>, links: Links, time: i64) -> Space<'a> {
        let inv = look.inv;
        let wanted = |it: &&InvItem| {
            scope.contains(&it.parent)
                && match links {
                    Links::Exclude => !is_link(it),
                    Links::Only => is_link(it),
                    Links::Include => true,
                }
        };
        let folders: Vec<&Folder> = scope.iter().filter_map(|id| inv.folders.get(id)).collect();
        let names = folders
            .iter()
            .flat_map(|folder| [folder.info.id, folder.info.parent])
            .filter_map(|id| Some((id, inv.folders.get(&id)?.info.name.to_lowercase())))
            .collect();
        Space {
            look,
            scope,
            items: inv.items.values().filter(wanted).collect(),
            folders,
            names,
            time,
        }
    }

    /// The matcher of a tree, its relations worked out. None: everything.
    pub fn matcher(&self, tree: Option<&Node>, over: Over) -> Read<Matcher<'a>> {
        let input = match tree {
            Some(tree) => self.input(tree, over)?,
            None => Input::Group {
                any: false,
                not: false,
                nodes: Vec::new(),
            },
        };
        // each text was compiled once as it was read: never here
        Matcher::from_input(&input, self.time, &self.look.inv.tags).ok_or(Refusal::BadArguments("A text is too complex a pattern."))
    }

    fn input(&self, node: &Node, over: Over) -> Read<Input> {
        if let Some(rule) = query::rule(node) {
            return Ok(Input::Rule(rule));
        }
        let group = |any, not, nodes: &[Node]| {
            let nodes = nodes.iter().map(|node| self.input(node, over)).collect::<Read<_>>()?;
            Ok(Input::Group { any, not, nodes })
        };
        match node {
            Node::Any(nodes) => group(true, false, nodes),
            Node::Not(node) => group(false, true, std::slice::from_ref(node)),
            Node::Beside(node) => self.beside(node, over),
            Node::Inside { direct, of } => self.inside(*direct, of, over),
            Node::NamedAsFolder(_, named) => Ok(self.named(*named, over)),
            Node::InSet(_, set) => {
                let ids = set.ids().iter().copied();
                // one found while it was shared, which it is no more
                Ok(Input::Ids(ids.filter(|id| !self.withheld(*id)).collect()))
            }
            Node::All(nodes) => group(false, false, nodes),
            // the rules are done above
            _ => Err(Refusal::BadArguments("An unknown rule.")),
        }
    }

    fn withheld(&self, id: Uuid) -> bool {
        let item = self.look.inv.items.get(&id);
        !self.look.friends_and_places && item.is_some_and(|it| self.look.personal(it))
    }

    /// The items that match `matcher`, which was made of `tree`: only what its
    /// rules read is looked up. Those withheld are among them: whoever asks
    /// leaves them out.
    pub fn matching(&self, matcher: &Matcher, tree: Option<&Node>) -> Vec<&'a InvItem> {
        let described = tree.is_some_and(Node::reads_descriptions);
        let tagged = tree.is_some_and(Node::reads_tags);
        self.items
            .par_iter()
            .copied()
            .filter(|it| self.with_item(it, described, tagged, |subject| matcher.matches(subject)))
            .collect()
    }

    pub fn matched(&self, matcher: &Matcher, it: &InvItem) -> Vec<Field> {
        self.with_item(it, true, true, |subject| matcher.matched(subject))
    }

    fn with_item<T>(&self, it: &InvItem, described: bool, tagged: bool, read: impl FnOnce(&Subject) -> T) -> T {
        let name = it.name.to_lowercase();
        let desc = if described { it.desc.to_lowercase() } else { String::new() };
        let texts = Texts {
            name: &name,
            desc: &desc,
            parent_name: self.name(it.parent),
        };
        let mut subject = Subject::item(self.look.inv, it, texts, self.look.worn, it.created_at);
        if tagged {
            subject.tag_subject = tags::subject(self.look.inv, it.id);
        }
        read(&subject)
    }

    /// The folders that match, those the search starts from included.
    pub fn matching_folders(&self, matcher: &Matcher) -> Vec<&'a Folder> {
        let matches = |folder: &&Folder| matcher.matches(&self.folder(folder));
        self.folders.iter().copied().filter(matches).collect()
    }

    pub fn matched_folder(&self, matcher: &Matcher, folder: &Folder) -> Vec<Field> {
        matcher.matched(&self.folder(folder))
    }

    fn folder(&self, folder: &Folder) -> Subject<'_> {
        Subject {
            id: folder.info.id,
            folder: true,
            name: self.name(folder.info.id),
            desc: "",
            parent_name: self.name(folder.info.parent),
            creator: Uuid::nil(),
            kind: -1,
            owner_mask: 0,
            worn: false,
            linked: false,
            coalesced: false,
            date: 0,
            tag_subject: None,
        }
    }

    fn name(&self, folder: Uuid) -> &str {
        self.names.get(&folder).map_or("", String::as_str)
    }

    /// The entries the search chooses among that `holds` is true of, by their
    /// id, their folder and their name; none that is withheld.
    fn entries(&self, over: Over, holds: impl Fn(Uuid, Uuid, &str) -> bool + Sync) -> Input {
        Input::Ids(match over {
            Over::Items => self
                .items
                .par_iter()
                .filter(|it| holds(it.id, it.parent, &it.name) && !self.withheld(it.id))
                .map(|it| it.id)
                .collect(),
            Over::Folders => self
                .folders
                .iter()
                .filter(|folder| holds(folder.info.id, folder.info.parent, &folder.info.name))
                .map(|folder| folder.info.id)
                .collect(),
        })
    }

    fn beside(&self, node: &Node, over: Over) -> Read<Input> {
        let matcher = self.matcher(Some(node), Over::Items)?;
        let mut by_folder: HashMap<Uuid, Matches> = HashMap::new();
        for it in self.matching(&matcher, Some(node)) {
            if self.withheld(it.id) {
                continue;
            }
            by_folder
                .entry(it.parent)
                .and_modify(|matches| *matches = Matches::Several)
                .or_insert(Matches::One(it.id));
        }
        Ok(self.entries(over, |id, parent, _| match by_folder.get(&parent) {
            Some(Matches::Several) => true,
            Some(Matches::One(only)) => *only != id,
            None => false,
        }))
    }

    fn inside(&self, direct: bool, node: &Node, over: Over) -> Read<Input> {
        let matcher = self.matcher(Some(node), Over::Folders)?;
        let mut holders: HashSet<Uuid> = HashSet::new();
        let mut todo = self.matching_folders(&matcher);
        while let Some(folder) = todo.pop() {
            if holders.insert(folder.info.id) && !direct {
                let under = folder.children.iter().filter(|id| self.scope.contains(id));
                todo.extend(under.filter_map(|id| self.look.inv.folders.get(id)));
            }
        }
        Ok(self.entries(over, |_, parent, _| holders.contains(&parent)))
    }

    fn named(&self, named: Named, over: Over) -> Input {
        let mut by_name: HashMap<&str, Vec<Uuid>> = HashMap::new();
        for folder in &self.folders {
            let name = self.name(folder.info.id).trim();
            if !name.is_empty() {
                by_name.entry(name).or_default().push(folder.info.id);
            }
        }
        self.entries(over, |id, parent, name| {
            let Some(folders) = by_name.get(name.trim().to_lowercase().as_str()) else {
                return false;
            };
            let holds = || actions::ancestors(self.look.inv, parent).any(|above| folders.contains(&above));
            let another = folders.iter().any(|folder| *folder != id);
            match named {
                Named::Inside => holds(),
                Named::Outside => another && !holds(),
                Named::Either => another,
            }
        })
    }
}
