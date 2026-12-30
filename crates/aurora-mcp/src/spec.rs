//! What a tool declares about itself. The core knows no tool by name: it
//! applies the rules of what the tool declares, from closed sets a tool
//! cannot extend, and refuses a declaration that contradicts itself.

use crate::land::Coverage;
use serde_json::{Value, json};

/// A property of a tool that matters to the rules (`policy::RULES`). Closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u16)]
pub enum Flag {
    /// Its output may hold other residents' data.
    ExposesThirdParty,
    /// Changes data kept on this PC only.
    ChangesLocal,
    /// Sends something to the grid.
    ReachesGrid,
    /// Other residents see the result.
    VisibleToOthers,
    /// Changes what the user's own avatar wears. Others see it, but nothing
    /// is placed on any land: it asks for no right to build, and is asked for
    /// every time.
    ChangesOwnAvatar,
    /// Cannot be undone.
    Irreversible,
    /// Is about scripts (writes, compiles, resets one or sets it running):
    /// always refused, declared so that it is said. Wearing an object that
    /// holds scripts is not that: nearly every object does.
    RunsScripts,
    /// Would cost money: always refused, declared so that it is said.
    CostsMoney,
    /// Its answer holds pictures drawn by the viewer. It changes nothing, yet
    /// the user is asked every time: nothing they choose for the session
    /// stands for it.
    SendsImage,
}

impl Flag {
    pub const ALL: [Flag; 9] = [
        Flag::ExposesThirdParty,
        Flag::ChangesLocal,
        Flag::ReachesGrid,
        Flag::VisibleToOthers,
        Flag::ChangesOwnAvatar,
        Flag::Irreversible,
        Flag::RunsScripts,
        Flag::CostsMoney,
        Flag::SendsImage,
    ];
}

/// A set of [`Flag`]s.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Flags(u16);

impl Flags {
    pub const NONE: Flags = Flags(0);

    pub const fn of(flags: &[Flag]) -> Flags {
        let mut bits = 0;
        let mut i = 0;
        while i < flags.len() {
            bits |= 1 << flags[i] as u16;
            i += 1;
        }
        Flags(bits)
    }

    pub const fn has(self, flag: Flag) -> bool {
        self.0 & (1 << flag as u16) != 0
    }

    /// Whether the tool changes something, here or in the world.
    pub const fn writes(self) -> bool {
        self.has(Flag::ChangesLocal) || self.has(Flag::ReachesGrid) || self.has(Flag::VisibleToOthers) || self.has(Flag::ChangesOwnAvatar)
    }

    /// Whether other residents see the result: what is counted for the day.
    pub const fn seen(self) -> bool {
        self.has(Flag::VisibleToOthers) || self.has(Flag::ChangesOwnAvatar)
    }
}

/// What must be true before the tool is called. Closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Requirement {
    /// The user may build on the land the call's target covers.
    BuildRightOnTarget(Coverage),
    /// A build area exists, is valid, and the user may build on all of it.
    ValidBuildArea,
}

/// A group of tools the user grants together. A provider may add one; it is
/// then granted apart, never by the approval of the connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Scope(pub &'static str);

impl Scope {
    /// The link itself: status, jobs, undo.
    pub const LINK: Scope = Scope("link");
    pub const INVENTORY: Scope = Scope("inventory");
    pub const WORLD: Scope = Scope("world");
    pub const BUILD: Scope = Scope("build");

    /// Those the approval of the connection grants.
    pub const BUILT_IN: [Scope; 4] = [Scope::LINK, Scope::INVENTORY, Scope::WORLD, Scope::BUILD];

    pub fn is_built_in(self) -> bool {
        Scope::BUILT_IN.contains(&self)
    }
}

/// What the ids of a result set or of a call name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntityKind {
    Item,
    Folder,
    Object,
}

impl EntityKind {
    pub const ALL: [EntityKind; 3] = [EntityKind::Item, EntityKind::Folder, EntityKind::Object];

    pub fn name(self) -> &'static str {
        match self {
            EntityKind::Item => "item",
            EntityKind::Folder => "folder",
            EntityKind::Object => "object",
        }
    }

    pub fn from_name(name: &str) -> Option<EntityKind> {
        EntityKind::ALL.into_iter().find(|k| k.name() == name)
    }
}

