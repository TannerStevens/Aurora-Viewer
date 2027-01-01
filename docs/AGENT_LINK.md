# Agent Link: letting an AI assistant use the viewer

Agent Link lets the user's own AI assistant (a program that speaks the Model
Context Protocol, MCP, on the same PC) ask the viewer things. It is meant to
propose, later, a narrow set of actions: tidy the inventory, look at the land
where the user may build, build inside an area the user drew.

**What exists today reads the user's own inventory, moves things in it, makes
folders, puts the user's own tags on it and tidies those tags, puts on or takes
off what the user's avatar wears, and can be shown pictures of that avatar,
alone.** The outfit is the only thing it can change
that others see. Each change of it is asked, and so is each look.
It is off until the user turns it on (Preferences › Privacy › AI assistant).

| | State |
|---|---|
| The connection, its approval, the log, the AI assistant window | there |
| `viewer_status`, `inventory_search`, `inventory_items`, `inventory_folder` | there |
| `inventory_move`, `inventory_organize`, `inventory_create_folder`, with their approval; `undo_last_batch` and the user's Undo | there |
| `activity_log`: what the assistant's own changes did, to put things back | there |
| `tags_list`, `tags_create`, `tags_change`, `tags_assign`, `tags_unassign`, and searches by tag, while the user has inventory tags on | there |
| `tags_rename`, `tags_delete`, with the same Undo | there |
| `tags_merge`, asked every time; its Undo leaves the saved searches as they are | there |
| `outfit_current`, `attach_points` | there |
| `outfit_wear`, `outfit_take_off`, asked every time, with the same Undo | there |
| `look_at_me`: pictures of the user's own avatar, alone, asked every time | there |
| Small inventory changes without asking | there, off at each connection |
| Reading the world | the switch is shown; no tool uses it |
| The build area, building | the rules only |
| A picture of the surroundings, of someone else or of the viewer's window | not offered |
| Knowing whether somebody is at the computer | Windows only. On Linux and macOS it is "not known", which **refuses every change** there |

What this page says of the rest is what it will have to do.

## Setting it up

1. Turn on Preferences › Privacy › AI assistant › "Let my AI assistant
   connect", and read what it says before the first use.
2. In the assistant's settings, add an MCP server that runs
   `aurora-viewer --mcp-stdio` (the path of the viewer's program, with that
   argument). Several viewers at once: add `--account "<account name>"`.
3. Log in, ask the assistant for something in the viewer, and answer its
   request in the AI assistant window (Advanced › AI assistant). Every new
   connection asks again.

The assistant can be started before the viewer, stay open after it, and be
restarted whenever. Nothing has to be started in an order.

`--mcp-stdio` is the **relay**: a small program that the assistant's
application starts, often as soon as it opens, and one for each of its
sessions. It starts no viewer, opens no port and writes nothing on the disk. It
works with the published Windows program too, which has no console, because an
assistant gives it pipes.

