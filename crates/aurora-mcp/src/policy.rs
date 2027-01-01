//! Whether a call may run: the rules of each property a tool declares, in
//! one table, all of them applied. A tool never takes part in the decision.
//!
//! The order of the answers: what is never allowed, RLVa, what the user has
//! not granted, then what the moment does not allow. The land (`land`) and
//! the ids come after, in `core`, as they need the arguments.

use crate::Refusal;
use crate::approval::Kind;
use crate::area::BuildArea;
use crate::budget::ObjectRoom;
use crate::session::Grants;
use crate::spec::{Flag, ToolSpec};

/// Whether somebody is at the computer: the whole computer's input, not the
/// viewer's (who directs an assistant types in its window). It can only
/// stop things, never allow one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Attended {
    Present,
    Away,
    /// The system does not say: taken as away.
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum AreaState {
    None,
    /// Drawn, but not usable now.
    Invalid,
    Valid(BuildArea),
}

/// What the viewer knows, at the moment of a decision.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Facts {
    /// Any RLVa restriction is held.
    pub rlva_held: bool,
    pub attended: Attended,
    pub area: AreaState,
    /// The room for new objects; None: not known, so none.
    pub room: Option<ObjectRoom>,
}

/// What one flag brings to a call.
struct Rule {
    flag: Flag,
    /// Never allowed, whatever the user grants.
    never: Option<Refusal>,
    /// Needs the world-read choice.
    world_read: bool,
    /// Needs somebody at the computer.
    attended: bool,
    /// Needs the user's approval, in this form.
    approval: Option<Kind>,
}

const PLAIN: Rule = Rule {
    flag: Flag::ExposesThirdParty,
    never: None,
    world_read: false,
    attended: false,
    approval: None,
};

/// One row for each flag.
const RULES: [Rule; 9] = [
    Rule {
        flag: Flag::ExposesThirdParty,
        world_read: true,
        ..PLAIN
    },
    Rule {
        flag: Flag::ChangesLocal,
        attended: true,
        approval: Some(Kind::Batch),
        ..PLAIN
    },
    Rule {
        flag: Flag::ReachesGrid,
        attended: true,
        // no change reaches the grid on a bare call, even one nobody else
        // sees (the user's own inventory). `may_run_unasked` is the one
        // exception
        approval: Some(Kind::Batch),
        ..PLAIN
    },
    Rule {
        flag: Flag::VisibleToOthers,
        attended: true,
        approval: Some(Kind::Plan),
        ..PLAIN
    },
    Rule {
        flag: Flag::ChangesOwnAvatar,
        attended: true,
        // a list, not a preview: what goes on and what comes off is named.
        // Never unasked: `may_run_unasked` takes a change of the inventory
        // and nothing more
        approval: Some(Kind::Batch),
        ..PLAIN
    },
    Rule {
        flag: Flag::Irreversible,
        attended: true,
        ..PLAIN
    },
    Rule {
        flag: Flag::RunsScripts,
        never: Some(Refusal::RunsScripts),
        ..PLAIN
    },
    Rule {
        flag: Flag::CostsMoney,
        never: Some(Refusal::CostsMoney),
        ..PLAIN
    },
    Rule {
        flag: Flag::SendsImage,
        // a request waits for an answer: with nobody there to read it, it is
        // refused rather than left on the screen
        attended: true,
        // asked every time: `may_run_unasked` takes no such approval
        approval: Some(Kind::Look),
        ..PLAIN
    },
];

/// What a call that may go on still owes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Verdict {
    /// The approval it needs, the strictest its flags ask for.
    pub approval: Option<Kind>,
    /// The build area, when the tool needs one.
    pub area: Option<BuildArea>,
}

/// Whether the tool needs somebody at the computer.
pub fn needs_attention(spec: &ToolSpec) -> bool {
    RULES.iter().any(|rule| rule.attended && spec.flags.has(rule.flag))
}

/// Whether the user's choice for the session can stand for the approval of a
/// small change: any change of their own inventory whose tool says so
/// ([`ToolSpec::unasked`]). What the tool says is checked against its flags,
/// and is nothing without the user's choice; the core still counts what
/// changes, and asks past [`crate::budget::SOFT_CAP`].
pub fn may_run_unasked(spec: &ToolSpec, grants: &Grants, approval: Kind) -> bool {
    grants.small_changes() && approval == Kind::Batch && spec.unasked && spec.changes_inventory()
}

