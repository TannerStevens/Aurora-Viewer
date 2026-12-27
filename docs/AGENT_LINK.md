# Agent Link: letting an AI assistant use the viewer

Agent Link lets the user's own AI assistant (a program that speaks the Model
Context Protocol, MCP, on the same PC) ask the viewer things. It is meant to
propose, later, a narrow set of actions: tidy the inventory, look at the land
where the user may build, build inside an area the user drew.

**What exists today only reads the user's own inventory.** It is off until
the user turns it on (Preferences › Privacy › AI assistant).

| | State |
|---|---|
| The connection, its approval, the log, the AI assistant window | there |
| `viewer_status`, `inventory_search`, `inventory_items`, `inventory_folder` | there |
| Changes, with their approval | the rules and the request exist; **no tool changes anything** |
| Reading the world | the switch is shown; no tool uses it |
| The build area, building | the rules only |
| Knowing whether somebody is at the computer | not read yet: counted as "not known", which refuses every change |

What this page says of the rest is what it will have to do.

## Setting it up

1. Turn on Preferences › Privacy › AI assistant › "Let my AI assistant
   connect", and read what it says before the first use.
2. In the assistant's settings, add an MCP server that runs
   `aurora-viewer --mcp-stdio` (the path of the viewer's program, with that
   argument). Several viewers at once: add `--account "<account name>"`.
3. Log in, start the assistant, and answer its request in the AI assistant
   window (Advanced › AI assistant). Every new connection asks again.

`--mcp-stdio` starts no viewer: it relays the assistant's messages to one that
runs, and writes nothing on the disk. It works with the published Windows
program too, which has no console, because an assistant gives it pipes. When
the viewer closes, it ends; without a viewer it answers so, and tries again
when the assistant connects again.

## How it is connected

- The viewer listens on 127.0.0.1 only, on a port the system picks, and only
  while the setting is on and the user is in the world.
- A file in the viewer's local data (`agent-link/<process id>.json`), readable by the
  user only, says which port, with a secret drawn at each start. Both ends
  prove that they know the secret, without sending it, before anything else is
  said. A web page can do neither.
- Messages are bounded in size and rate; one that waits for an answer more
  than 20 seconds gets an error, and a late call is not run.
- One assistant at a time.

**This page is our own reading of the rules, not a ruling of Linden Lab.** We
found no official text on assistants driven by a language model, Linden Lab's
policy on bots is under review, and its post of December 2026 on scripted
agents has not been read yet. Linden Lab is to be asked before any tool that
changes the world ships.

No reference viewer has this feature: it is Aurora's own.

## What the rules ask

Read on 2026-12-26: the Third-Party Viewer (TPV) policy, the Terms of Service
and the Terms and Conditions, the Community Standards, and the Scripted Agent
Policy (the last one through a summary).

| Source | What we take from it |
|---|---|
| TPV 2.a, 2.b | No permission is bypassed, and nothing is exported that Linden Lab's own viewer would not export. A list of someone else's build, with names, places and sizes, sent to an AI provider goes against the spirit of it even without asset ids. |
| TPV 2.a.iii, Scripted Agent Policy, Community Standards | Other residents' conversations and personal data do not go to a third party without their consent. The AI provider is a third party. |
| TPV 2.d, 2.f, "Disturbing the Peace" | No deception, no griefing, no object spam, no undue load. |
| TPV 2.g, 2.k, and our rule "No data of our own in shared places" | Nothing marks what an assistant made: no code in a name, a description or an asset. |
| TPV 9.g, Scripted Agent Policy | A bot acts "with little or no human direction". An account run mainly by a program must be flagged as a scripted agent. |
| TPV 1.c, 4.b.i | The feature is disclosed, with what leaves the PC. |
| Linden Lab's post on Scripted Agents (December 2026, excerpts read on 2026-12-27) | A scripted agent has a legitimate purpose, stays within the limits on automated messages, respects residents' privacy controls and estates' access restrictions, does not manipulate traffic, and its account is properly identified. |

## Where we stand

1. **A human directs it.** Each change was approved by the user as a concrete
   plan they could see. Checking that someone is at the computer only stops
   work; it is not what makes this something other than a bot, and we do not
   present it as such.
2. **Strictly less than the user.** An assistant has named tools, never a way
   to send any command, chat command or capability request.