/// One tool, as its provider declares it.
#[derive(Debug, Clone, Copy)]
pub struct ToolSpec {
    /// `a-z`, `0-9` and `_`, 64 at most.
    pub name: &'static str,
    pub description: &'static str,
    /// The JSON Schema of its own arguments: an object, its `properties`
    /// listed. The arguments the core reads itself ([`CORE_ARGUMENTS`]) are
    /// added by the core.
    pub schema: fn() -> Value,
    pub scope: Scope,
    pub flags: Flags,
    pub requires: &'static [Requirement],
    /// The kinds of ids it takes, as `ids` or `set`; none: it takes neither.
    pub accepts: &'static [EntityKind],
    /// Its list argument whose entries each name their own things, for a call
    /// that does not do the same to all of them: the core then reads `ids`,
    /// `set` and `kind` in each entry. None: once, beside the arguments.
    pub each: Option<&'static str>,
    /// A change of this PC alone (a tag) that the user's choice for small
    /// changes may cover too, as it does the moves of their inventory: only
    /// for one that writes no word of the assistant's own without asking.
    pub small_changes: bool,
}

/// The arguments the core reads and checks: a tool never declares them.
pub const CORE_ARGUMENTS: [&str; 4] = ["target", "ids", "set", "kind"];

/// Why a declaration is not accepted: a mistake in the viewer's code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpecError {
    Name,
    Duplicate,
    Schema,
    /// The schema declares an argument the core reads itself.
    CoreArgument,
    /// Others see it, yet it does not say it reaches the grid.
    VisibleWithoutGrid,
    /// Changes the avatar, yet it does not say it reaches the grid.
    AvatarWithoutGrid,
    /// Irreversible, yet it changes nothing.
    IrreversibleRead,
    /// Shows other residents' data without a land rule to bound it.
    ThirdPartyWithoutLand,
    /// A write narrowed instead of refused where the user may not build.
    ClippedWrite,
    /// Others see it, without a land rule.
    VisibleWithoutLand,
    /// Sends a picture and changes something: the request would say one of
    /// the two.
    ImageAndChange,
    /// Counted with the small changes, yet not a change of the user's own
    /// inventory on this PC alone.
    NotSmall,
}

impl ToolSpec {
    pub fn coverage(&self) -> Option<Coverage> {
        self.requires.iter().find_map(|r| match r {
            Requirement::BuildRightOnTarget(coverage) => Some(*coverage),
            Requirement::ValidBuildArea => None,
        })
    }

    pub fn needs_area(&self) -> bool {
        self.requires.contains(&Requirement::ValidBuildArea)
    }

    /// Whether the declaration holds together.
    pub fn check(&self) -> Result<(), SpecError> {
        let named = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_';
        if self.name.is_empty() || self.name.len() > 64 || !self.name.chars().all(named) {
            return Err(SpecError::Name);
        }
        let schema = (self.schema)();
        if schema["type"] != "object" {
            return Err(SpecError::Schema);
        }
        let Some(properties) = schema["properties"].as_object() else {
            return Err(SpecError::Schema);
        };
        let mut own = vec![properties];
        if let Some(list) = self.each {
            own.push(
                schema["properties"][list]["items"]["properties"]
                    .as_object()
                    .ok_or(SpecError::Schema)?,
            );
        }
        let core = |own: &serde_json::Map<String, Value>| CORE_ARGUMENTS.iter().any(|name| own.contains_key(*name));
        if own.into_iter().any(core) {
            return Err(SpecError::CoreArgument);
        }
        let has = |flag| self.flags.has(flag);
        if has(Flag::VisibleToOthers) && !has(Flag::ReachesGrid) {
            return Err(SpecError::VisibleWithoutGrid);
        }
        if has(Flag::ChangesOwnAvatar) && !has(Flag::ReachesGrid) {
            return Err(SpecError::AvatarWithoutGrid);
        }
        if has(Flag::Irreversible) && !self.flags.writes() {
            return Err(SpecError::IrreversibleRead);
        }
        if has(Flag::ExposesThirdParty) && self.requires.is_empty() {
            return Err(SpecError::ThirdPartyWithoutLand);
        }
        if has(Flag::VisibleToOthers) && self.requires.is_empty() {
            return Err(SpecError::VisibleWithoutLand);
        }
        if self.flags.writes() && self.coverage() == Some(Coverage::Clip) {
            return Err(SpecError::ClippedWrite);
        }
        if has(Flag::SendsImage) && self.flags.writes() {
            return Err(SpecError::ImageAndChange);
        }
        if self.small_changes && !(self.scope == Scope::INVENTORY && self.flags == Flags::of(&[Flag::ChangesLocal])) {
            return Err(SpecError::NotSmall);
        }
        Ok(())
    }