/// Applies the rules of every flag of the tool.
pub fn evaluate(spec: &ToolSpec, grants: &Grants, facts: &Facts) -> Result<Verdict, Refusal> {
    let rules = || RULES.iter().filter(|rule| spec.flags.has(rule.flag));
    if let Some(why) = rules().find_map(|rule| rule.never) {
        return Err(why);
    }
    if facts.rlva_held {
        return Err(Refusal::RlvaHeld);
    }
    if !grants.has(spec.scope) {
        return Err(Refusal::ScopeNotGranted);
    }
    if rules().any(|rule| rule.world_read) && !grants.world_read() {
        return Err(Refusal::WorldReadOff);
    }
    if needs_attention(spec) && facts.attended != Attended::Present {
        return Err(Refusal::Away);
    }
    let area = match facts.area {
        AreaState::Valid(area) => Some(area),
        AreaState::Invalid if spec.needs_area() => return Err(Refusal::BuildAreaInvalid),
        AreaState::None if spec.needs_area() => return Err(Refusal::NoBuildArea),
        AreaState::Invalid | AreaState::None => None,
    };
    Ok(Verdict {
        approval: rules().filter_map(|rule| rule.approval).max(),
        area: area.filter(|_| spec.needs_area()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::land::Coverage;
    use crate::land::tests::REGION;
    use crate::session::Choice;
    use crate::spec::{Flags, Requirement, Scope};
    use serde_json::json;

    fn tool(flags: &[Flag]) -> ToolSpec {
        ToolSpec {
            name: "t",
            description: "",
            schema: || json!({ "type": "object", "properties": {} }),
            scope: Scope::WORLD,
            flags: Flags::of(flags),
            requires: &[Requirement::BuildRightOnTarget(Coverage::All)],
            accepts: &[],
            each: None,
            folders: false,
            sets_in: None,
            unasked: false,
        }
    }

    fn granted() -> Grants {
        let mut grants = Grants::default();
        grants.accept();
        grants.set(Choice::WorldRead, true);
        grants
    }

    const FINE: Facts = Facts {
        rlva_held: false,
        attended: Attended::Present,
        area: AreaState::None,
        room: None,
    };

    #[test]
    fn every_flag_has_its_row() {
        for (flag, rule) in Flag::ALL.into_iter().zip(&RULES) {
            assert_eq!(flag, rule.flag);
        }
    }

    #[test]
    fn scripts_and_money_are_never_allowed() {
        // whatever else is granted, and before anything else is said
        let rlva = Facts { rlva_held: true, ..FINE };
        for facts in [FINE, rlva] {
            assert_eq!(evaluate(&tool(&[Flag::RunsScripts]), &granted(), &facts), Err(Refusal::RunsScripts));
            assert_eq!(evaluate(&tool(&[Flag::CostsMoney]), &granted(), &facts), Err(Refusal::CostsMoney));
            for other in Flag::ALL {
                let both = tool(&[other, Flag::CostsMoney]);
                assert!(evaluate(&both, &granted(), &facts).is_err(), "{other:?}");
            }
        }
    }

    #[test]
    fn rlva_refuses_every_tool() {
        let facts = Facts { rlva_held: true, ..FINE };
        assert_eq!(evaluate(&tool(&[]), &granted(), &facts), Err(Refusal::RlvaHeld));
        for flag in Flag::ALL {
            assert!(evaluate(&tool(&[flag]), &granted(), &facts).is_err(), "{flag:?}");
        }
    }

    #[test]
    fn the_scope_and_the_world_must_be_granted() {
        assert_eq!(evaluate(&tool(&[]), &Grants::default(), &FINE), Err(Refusal::ScopeNotGranted));
        let mut grants = Grants::default();
        grants.accept();
        assert!(evaluate(&tool(&[]), &grants, &FINE).is_ok());
        let world = tool(&[Flag::ExposesThirdParty]);
        assert_eq!(evaluate(&world, &grants, &FINE), Err(Refusal::WorldReadOff));
        assert!(evaluate(&world, &granted(), &FINE).is_ok());
        let own = ToolSpec {
            scope: Scope("tags"),
            ..tool(&[])
        };
        assert_eq!(evaluate(&own, &granted(), &FINE), Err(Refusal::ScopeNotGranted));
    }

    #[test]
    fn nothing_changes_while_the_user_is_away() {
        for attended in [Attended::Away, Attended::Unknown] {
            let facts = Facts { attended, ..FINE };
            for flag in [
                Flag::ChangesLocal,
                Flag::ReachesGrid,
                Flag::VisibleToOthers,
                Flag::ChangesOwnAvatar,
                Flag::Irreversible,
                Flag::SendsImage,
            ] {
                assert_eq!(evaluate(&tool(&[flag]), &granted(), &facts), Err(Refusal::Away), "{flag:?}");
            }
            assert!(evaluate(&tool(&[]), &granted(), &facts).is_ok(), "reading goes on");
            assert!(evaluate(&tool(&[Flag::ExposesThirdParty]), &granted(), &facts).is_ok());
        }
    }

    #[test]
    fn the_strictest_approval_wins() {
        let approval = |flags: &[Flag]| evaluate(&tool(flags), &granted(), &FINE).expect("allowed").approval;
        assert_eq!(approval(&[]), None);
        assert_eq!(approval(&[Flag::ExposesThirdParty]), None);
        assert_eq!(approval(&[Flag::SendsImage]), Some(Kind::Look));
        assert_eq!(approval(&[Flag::ReachesGrid]), Some(Kind::Batch));
        assert_eq!(approval(&[Flag::ChangesLocal]), Some(Kind::Batch));
        assert_eq!(approval(&[Flag::ChangesOwnAvatar, Flag::ReachesGrid]), Some(Kind::Batch));
        assert_eq!(approval(&[Flag::VisibleToOthers, Flag::ReachesGrid]), Some(Kind::Plan));
        assert_eq!(approval(&[Flag::ChangesLocal, Flag::VisibleToOthers]), Some(Kind::Plan));
    }

    #[test]
    fn only_a_small_change_of_the_inventory_can_run_unasked() {
        let of = |scope, flags: &[Flag]| ToolSpec {
            scope,
            requires: &[],
            unasked: true,
            ..tool(flags)
        };
        let inventory = |flags: &[Flag]| of(Scope::INVENTORY, flags);
        let mut grants = granted();
        let own = inventory(&[Flag::ReachesGrid]);
        assert!(!may_run_unasked(&own, &grants, Kind::Batch), "off by default");
        grants.set(Choice::SmallChanges, true);
        assert!(may_run_unasked(&own, &grants, Kind::Batch));
        assert!(!may_run_unasked(&own, &grants, Kind::Plan));
        let tags = of(Scope("tags"), &[Flag::ChangesLocal]);
        assert!(may_run_unasked(&tags, &grants, Kind::Batch), "what is kept about it");
        assert!(!may_run_unasked(&of(Scope::WORLD, &[Flag::ReachesGrid]), &grants, Kind::Batch));
        let opted_out = ToolSpec { unasked: false, ..own };
        assert!(!may_run_unasked(&opted_out, &grants, Kind::Batch), "a tool can always ask");
        let small = |flag: &Flag| matches!(flag, Flag::ReachesGrid | Flag::ChangesLocal);
        for other in Flag::ALL.into_iter().filter(|flag| !small(flag)) {
            assert!(
                !may_run_unasked(&inventory(&[Flag::ReachesGrid, other]), &grants, Kind::Batch),
                "{other:?}"
            );
            assert!(!may_run_unasked(&inventory(&[other]), &grants, Kind::Batch), "{other:?}");
        }
        assert!(!may_run_unasked(&own, &Grants::default(), Kind::Batch));
    }

    #[test]
    fn a_picture_never_leaves_unasked() {
        let mut grants = granted();
        for choice in [
            Choice::WorldRead,
            Choice::TextsOfOthers,
            Choice::FriendsAndPlaces,
            Choice::SmallChanges,
        ] {
            grants.set(choice, true);
        }
        for scope in Scope::BUILT_IN {
            let look = ToolSpec {
                scope,
                requires: &[],
                unasked: true,
                ..tool(&[Flag::SendsImage])
            };
            let verdict = evaluate(&look, &grants, &FINE).expect("allowed");
            assert_eq!(verdict.approval, Some(Kind::Look), "{scope:?}");
            for kind in [Kind::Look, Kind::Batch, Kind::Plan] {
                assert!(!may_run_unasked(&look, &grants, kind), "{scope:?} {kind:?}");
            }
        }
        // nor does the approval of a picture open anything else
        let own = ToolSpec {
            scope: Scope::INVENTORY,
            requires: &[],
            unasked: true,
            ..tool(&[Flag::ReachesGrid])
        };
        assert!(!may_run_unasked(&own, &grants, Kind::Look));
    }

    #[test]
    fn a_tool_that_needs_the_area_gets_a_valid_one() {
        let area = BuildArea::new(REGION, [0.0, 0.0], [8.0, 8.0], [0.0, 9.0]).expect("an area");
        let builder = ToolSpec {
            requires: &[Requirement::ValidBuildArea],
            ..tool(&[])
        };
        let with = |area| evaluate(&builder, &granted(), &Facts { area, ..FINE });
        assert_eq!(with(AreaState::None), Err(Refusal::NoBuildArea));
        assert_eq!(with(AreaState::Invalid), Err(Refusal::BuildAreaInvalid));
        assert_eq!(with(AreaState::Valid(area)).map(|v| v.area), Ok(Some(area)));
        // another tool is neither stopped by it nor told of it
        let other = |area| evaluate(&tool(&[]), &granted(), &Facts { area, ..FINE }).map(|v| v.area);
        assert_eq!(other(AreaState::Invalid), Ok(None));
        assert_eq!(other(AreaState::Valid(area)), Ok(None));
    }
}