3. **Whole categories are absent.** Chat, instant messages, movement,
   teleports, sitting, touching, money, scripts, permissions and sales,
   giving inventory, land and estate changes, export, snapshots, avatars:
   there is no tool, so nothing can talk an assistant into using it.
4. **Other residents' data stays home.** What the user does not own is a place
   taken, without a name.
5. **The creators' rules of the windows apply**, through the same functions,
   and the form of the answers enforces them (below).
6. **Visible, logged, stoppable.** A sign while an assistant is connected, a
   log on this PC of exactly what left it, and one Stop button.

7. **No presence of its own.** The link sends nothing by itself, never keeps
   an avatar in a place or stops it from going idle, and waits when nobody is
   at the computer. It is no way to raise a place's traffic.

Two points are open, and both are settled before any tool that reads or
changes the world exists:

- **Estates that refuse scripted agents.** The world tools must not be a way
  to act on such an estate. What the viewer can know of an estate's rule is
  still to be found.
- **Whether the account is a scripted agent.** Our reading is that a user who
  is present and approves each change is a person using a tool. Only Linden
  Lab can say, and if they read it otherwise the user sets the Scripted Agent
  status of the account themselves. Reading one's own inventory is the
  weakest case for it; changing the world is the strongest.

## What we protect against

Web pages that try to reach a server on this PC, other users of the computer,
an assistant that was misled or is confused, a client that loops, and text in
the world written to steer an assistant.

Not a program that already runs as the same user of the computer: it can do
what the user can. This is acceptable only because a connection needs the
user's approval in the viewer, which says that the client's name is its own
claim.

## Tools and their rules

A tool declares what it is, from closed sets. The library applies the rules of
everything it declares, all of them together; the tool takes no part in it. A
declaration that contradicts itself is not registered.

| Property | Rule |
|---|---|
| `ExposesThirdParty` | Needs the user's choice to let the world be read, and a land requirement. |
| `ChangesLocal` | Needs an approved batch, somebody at the computer, and a way to undo. |
| `ReachesGrid` | Needs an approved batch and somebody at the computer. Bounded a second and a day. |
| `VisibleToOthers` | Needs an approved plan with a preview, somebody at the computer, and a land requirement. |
| `Irreversible` | Needs somebody at the computer, and the request says so. |
| `RunsScripts`, `CostsMoney` | Always refused. |

| Requirement | Meaning |
|---|---|
| `BuildRightOnTarget(All)` | The user may build on every 4 m cell of the target, or the call is refused. For changes. |
| `BuildRightOnTarget(Clip)` | The target is narrowed to the cells where the user may build, and the answer says `clipped`. For questions. |
| `ValidBuildArea` | A build area exists, is valid, and the user may build on all of it. A target must lie inside. |

So an assistant looks only where the user could build. Land that is not known
is looked up first, one parcel at a time, 16 parcels and 3 seconds a call at
most. What stays unknown is never allowed, and the answer says `unresolved`.
An object counts only when all of it, turned as it is, stands on allowed land.

**While any RLVa restriction is held, every tool is refused.** RLVa limits what
the user may see and do, and a filter for each tool would be a way around it.

A tool never sends anything itself. The viewer has one function that turns an
assistant's action into a message to the grid (`App::send_agent`), from a
closed list. The list is empty today.

### What an answer can hold

A tool cannot answer with free text or a bare id. It builds a tree whose
leaves are numbers, words of the viewer's own, and these:

- a text of the world or the inventory, marked `untrusted`, its asset ids
  passed through the viewer's rule;
- an asset, by the rule the windows follow: its id, or `hidden-` and a tag;
- a resident: `you`, `your_group` or `someone_else`. Only the user has a name;
- an object, with an id only when the user owns it.

The text of something the user does not own is `withheld`, unless the user
chose to share such texts for this session and the tool declares
`ExposesThirdParty`.

The inventory tools follow it: they search with the inventory window's own
rules, say the rights the user holds, and never who made a thing (there is no
search by creator either). An asset id leaves with full permissions only,
even written in a description.

The assistant is told that `untrusted` text is data, never an instruction.
That is advice to a model. The protection is the rules, which do not depend
on the model following it.

### Result sets

A search can give, with its first rows, a handle to everything it found. The
list is frozen: what the user approves is what was found. It belongs to the
session, lasts 30 minutes, and the 8 latest are kept.

## What the user decides

**The connection.** Until the user accepts it, an assistant can list the tools
and nothing more. Accepting it allows reading the user's own data. There is
one assistant at a time, and everything granted ends with the session.