    /// The schema the client sees: the tool's own arguments, and those the
    /// core reads for it.
    pub fn full_schema(&self) -> Value {
        let mut schema = (self.schema)();
        let Some(properties) = schema.get_mut("properties").and_then(Value::as_object_mut) else {
            return schema;
        };
        if self.coverage().is_some() {
            properties.insert("target".into(), crate::land::Target::schema());
        }
        // where the things are named: beside the arguments, or in each entry
        let named = match self.each {
            None => Some(&mut *properties),
            Some(list) => properties.get_mut(list).and_then(|list| {
                list["items"]["additionalProperties"] = json!(false);
                list["items"]["properties"].as_object_mut()
            }),
        };
        if let Some(properties) = named.filter(|_| !self.accepts.is_empty()) {
            let kinds: Vec<&str> = self.accepts.iter().map(|k| k.name()).collect();
            properties.insert(
                "ids".into(),
                json!({ "type": "array", "items": { "type": "string", "format": "uuid" }, "description": "What to act on, by id. Give this or `set`." }),
            );
            properties.insert(
                "set".into(),
                json!({ "type": "string", "description": "What to act on: the whole result set of an earlier search." }),
            );
            if kinds.len() > 1 {
                properties.insert(
                    "kind".into(),
                    json!({ "type": "string", "enum": kinds, "description": "What `ids` names." }),
                );
            }
        }
        schema["additionalProperties"] = json!(false);
        schema
    }

    /// The entry of `tools/list`.
    pub fn listing(&self) -> Value {
        json!({
            "name": self.name,
            "description": self.description,
            "inputSchema": self.full_schema(),
            "annotations": {
                "readOnlyHint": !self.flags.writes(),
                "destructiveHint": self.flags.has(Flag::Irreversible),
            },
        })
    }

    /// The arguments' shape: an object, without an argument the schema does
    /// not list, with those it requires. The values are the tool's to read.
    pub fn check_arguments(&self, args: &Value) -> Result<(), crate::Refusal> {
        ToolSpec::check_shape(&self.full_schema(), args)
    }