**What the relay answers by itself**, with or without a viewer: the start of
the protocol (`initialize`), the list of the tools (it is the viewer's own
program, so it is the viewer's list), pings, and `viewer_status` while it is
not connected: whether a viewer can be reached (`viewer_reachable`), and that
this assistant is not the one it listens to (`active`: false). None of it
shows anything to the user.

**It connects at the first call of another tool.** When it finds no viewer,
the call fails with one message, which names the three things to check, because
from outside they look the same: the viewer is not running, "Let my AI
assistant connect" is off, or the user is not in the world yet. The relay goes
on, and looks again at the next call (once a second at most). When the viewer
closes, the calls that wait get an answer that says so.

**After an update of the viewer**, a relay that still runs is the old program,
with the old list of tools. It does not stop the update (Windows lets a program
that runs be moved aside; its folder is removed at a later start). A tool that
is gone is refused, with the advice to restart the assistant.

## How it is connected

- The viewer listens on 127.0.0.1 only, on a port the system picks, and only
  while the setting is on and the user is in the world.
- A file in the viewer's local data (`agent-link/<process id>.json`), readable by the
  user only, says which port, with a secret drawn at each start. Both ends
  prove that they know the secret, without sending it, before anything else is
  said. A web page can do neither.
- Messages are bounded in size and rate; one that waits for an answer more
  than 20 seconds gets an error, and a late call is not run. A `job_status`
  that asks to wait has its own time, its wait and 5 seconds more, 55 at most.
- Up to 8 assistants can be connected, and one of them is **active**: the only
  one that can read or ask for anything. Connecting claims nothing and shows
  nothing.

### One assistant at a time, and how to switch

- **The first call asks.** When nobody is active, the first tool call of an
  assistant raises its request to connect. The call answers at once
  (`pending`, with a `job` such as `c1`): the assistant asks the user to
  accept it in the viewer, waits for that job with `job_status`, then calls
  again. A request left for 2 minutes expires. `job_status` and `job_cancel`
  never raise a request themselves.
- **A second assistant raises no request.** While one is active, or is asked
  about, the call of another is refused at once, and tells it to ask the user
  to pick it in the AI assistant window. From then on the window lists it under
  "Other assistants that asked": the name it gives itself, the viewer's own
  number for it and when it first asked ("#2, since 14:02"), because two
  sessions of one assistant have the same name. It leaves the list when it
  closes.
- **"Use this one"** is the user's acceptance: that assistant is active at
  once. The one before is disconnected: what it had asked is declined, its
  choices and "Small inventory changes without asking" are off. The count of
  the small changes goes on, and the user's Undo stays.
- **Work under way is not cut in half.** The switch waits until it ends, and
  the window says so. Meanwhile the active assistant can follow or cancel its
  jobs, and start nothing. Disconnect stops the work at once, and the switch
  with it.
- **The one that lost its place is told at its next call** ("The user switched
  to another assistant"), as is one that the user disconnected or refused, or
  whose request nobody answered. After a switch it is in the list like the
  others. When nobody is active, a further call asks the user again.

**This page is our own reading of the rules, not a ruling of Linden Lab.** We
found no official text on assistants driven by a language model, Linden Lab's
policy on bots is under review, and its post of December 2026 on scripted
agents has not been read yet. Linden Lab is to be asked before any tool that
changes the world ships.

By "changes the world" we mean land: who owns it, its land impact, what stands
on a parcel. An outfit is the avatar's own, and puts nothing on anyone's land.
So the outfit tools do not wait for that answer.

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
   giving inventory, land and estate changes, export, pictures of the
   place, other people's avatars: there is no tool, so nothing can talk an assistant into
   using it. "Scripts" means tools whose purpose is scripts: writing, editing,
   compiling, resetting one, or setting it running. Wearing an object that
   holds scripts is not that: nearly every object holds some, if only to
   change its color, and it is what the user does by wearing it.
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
changes the world (land, above) exists:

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
| `ChangesLocal` | Needs an approved batch, somebody at the computer, and a way to undo. The same exception as `ReachesGrid`. |
| `ReachesGrid` | Needs an approved batch and somebody at the computer. Bounded a second. One exception, the user's: "Small changes" below. |
| `ChangesOwnAvatar` | Needs an approved batch every time and somebody at the computer. No land requirement: it is the user's avatar, wherever it stands. Never part of the small changes. Bounded a second and a day; one change of outfit is one action, however many things it changes. |
| `VisibleToOthers` | Needs an approved plan with a preview, somebody at the computer, and a land requirement. Bounded a second and a day. |
| `Irreversible` | Needs somebody at the computer, and the request says so. |
| `SendsImage` | A picture of the user's own avatar leaves the PC. Needs an approved request every time and somebody at the computer, though it changes nothing. Never part of the small changes; a tool that changes something cannot declare it. |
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
closed list. It holds two actions today: a change of the user's own inventory
(move things, make a folder, send an empty folder it made to the Trash), and a
change of what the user wears. The rules are read again there, at the moment it
is sent.

### What an answer can hold

A tool cannot answer with free text or a bare id. It builds a tree whose
leaves are numbers, words of the viewer's own, and these:

- a text of the world or the inventory, marked `untrusted`, its asset ids
  passed through the viewer's rule;
- an asset, by the rule the windows follow: its id, or `hidden-` and a tag;
- a resident: `you`, `your_group` or `someone_else`. Only the user has a name;
- an object, with an id only when the user owns it;
- a picture the viewer drew, as a JPEG beside the text, never in it;
- words of the call itself, given back (`ran`, below): the core writes them
  only when the call holds them.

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

### What can change in the inventory

`inventory_move` takes items or folders, never both, by their ids or the set
of a search, to an existing folder or a new one made by the same plan.
`inventory_create_folder` makes one empty folder. `inventory_organize` asks for
a whole plan at once (below); the other two are its simplest forms. They follow
the inventory window's own rules, through the same functions, then stricter
ones:

- nothing goes into or out of the Marketplace listings, My
  Outfits, the Current Outfit, Received Items, the Library or the Trash, nor
  `#RLV`, `#Firestorm` and `#Aurora`. A folder the user locked stays;
- calling cards and landmarks stay, unless the user shares them;
- a new folder's name has 40 characters at most, so that the request always
  shows the whole of it, in plain ASCII, which is what the server keeps. It
  does not start with `#`, nor repeat the name of a folder beside it;
- 1,000 things a plan. The request says how many will really move, and how
  many of those the assistant named are left out, by reason. A plan that
  changes nothing is refused.

**`inventory_organize`** is one request, one job and one undo for a new
arrangement:

- `new_folders`: 100 at most, each with a `name`, a `key` (the assistant's own
  word for it, in this call only) and `in`, where to make it: the id of a
  folder that exists, or the `key` of another new one. They can be given in any
  order;
- `moves`: each entry takes things as `inventory_move` does (`kind` with
  `ids`, or the `set` of a search) and says where they go: `to`, an id or a
  `key`. Items and folders can both be in one plan, 1,000 things in all, what
  the folders hold not counted;
- the folders are made first, each before those inside it, then the things
  move. The answer gives the ids of the new folders, in the order of the call.
  If the work stops midway, what was done can be undone. Undoing it moves
  everything back, then puts in the Trash the folders it made, the inner ones
  first, under the rule every made folder follows (still empty, still as made);
- a plan that contradicts itself is refused whole, with the reason: a thing
  named twice; a folder that would go into itself or into one it holds; moves
  of folders that depend on each other (A into B while B goes into, or comes
  out of, A), which take two calls; a new folder in one that does not exist, or
  new folders inside each other; the same `key` or, in one folder, the same
  name twice.

There is no tool to rename, delete, copy or link an item or a folder. General rule: a tool
accepts no value of the assistant's longer than the request can show.

The changes go 50 at a time, one group a second, and the next one leaves only
once the server took the last. The user's own change goes first. The server
says nothing of each thing moved: after each group the viewer looks at the
inventory, and reports what is there. An error stops the work where it is.

### Tags

The user's tags (Tags in the inventory window) are Aurora's own: a private
hierarchy (`object.prim` is under `object`), in a file on this PC. The tools
change that file and nothing else. Nothing of a tag is ever sent to the grid,
written in an item, or shown to another resident.

An assistant the user connected can read them: their paths, how many items have
each, and which items. It is told so before the first use, and what it reads
goes to its provider like the rest. The texts of the tags feature say it too.

- `tags_list`: the tags by path, each with the number of items that have it or
  one under it, and with that very one. 200 at a time, 1,000 at most, from
  `offset`; `under` for one branch. The counts are those `inventory_search`
  finds: the user's own inventory, without the Trash. A tag that is only on
  calling cards or landmarks is left out, and counted, unless the user shares
  them;
- `inventory_search` takes `tag` (that tag and what is under it, or a pattern
  with `*` and `?` on the whole path) and `tagged` (yes or no), and the same as
  rules of `where` ("The query language", below). Its rows, and those of
  `inventory_items` and `inventory_folder`, give each item's `tags`;
- `tags_create` makes tags, those above them included, 100 a call;
- `tags_assign` and `tags_unassign` take `changes`, each with its `tags` and
  its things: `ids`, the `set` of a search, or `folders` for the items inside
  them at any depth, each of these folders loaded. Thousands of items in one
  call is the normal case: 50,000 items at most, and 100,000 tags on them in
  all. Assigning a tag that does not exist makes it. Unassigning takes off the
  very tag named, not those under it;
- `tags_change` does both in one request and one undo: each of its `changes`
  has tags to `add`, tags to `remove`, or both, and its things. It is how a
  correction is one approval; the two above are its short forms, with the
  same limits. The same tag to add and to remove, in one entry or for one
  item in two, is refused;
- `tags_rename` takes `renames`, 100 a call, each a `tag` and the whole path it
  goes `to`: a new name, or another place in the hierarchy. All of them or
  none, in the order given, so that two tags can swap names through a third
  one. A name that a tag has already is refused, with a word on `tags_merge`;
- `tags_merge` joins the tag `from` to `into`, which must be there: the items
  of `from` get `into`, those of a tag under `from` the one of the same name
  under `into`, made if need be; then `from` and what is under it are removed.
  One merge a call;
- `tags_delete` takes 100 `tags` a call. A tag goes off every item that has it.

All of these follow the one rule of the small changes (below), but for
`tags_merge`, which **always asks**, whatever the user turned on: its Undo does
not turn the user's saved searches back. What each costs of the 25:

| Tool | Each of these counts as one |
|---|---|
| `tags_create` | a tag made, those above it included |
| `tags_assign` | a tag put on an item, a tag made |
| `tags_unassign` | a tag taken off an item |
| `tags_change` | a tag put on an item, a tag taken off an item, a tag made |
| `tags_rename` | a tag renamed, a tag under it that moves along, a tag made above it |
| `tags_delete` | a tag deleted, a tag under it, a tag lost by an item |

A delete counts each deleted tag on each item that has it, whether or not the
item is in the inventory or loaded. The request itself says how many items lose
a tag, each item once for each tag named.

`tags_rename`, `tags_merge` and `tags_delete` take a tag with all that is under
it. They change the tag wherever it is, on items in the Trash or not loaded too.
When a tag they are about, or what is under it, is not what the request said any
more (for a merge or a delete, the number of items and of their tags too),
nothing changes and the assistant has to ask again.

The user's saved searches, and the inventory windows, follow a tag that is renamed
or merged. Undoing a rename turns them back; undoing a merge brings the tag back
on its items, but **not those searches**: they go on looking for the tag it was
joined to. The request for a merge says so. A deleted tag stays in the searches
that name it, which find nothing until it is there again.

What can have a tag is the tags' own rule: any item, the Library's included,
not a folder nor what is in the Trash. A link stands for the item it points at.
What cannot have the tag, or has it already, is left out and counted. All of
it is judged again when the user approves; if a tag the request showed as new
was made since, or one it used is gone, nothing changes and the assistant has
to ask again.

A tag says nothing more on an item that has one under it: a search for
`clothing` finds what has `clothing.shirt`. When a request puts tags on, it
counts the items that end up with a tag and one under it, whichever of the two
it puts there ("Items that end up with a tag and one under it: 68"). Nothing is
refused for it. An item the request gives neither of them is not counted, nor
is one that loses the other tag in the same request.

A new tag's name shows whole in the request. It may not hold a letter that
draws nothing, nor more than three accents on one letter.

**One call is one step of the tags' own undo** (the Tags window), and the link's
Undo takes back that very step. It can only while no other change of the tags
came after: the user's would be lost with it. Undo then passes over it and takes
the next change, and the AI assistant window says so: it can be undone again
once the user has undone their own tag change, in the Tags window. The link's
own later tag changes are no obstacle: they go first. `activity_log` says which thing got or lost which tag, and which tags
were made, removed, renamed or merged (`tag_renamed` and `tag_merged` give the
other tag as `to`), so that the
assistant can put them back with another request. What a merge or a delete did
to items that are not in the inventory, or not loaded yet, is there too, each
with its id and `gone` or `not_loaded`: `tags_assign` leaves these out until
they are loaded, and only the Undo puts their tags back before. When nothing
says whether such an item is a calling card or a landmark, and the user does
not share these, it is only counted (`kind_unknown_left_out`) until it is
loaded or they are shared. Beyond the tags' 32 steps, the
change is no longer proposed for undoing.

With inventory tags turned off (Preferences › Inventory), these tools and the
search by tag refuse and say so. While the tags load they ask to try again.

### What can change in the outfit

`outfit_wear` puts on clothing, body parts and objects; `outfit_take_off` takes
off clothing and objects. They go through the same plan and the same sends as
the user's own windows. 20 things a call at most, by their ids.

- **Wearing adds.** Unless the assistant says `replace`, what is worn stays:
  clothing goes over the layers of its type, an object beside the others of
  its point. With `replace`, clothing takes the place of the top layer of its
  type, and an object of all that its point holds.
- An object goes to the attachment point given, or to the one it was last worn
  on. One that is worn already and is given another point moves there.
- **What comes off or moves is in the request, all of it**, whatever the
  assistant named: a body part always replaces the one of its kind, and a full
  type of clothing loses its top layer. The viewer works it out. If it is no
  longer true when the change is sent, nothing is sent, and the assistant has
  to ask again.
- One item that cannot be worn refuses the whole call, with the reason: a
  Library item, one in the Trash, a link, a gesture, several objects in one,
  the viewer's own scripting bridge. So does an object that would replace what
  is on a point when it was never worn and no point is given, two that would
  replace each other, and more objects than the user can wear. A body part is
  never taken off.
- Nothing changes while the outfit is still loading.

The server says that the outfit is written, not what became of each object. The
viewer looks at the avatar, for a time that grows with the number of things,
and names those it did not see come on or off (`not_seen`). A parcel or a
script can refuse an object: the viewer does not guess which from the alerts.

Undoing puts back what is still where the change left it. A thing goes back only
if the user has put nothing else in its place since; the rest is left, and
counted. An object an experience attached for a while has no item: the request
says that it cannot come back.

`outfit_current` and `attach_points` only read. Temporary attachments are listed
by their place, without a name: they are not the user's.

### What a picture shows

`look_at_me` takes a list of one to five angles, each once: `front`, `back`,
`left`, `right` (the avatar's own) and `face`. It is asked every time, for one
picture or several angles at once: one call is one request, which names the
angles, and nothing is remembered for the next one. Declined, nothing is taken.

- **The user's own avatar, alone, as it is now**, with what it wears, on a
  plain background, in a light of its own. Nobody else, nothing of the place,
  no name, no window of the viewer.
- **Worn HUDs are not in it**, nor particles, nor the seat of an avatar that
  sits. The assistant cannot check a HUD by looking.
- **The assistant's own content rules apply to the pictures**: the request
  says so, in the viewer's words. An assistant may decline to look at some
  (nudity, for example), which is an ordinary outcome. The viewer never asks
  the assistant for those rules and never changes a picture to get it past
  them.
- Each picture is 1024 × 1024, a JPEG of 600 KB at most.
- The user's view, camera, pose, light and photo settings do not change, and
  the Photo window does not open. It works in mouselook too: the picture shows
  the whole avatar, and the view stays in first person.
- A photo, a 360° capture, a film, the Avatar Studio or a teleport of the
  user's goes first. The pictures wait 15 seconds for it, then the call fails
  and says so. With the window minimized or its drawing paused, and in virtual
  reality, it fails at once.
- All the pictures come in one answer, in the order asked, or none. They are
  sent once: the first `job_status` that finds the job done has them, and the
  viewer keeps no copy but the log's.

The AI assistant window shows each picture sent, small, in the activity: what
the user sees there is what the assistant saw.

### What it can read of its own changes

`activity_log` tells what the changes made through the link did, the newest
first, so that the assistant can put things back itself where Undo
does not do ("put back all you moved in the last ten minutes, except the
hats"). It changes nothing: putting back goes through the ordinary tools, with
their requests.

- **Changes only**: what the assistant asked for, and each undoing of it, the
  user's Undo button included. Never what the user did in the viewer, and
  never what a tool that only reads, or a look, answered. A change that waits
  or runs is not there yet: `job_status` is for that one.
- For each: its job, tool and kind, who started it (`asked_and_approved`,
  `unasked`, `user_undo_button`; `asked` when it was never approved), when it
  ended, its outcome (`done`, `declined`, `expired`, `failed` with the reason,
  `cancelled`, `timed_out`; then `undone` or `partly_undone`, with the job that
  undid it and how many things it left), how many things it was asked for, and
  what became of each thing.
- **What really happened, not what was asked.** A thing moved has the folder it
  came from and the one it went to; one put on or taken off, its place before
  and after, and whether it came along `as_a_consequence`. What was sent and
  never seen done says `sent_not_seen`; what was not touched, `left`.
- `kind` (`inventory`, `tags`, `outfit`, and those of tools added later), `minutes` (60
  if not given, 43,200 at most: the 30 days of the log), `job` for one change.
  10 changes an answer, 50 at most, each with its first 10 things; with `job`,
  50 things, 200 at most. `next_offset` goes on.
- **Told under the rules of now.** The log keeps ids and facts, no name but the
  path of a tag, which has no id that lasts: names are looked up when it is read. A calling card or a landmark that was shared
  then is left out, and counted, while they are not shared now, even once it is
  gone. So are the changes of a group of tools that is not granted now. A thing
  no longer in the inventory is its id and `gone` (or `not_loaded`); a tagged one
  that may be a calling card or a landmark is only counted while those are not
  shared (`kind_unknown_left_out`).
- **Earlier connections and logins too**, whichever assistant made them, as far
  as the log goes. A job of another login has it in its id (`j3@1766900000`).
  "Delete the log" empties it at once, this login's changes included.
- The files are read by the log's own thread, while the call waits. After 10
  seconds, or when a file cannot be read, the answer has what is known and
  says `incomplete`.

### The query language

`inventory_search` takes flat arguments (`text`, `types`, `rights`, `worn`…)
for what is simple, and `where`, a tree in JSON, for the rest. The flat ones are
a short form of the same tree: everything given must hold. The rules are those
of the inventory window's advanced search and run through the same matcher
(`ui/inventory/smart.rs`), so the user and the assistant mean the same thing by
a search.

A node of the tree has one key:

| Node | True of an entry when |
|---|---|
| `{"all": [node…]}`, `{"any": [node…]}`, `{"not": node}` | all of them are, one of them is, it is not |
| `{"name": {op: text}}`, also `description` and `folder_name` (the folder that holds it) | its text matches, upper and lower case being the same |
| `{"type": [..]}`, `{"rights": [..]}` | it has one of these types; the user holds all of these rights |
| `{"worn": true}`, `{"link": true}`, `{"coalesced": true}` | it is worn, a link, several objects in one (`false`: it is not) |
| `{"tag": "object.prim"}` | it has this tag of the user's, or one under it (with `*` or `?`: the pattern below) |
| `{"tag": {"own": "object"}}` | it has this very tag |
| `{"tag": {"pattern": "fit.*.petite"}}` | the whole path of one of its tags matches (`*` and `?`) |
| `{"tagged": true}` | it has a tag (`false`: none) |
| `{"newer_than_days": n}`, `{"older_than_days": n}` | it was acquired since, or before |
| `{"id": "…"}` | it is this one |
| `{"beside": node}` | another item that matches is in the same folder |
| `{"inside": node, "depth": "any"}` | a folder that matches holds it, at any depth (`"direct"`: the one it is in). The node is about folders: `name`, `folder_name`, `id` |
| `{"named_as_folder": "outside"}` | it has the name of a folder, which does not hold it (`"inside"`: which does; `"either"`) |
| `{"in_set": "s1"}` | it is in this result set |

The operators of a text are `contains`, `word`, `starts_with`, `ends_with`,
`pattern` (the whole text; `*` and `?`), `ends_in_number` and `has_version`
(these two take `true`, or the text that comes before).

- **A word** ends where letters and digits do: `demo` is in "[DEMO] Hat" and in
  "hat_demo", not in "demolition". An end of the given text that is punctuation
  asks for nothing: `[demo]` is in "[DEMO]Hat". It does nothing for a text
  written without spaces, such as Japanese. The inventory window's `"word"` and
  its "has the word" rule do the same.
- **A text is never trimmed**: "demo " does not find "demolition". Spaces alone
  are refused.
- **A relation** (the last four) looks at what is around an entry. It looks only
  where the search looks (`folder`, `links`, `trash`, `library`), and holds no
  other relation. What is withheld (calling cards, landmarks) never makes one
  true. `in_set` under `any`, `all` and `not` joins, crosses and subtracts sets.
- **Nothing is dropped in silence**: an unknown key, an empty group, a blank or
  impossible text, a rule that only items can meet in a search of folders, or a
  set of the other kind is refused, with the number of its `node` (the outermost
  is 1, the others follow as they are written). 64 nodes and 8 levels at most.
- **A tag that does not exist**, or a pattern that no tag matches, is refused
  too: it would find nothing, and everything under a `not`. So is any rule on
  tags while they load, or while the user has them turned off.
- `folders: true` looks for folders, not items; its set holds folders.
- `links` is `exclude` unless said, and `include` when `where` has a `link` rule.

Every answer says what `ran`, in the same language, and each row its
`folder_name` and the text fields that `matched`. `offset` reads further.

Three questions a real assistant could not ask before:

    the word demo, outside the demo folders
    { "all": [ { "name": { "word": "demo" } },
               { "not": { "inside": { "name": { "contains": "demo" } } } } ] }

    what stands beside a match for Jake
    { "all": [ { "beside": { "name": { "word": "jake" } } },
               { "not": { "name": { "word": "jake" } } } ] }

    what is named as a folder, and is outside it
    { "named_as_folder": "outside" }

### Result sets

A search can give, with its first rows, a handle to everything it found. The
list is frozen: what the user approves is what was found. It belongs to the
session and lasts as long as it does; the 64 latest are kept. When a search
makes the oldest go, its answer lists those that are left (`sets_kept`: id,
count, age). A call that names one that is gone is refused, and told which one
it was.

## What the user decides

**The connection.** Until the user accepts it, an assistant can list the tools
and nothing more. Accepting it allows reading the user's own data. There is
one active assistant at a time, and everything granted ends with the session.

**With the mouse only.** A connection, the choice of another assistant, a change or a look is
accepted by a click of the mouse button, 0.7 seconds after it appears at the earliest (1.5 for a
request that follows an answer, or that takes the place of another), never by a
key. When the list of the waiting assistants changes, its buttons wait 0.7
seconds again.
The drawback is known: a screen reader or another program that presses
buttons for the user cannot accept either.

**Apart from it, and off at each session:**

- reading the world, where the user may build;
- with it, the names and descriptions of what others own there, which then go
  to the AI provider;
- calling cards and landmarks in the inventory's results: who the user's
  friends are and where they go;
- each group of tools a later feature adds.

**Every change.** A call that would change something answers with a job id,
and the viewer shows the request. One choice of the user's, below, lets small
ones run.

- A **batch** of local changes shows what it does, to how many things (the
  frozen list's own count), and each of them where it is and where it goes
  ("How a request reads", below). A change of outfit is a batch too, and shows
  all that comes off or moves.
- A **plan** others would see also needs a preview in the world.
- A **look** changes nothing, and is asked all the same: it names the angles,
  and is refused while nobody is at the computer.
- The request is made from what the viewer understood, never from a text
  the assistant wrote for it. Where a value is the assistant's (a tag, a
  search text), the request says so and quotes its first 40 characters on
  one line, between quotation marks and set apart from the viewer's own
  text, with its whole length when it is longer.
- One request is shown at a time, for two minutes, and one change runs at a
  time. No answer means no. Up to 8 more wait behind it ("The queue", below).
- The link can be cut while a request waits: the request ends with it, as
  declined, and nothing of it is done.
- Once approved, all the rules are checked again before anything happens, and
  at each step of the work. A job sends no more than what was approved.
- The last 8 approved changes can be undone, the newest first, one each time:
  by the user at any time (the button of the AI assistant window, even once the
  assistant is gone or the link is off, until they log out), or by the
  assistant with an approval, and only those of its own session ("Undo",
  below). What the user moved
  since stays where they put it. A folder the change made goes to the Trash,
  only if it is empty and still as it was made. It is not the inventory's own
  Undo (Ctrl+Z): that one undoes what the user did.

**The queue.** A call that would change something while a request is shown, or
while a change runs, waits for its turn: it is answered at once with its job
(`queued`) and its `position`. Up to 8 wait; one more is refused.

- It is worked out only when it comes to the front, from what is true then. One
  that is wrong by then (the thing is gone, or is already there) fails as a
  job, with its reason, and the next one comes.
- The window says how many wait ("2 more requests wait"), and "Decline all"
  declines them with the one shown. The next request slides in where the last
  one was: neither Approve nor Decline takes a click for 1.5 seconds.
- Disconnecting, or using another assistant, ends the whole queue: nothing of
  it is done.

**Undo.** The button says what a press takes back, and how many are left:
"Undo: moved 9 things (2 more)". The small changes made without asking since
the last approval are one, and go first. One that fails is passed over, and can
be tried again once the others are done. So is a change of the tags while the
user's own stands over it ("Tags", above); when only such ones are left,
nothing is undone and the answer says why. An undo that changes nothing but
this PC, such as one of the tags, needs no connection to the grid. While a request is shown, the user's
Undo takes that request away too, and it is not asked again; while a change
runs, it stops it and takes back what it did so far. Those in the queue stay. `undo_last_batch` is refused while
anything waits or runs; its answer says what was undone and how many of the
session's changes are left (`undos_left`).

**Waiting.** `job_status` takes `wait_seconds`, 50 at most: it answers as soon
as the job leaves the state it is in, or at the end of the wait. Eight such
calls can wait at once; one more is answered at once.

**Who said no.** The activity tells apart "You declined its request", "A request
expired without an answer" and "The viewer refused …" with the reason in words.
The assistant gets the same difference: `declined`, `expired`, or `failed` with
its reason.

**How a request reads.** Two requests in a row stand in the same place, so
each opens with its own action and count, in the viewer's words: "Move 6 items
to Hats", "Move 3 folders to a new folder “2023”", "Reorganize: 6 folders into
3 new folders", "Make a new folder in Clothes", "Put on 2 items", "Take off 1
item", "Tag 3,412 items", "Remove a tag from 40 items", "Make 12 tags", "Rename 2 tags",
"Merge a tag into another one", "Delete 1 tag".
Then what changes, as a diff **by place**: first the places that lose things,
then those that gain some. A place is a folder (with where it is), a folder to
make, marked "new", an attachment point, a type of clothing, or a tag. Under it, each
thing that leaves has a red minus and each one that arrives a green plus. What
the call did not name says so ("comes off too", "moves too").

- **New folders are a tree**: each stands under the one that holds it, with what
  arrives in it, and one that only holds others is there too.
- Six things at most are in sight on each side of a place, twelve or so in
  all. The rest is under "and 44 more", which opens a list that scrolls, and
  the place then says how many there are ("+50").
- Up to seven places that only lose things are each in sight. More than that
  are one line, "From 312 folders", which opens on every one of them with what
  leaves it: the first six of hundreds would tell nothing. So are the folders
  that only lose things when what moves goes to several folders ("From Current
  products", or "From 3 folders"): such a plan reads by where things go. Six
  places that gain things are in sight, the others under "and 3 more places".
- What the user could not know is never under such a line: what comes off or
  moves along, and a new folder's name.
- **A folder that moves says what goes with it**, at any depth ("12 items, 1
  folder inside"), and the line under the title adds them up: moving 6 folders
  is moving the 60 things in them. When some of it is not loaded, it says so
  instead of a number that would be too small.
- **A tag** is drawn as everywhere in the viewer, with how many things get it or
  lose it. What of it is new is marked "new" and quoted. Things that get a tag
  stay where they are: one line says where ("In 1,140 folders") and opens on
  them. Several tags are several places, and an item that gets two counts once
  in the title.
- **A tag that is renamed, merged or deleted** has a row of its own, all of them
  in sight: the tag, an arrow and what it becomes (the new part of a name marked
  and quoted, as for a new tag), then how many tags under it go along or are
  removed, and how many items lose it or go to the other tag.
- The search the things came from is under the diff, as an outline in the
  user's terms ("Name has the word “demo”", "Not:", and under it "In the same
  folder as one where:"). The viewer makes it from what it understood; only the
  quoted words are the assistant's. An age in days is the day it goes back to
  ("Acquired before: 20 Jul 2012"). An earlier result set says how many things
  it holds and names three of them. When a plan uses several searches, each says
  how many things it found, which may be more than what moves.
- "Items that end up with a tag and one under it: 68" stands above the diff, and
  does not scroll with it.
- What the request does, how many things and the buttons stay in the window.
  What is between them scrolls when it is long.
- The names of the user's things and folders are looked up by their ids when
  the request is drawn, never taken from the call. A name that exists nowhere
  yet, such as a new folder's, is quoted as the assistant's words.
- A request that comes within a minute of the user's last answer says "A new
  request" above it, lit for a moment, and can be approved after 1.5 seconds
  instead of 0.7. It asks for no other click.
- A request to undo says how many things go back, not which ones.
- The text is what every tool gets. A tool can add a drawing of its own in the
  viewer (`InPlace`: rows drawn in the inventory window where the things would
  go, for example), which the request would then offer to show. None has one
  yet, so there is no button for it.

**Small changes.** "Small inventory changes without asking" is off at each
connection. On, one rule holds for every tool that changes the inventory: the
change runs without a request while

- somebody used the computer in the last 10 minutes, and
- 25 things at most were changed since the user last approved a change, this
  one included.

Each thing it moves, tags, makes, renames or removes counts as one: an item
moved, a folder made, a tag put on an item ("Tags" above gives each tool's). A
folder that moves counts with all it holds, and asks when that is not all
loaded. Past the 25, the next change asks, and approving it starts the count
again. Turning the choice off and on, or connecting again, does not. A merge of
two tags always asks, as Undo cannot wholly put it back. A change of outfit and
a picture are not changes of the inventory: they always ask too.

So the names the assistant gives to new folders and tags, and the new names of
tags, can appear without a request. The activity quotes them ("Changed without
asking"), `activity_log` tells them, and Undo takes them back as it does approved
ones: the folders go to the Trash, the tags are removed or have their first
names again.

A tool says that it follows this rule with `ToolSpec::unasked`, which only a
change of the inventory can; the assistant then reads it in the tool's
description. A tool can stay out of it and always ask. The core counts, from
what the tool will change, make and take along (`Prompt::cost`).

The count runs over all the changes, not for each one, because an assistant
misled by a text of the inventory could make many small ones. Turning the
choice off stops a change it let run. One press of Undo takes back all that ran
unasked since the last approval.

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
| Assistants connected | 8, one of them active |
| Requests | 20 a second, 40 at once |
| Actions others see | one at a time, 2 a second, 1,500 a day |
| Inventory changes | 1,000 things a plan and 100 new folders, 50 things or one folder a second; no limit a day |
| Inventory changes without asking | 25 things since the user's last approval |
| Tags | 50,000 items and 100,000 tags on them a call, 100 new tags, 100 renamed or deleted, one merge; no limit a day |
| Changes of outfit | 20 things a call; each call is one of the actions others see |
| Pictures of the avatar | one request every 10 seconds, five pictures each |
| Parcels looked up | one a call at a time, 8 a second, 2,000 a day |
| Objects made | 200 (a setting, 1,000 at most), a tenth of the parcel's free room always left |
| Jobs | 4 active, an hour each at most; 8 more in the queue |
| Undo | the last 8 approved changes |
| Results of searches kept | 64 |
| A search | 64 nodes, 8 deep, 200 characters a text |

The limits of a day belong to the account: connecting again gives nothing
back. When the region refuses an action, the queue stops until the user lets
it go on. When nobody has used the computer for 10 minutes, or the system cannot
tell, changes are refused and jobs that change something wait. This check never
allows anything, and does not prove much: a program that moves the mouse counts
as somebody.

## The log

Everything the active assistant asks, everything sent to it, whole, and every
answer of the user goes to a log on this PC, for each account. Another one that
asks has one line, when it joins the list: its calls are refused and get
nothing of the user's. It is the only place where the user can
see what left it. It is in `agent-link/log` of the viewer's local data, one
JSON line for each record, for 30 days and 20 MB at most. A picture sent is a
file beside the log, named by its line; it counts in the 20 MB, and goes with
the part of the log that names it. The AI assistant
window sums it up, opens its folder and deletes it. Deleting it does not give
back what was used of the day's limits.

Each change that ended also has a line of its own (`"event":"changed"`): what
became of each thing, by ids, without names (but the path of a tag), 10,000 rows
at most. One row holds all the things that got the same tag, 100,000 in a call. It is the
only part that is read back, and only by `activity_log` (above). A log written
by an older version has no such line: its changes are not told. A change that
was running when the viewer crashed has none either.

Before the first use, the viewer says what an assistant can read and do, that
it goes to the AI provider the user chose, and that an account run mainly by a
program must be flagged as a scripted agent with Linden Lab.

## Adding a tool

A part of the viewer that has something to offer implements `Provider`
(`crates/aurora-viewer/src/mcp/mod.rs`) and is added to `all_providers`. It
declares its tools (`ToolSpec`: name, description, arguments, group, flags,
requirements), and answers with an `Output`. The core and the transport know
no tool by name and do not change. A tool that changes something also gives
what the user is asked (`prepare`: a word for its `action`, and a `diff`, each
thing with the place it is in and the one it goes to), the work (`apply`, `step`), the way back
(`undoable`, `undo`), and what it did for the log: `changes` gives a row for
each thing (ids and facts, no name, and a word `did`; or one for many things
that became the same, `history::pack`), `describe` tells such
rows again under the rules of the moment, and `kind` names them for
`activity_log`.

A tool whose changes stay on this PC has the flag `ChangesLocal` alone; it can
let small ones run unasked with `small_changes`. When the user can change the
same data in between, `undoable` says `superseded`: Undo passes over the change
for as long as it says so, and takes the next one.

A tool that acts on things of the inventory says which kinds (`accepts`), and
the core reads `ids`, `kind` and `set` for it. When the call does not do the
same to all of them, `each` names its list argument, and the core reads them in
every entry (`ApprovedCall::selections`). With `folders: true`, it also takes
`folders` there: the items inside them, at any depth, which the core works out,
and again when a request that waited is shown. A folder that is not loaded is
refused. The tool leaves out what it may not touch, as with `ids`. An argument
that names sets inside (`in_set`) is declared in `sets_in`: the core resolves
them (`ApprovedCall::sets`). Folders it makes go in `makes` of its
proposal, for those nothing goes straight into.

The `diff` (`aurora_mcp::diff`) says before what the rows of the log say
after: the thing, from where, to where, and whether it came along. A tool
makes both from the same facts. Its action gets a sentence in
`ui/agent_link.rs` (`title`); without one the request says how many things
will change. `sources` gives the folders of things that stay where they are, and
`tags` the tags that change whole, beside an empty `diff`. A
place of another kind is one more entry of
`Place`, with its name in `mcp::place_name` and its icon in
`ui/agent_link/diff.rs`. The text drawing is then there. A drawing in place is
one more entry of `InPlace`: the compiler shows where its button goes.