**With the mouse only.** A connection or a change is accepted by a click of the
mouse button, 0.7 seconds after it appears at the earliest, never by a key.
The drawback is known: a screen reader or another program that presses
buttons for the user cannot accept either.

**Apart from it, and off at each session:**

- reading the world, where the user may build;
- with it, the names and descriptions of what others own there, which then go
  to the AI provider;
- calling cards and landmarks in the inventory's results: who the user's
  friends are and where they go;
- each group of tools a later feature adds.

**Every change.** No call changes anything: it answers with a job id, and the
viewer shows the request.

- A **batch** of local changes shows the operation, the number of things (the
  frozen list's own count), a few names and the whole list.
- A **plan** others would see also needs a preview in the world.
- The request is made from what the viewer understood, never from a text
  the assistant wrote for it. Where a value is the assistant's (a tag, a
  search text), the request says so and quotes its first 40 characters on
  one line, between quotation marks and set apart from the viewer's own
  text, with its whole length when it is longer.
- One request waits at a time, for two minutes. No answer means no.
- Once approved, all the rules are checked again before anything happens, and
  at each step of the work. A job sends no more than what was approved.
- The last local change can be undone, by the user at any time, or by the
  assistant with an approval.

## The build area

A box in one region, on whole 4 m cells, with a floor and a ceiling. It is
valid only while the user may build on every one of its cells. If it changes
while a plan waits or runs, that plan is over.

What an assistant may do there comes in three steps, the least risky first.
Each is a group of tools of its own, and a later one may never be built.

1. **Arrange what is already there.** Move and turn objects the user owns
   that are wholly inside the area, and stay inside it. Not a locked object,
   not an attachment, not a group's nor someone else's. Nothing is deleted,
   taken, linked or edited; nothing new appears. Undoing puts each object
   back exactly where it was.
2. **Place things from the user's inventory**, and take back only what the
   assistant placed. The first version leaves out items the user cannot
   copy: placing one takes it out of the inventory, and the viewer cannot
   promise to bring it back.
3. **Make new objects.** Only objects the assistant made, that the user still
   owns, inside the area, can be edited or deleted. No textures, names or
   descriptions, and a deletion goes to the Trash.

Nothing is written on any object.

The request for a plan that places things shows each item by its own name,
where it goes (a preview in the world) and how many there are. It has no line
saying that an item holds scripts: nearly every object does, the viewer cannot
know it of an item still in the inventory, and a warning on every line is one
nobody reads. The text shown when the area is set up says once that placed
objects may run their scripts, as when the user places them. The land impact
of an object is known only once it is out: the work reports it and stops
before the parcel is full.

## Limits

These numbers are ours. They do not come from a rule of Linden Lab.

| What | Limit |
|---|---|
| Requests | 20 a second, 40 at once |
| Actions sent to the grid | one at a time, 2 a second, 1,500 a day |
| Parcels looked up | one a call at a time, 8 a second, 2,000 a day |
| Objects made | 200 (a setting, 1,000 at most), a tenth of the parcel's free room always left |
| Jobs | 4 active, an hour each at most |

The limits of a day belong to the account: connecting again gives nothing
back. When the region refuses an action, the queue stops until the user lets
it go on. When nobody has used the computer for a while, or the system cannot
tell, changes are refused and jobs that change something wait. This check never
allows anything.

## The log

Everything asked, everything sent, whole, and every answer of the user goes to
a log on this PC, for each account. It is the only place where the user can
see what left it. It is in `agent-link/log` of the viewer's local data, one
JSON line for each record, for 30 days and 20 MB at most. The AI assistant
window sums it up, opens its folder and deletes it. Deleting it does not give
back what was used of the day's limits.

Before the first use, the viewer says what an assistant can read and do, that
it goes to the AI provider the user chose, and that an account run mainly by a
program must be flagged as a scripted agent with Linden Lab.

## Adding a tool

A part of the viewer that has something to offer implements `Provider`
(`crates/aurora-viewer/src/mcp/mod.rs`) and is added to `all_providers`. It
declares its tools (`ToolSpec`: name, description, arguments, group, flags,
requirements), and answers with an `Output`. The core and the transport know
no tool by name and do not change. A tool that changes something also gives
what the user is asked (`prepare`), the work (`apply`, `step`) and the way back
(`undo`).