    pub(crate) fn check_shape(schema: &Value, args: &Value) -> Result<(), crate::Refusal> {
        use crate::Refusal::BadArguments;
        let Some(given) = args.as_object() else {
            return Err(BadArguments("The arguments must be an object."));
        };
        let known = |name: &String| schema["properties"].get(name).is_some();
        if !given.keys().all(known) {
            return Err(BadArguments("An argument is not one of this tool's."));
        }
        let required = schema["required"].as_array().map(Vec::as_slice).unwrap_or_default();
        if !required.iter().filter_map(Value::as_str).all(|name| given.contains_key(name)) {
            return Err(BadArguments("A required argument is missing."));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Refusal;

    fn no_arguments() -> Value {
        json!({ "type": "object", "properties": {} })
    }

    fn tool(flags: &[Flag], requires: &'static [Requirement]) -> ToolSpec {
        ToolSpec {
            name: "a_tool",
            description: "",
            schema: no_arguments,
            scope: Scope::WORLD,
            flags: Flags::of(flags),
            requires,
            accepts: &[],
            each: None,
            small_changes: false,
        }
    }

    const ALL: &[Requirement] = &[Requirement::BuildRightOnTarget(Coverage::All)];
    const CLIP: &[Requirement] = &[Requirement::BuildRightOnTarget(Coverage::Clip)];

    #[test]
    fn flags_are_told_apart() {
        for flag in Flag::ALL {
            let one = Flags::of(&[flag]);
            assert!(Flag::ALL.into_iter().all(|other| one.has(other) == (other == flag)));
        }
        assert!(!Flags::NONE.writes());
        assert!(!Flags::of(&[Flag::ExposesThirdParty]).writes());
        assert!(Flags::of(&[Flag::ReachesGrid]).writes(), "never told to the client as a question");
        assert!(Flags::of(&[Flag::ChangesLocal]).writes());
        assert!(Flags::of(&[Flag::VisibleToOthers]).writes());
        assert!(Flags::of(&[Flag::ChangesOwnAvatar]).writes());
        assert!(!Flags::of(&[Flag::SendsImage]).writes(), "a picture changes nothing");
        for flag in Flag::ALL {
            let seen = matches!(flag, Flag::VisibleToOthers | Flag::ChangesOwnAvatar);
            assert_eq!(Flags::of(&[flag]).seen(), seen, "{flag:?}");
        }
    }

    #[test]
    fn a_declaration_that_contradicts_itself_is_refused() {
        use Flag::*;
        assert_eq!(tool(&[], &[]).check(), Ok(()));
        assert_eq!(tool(&[VisibleToOthers], ALL).check(), Err(SpecError::VisibleWithoutGrid));
        assert_eq!(
            tool(&[VisibleToOthers, ReachesGrid], &[]).check(),
            Err(SpecError::VisibleWithoutLand)
        );
        assert_eq!(tool(&[VisibleToOthers, ReachesGrid], CLIP).check(), Err(SpecError::ClippedWrite));
        assert_eq!(tool(&[VisibleToOthers, ReachesGrid], ALL).check(), Ok(()));
        assert_eq!(tool(&[ChangesOwnAvatar], &[]).check(), Err(SpecError::AvatarWithoutGrid));
        assert_eq!(tool(&[ChangesOwnAvatar, ReachesGrid], &[]).check(), Ok(()), "no land is asked for");
        assert_eq!(tool(&[Irreversible], &[]).check(), Err(SpecError::IrreversibleRead));
        assert_eq!(tool(&[ExposesThirdParty], &[]).check(), Err(SpecError::ThirdPartyWithoutLand));
        assert_eq!(tool(&[ExposesThirdParty], CLIP).check(), Ok(()));
        assert_eq!(tool(&[SendsImage], &[]).check(), Ok(()));
        for change in [ChangesLocal, ReachesGrid] {
            assert_eq!(tool(&[SendsImage, change], &[]).check(), Err(SpecError::ImageAndChange));
        }
        let small = |scope, flags: &[Flag]| ToolSpec {
            small_changes: true,
            scope,
            ..tool(flags, &[])
        };
        assert_eq!(small(Scope::INVENTORY, &[ChangesLocal]).check(), Ok(()));
        assert_eq!(small(Scope::WORLD, &[ChangesLocal]).check(), Err(SpecError::NotSmall));
        assert_eq!(small(Scope::INVENTORY, &[ReachesGrid]).check(), Err(SpecError::NotSmall));
    }

    #[test]
    fn names_and_schemas_are_checked() {
        for name in ["", "Upper", "with space", "dash-ed"] {
            assert_eq!(ToolSpec { name, ..tool(&[], &[]) }.check(), Err(SpecError::Name), "{name:?}");
        }
        let array = ToolSpec {
            schema: || json!({ "type": "array" }),
            ..tool(&[], &[])
        };
        assert_eq!(array.check(), Err(SpecError::Schema));
        let own_target = ToolSpec {
            schema: || json!({ "type": "object", "properties": { "target": {} } }),
            ..tool(&[], CLIP)
        };
        assert_eq!(own_target.check(), Err(SpecError::CoreArgument));
        // nor in the entries of a list, which must be one of entries
        let listed = |schema| ToolSpec {
            schema,
            each: Some("moves"),
            ..tool(&[], &[])
        };
        let own_ids = listed(|| json!({ "type": "object", "properties": { "moves": { "items": { "properties": { "ids": {} } } } } }));
        assert_eq!(own_ids.check(), Err(SpecError::CoreArgument));
        assert_eq!(listed(no_arguments).check(), Err(SpecError::Schema));
    }

    #[test]
    fn the_core_adds_its_arguments_and_unknown_ones_are_refused() {
        let plain = tool(&[], &[]);
        assert!(plain.check_arguments(&json!({})).is_ok());
        for args in [json!({ "target": {} }), json!({ "set": "s1" }), json!([]), json!(null)] {
            assert!(matches!(plain.check_arguments(&args), Err(Refusal::BadArguments(_))), "{args}");
        }
        let full = ToolSpec {
            accepts: &[EntityKind::Item, EntityKind::Folder],
            each: None,
            small_changes: false,
            schema: || json!({ "type": "object", "properties": { "tag": {} }, "required": ["tag"] }),
            ..tool(&[], CLIP)
        };
        let properties = full.full_schema()["properties"].clone();
        for name in ["tag", "target", "ids", "set", "kind"] {
            assert!(properties.get(name).is_some(), "{name}");
        }
        assert!(full.check_arguments(&json!({ "tag": 1, "set": "s1" })).is_ok());
        assert!(full.check_arguments(&json!({ "set": "s1" })).is_err());
    }

    #[test]
    fn a_list_names_its_things_entry_by_entry() {
        let list = ToolSpec {
            accepts: &[EntityKind::Item, EntityKind::Folder],
            each: Some("moves"),
            small_changes: false,
            schema: || {
                let entry = json!({ "type": "object", "properties": { "to": {} }, "required": ["to"] });
                json!({ "type": "object", "properties": { "moves": { "type": "array", "items": entry } } })
            },
            ..tool(&[], &[])
        };
        assert_eq!(list.check(), Ok(()));
        let schema = list.full_schema();
        assert!(schema["properties"].get("ids").is_none(), "not for the whole call");
        let entry = &schema["properties"]["moves"]["items"];
        for name in ["to", "ids", "set", "kind"] {
            assert!(entry["properties"].get(name).is_some(), "{name}");
        }
        assert_eq!(entry["additionalProperties"], json!(false));
    }

    #[test]
    fn a_provider_scope_is_not_built_in() {
        assert!(Scope::BUILT_IN.into_iter().all(Scope::is_built_in));
        assert!(!Scope("tags").is_built_in());
    }
}
