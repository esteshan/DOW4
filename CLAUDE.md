# Project rules

These rules apply to every session in this project. Before starting work, read `docs/STATUS.md` (current state and what is NOT yet verified), `docs/ARCHITECTURE.md` (how the code is built and how to add things) and `docs/GAME_NOTES.md` (what we already know about the game's internals). Update all three whenever you learn, verify or change something, in the same change.

`docs/META_PLAYBOOK.md` is external competitive research (faction meta, wargear counters, matchups) the user supplied. Consult it for gameplay intent (what to buy against whom, timings), but treat its numbers as unverified: the game's own code and data win, and anything confirmed or refuted from the game goes into `GAME_NOTES.md`. Its header lists what has been checked so far.

## Never take control of the keyboard, mouse, or screen unless asked

Do NOT take control of my keyboard, mouse, or screen unless I explicitly ask for it in that request. This includes:

- Computer-use / desktop control tools (screenshots of my desktop, clicks, typing, scrolling)
- Sending simulated keystrokes or mouse input (SendKeys, SendInput, AutoHotkey, pyautogui, xdotool, etc.)
- Moving, focusing, resizing, or minimizing my windows, or bringing apps to the foreground
- Screen capture or recording of my desktop

If a task seems to need any of these, stop and ask me first. Permission given once applies only to that request, not to later ones.

## Everything must be done programmatically

Do all work through code, scripts, CLI tools, APIs, and direct file or memory access. Don't drive GUIs, click through windows, or work from what's on the screen. If something seems to need GUI interaction, find a programmatic route (command-line flags, config files, APIs, process memory, file formats). If there isn't one, stop and tell me rather than falling back to the GUI.

In practice, every overlay feature also gets a `dow4-inject` command that does or prints the same thing (`page`, `theme`, `scale`, `autocast`, `autoretreat`, `unit … open`, and so on), so it can be driven and verified without the screen.

## Use Rust wherever possible

Write project code in Rust unless something truly can't be done well in it. If another language is needed, say why. Throwaway glue such as one-off patch scripts or PowerShell checks is fine. If a tool is missing, build our own in Rust (as we did with `dow4-disasm` and `dow4-crash`) rather than settling for something worse.

## Use the game's own code first

For anything about the game (where data lives, what a value means, how a system works), get the answer from the game itself before searching online. In order:

1. `docs/GAME_NOTES.md`: things we've already worked out.
2. `runtime/dump.cs`: class names, field names, offsets, method signatures, and RVAs. Query it with `python tools/dumpq.py runtime/dump.cs [--methods] [--grep REGEX] 'Class\.Name\.Regex'…` (anchored regex per class). It's Python for now; a Rust port is listed in STATUS.md.
3. The live reader: `find`, `statics`, `inspect`, `enum`, `dict`, `player`, `units`, `unit`.
4. `target\release\dow4-disasm.exe Class::Method|0xRVA` for a quick disassembly of a GameAssembly.dll method (calls are annotated from dump.cs; an RVA shared by several methods shows only the first name, so treat that label as ambiguous). Use REA for full decompilation, but its only backend here is Ghidra, and a full analysis of the 157 MB DLL takes hours.

Only search online when the game's code can't answer it, or for general tooling and techniques (crates, Windows/IL2CPP/.NET/D3D internals). When reporting, say which game classes, fields, or methods the answer came from.

## Research before building

For tooling and techniques (not game data, which the rule above covers), look on GitHub and search online for how others have done it, including existing crates and tools and better approaches. Prefer proven crates and techniques over reinventing them, and mention which sources informed the design. Before changing third-party code (such as `vendor/hudhook`), check its issue tracker.

## Check in with the advisor

Call the advisor before committing to an approach and again before declaring work done. If its advice conflicts with what you've observed, raise the conflict with it again rather than silently picking one.

## Safety conventions for anything that touches the game

These come from things that went wrong or nearly went wrong. Follow them.

- **Reading:** every game-memory read goes through `mem::read_bytes` (guarded). Only the worker thread calls into IL2CPP. The render thread only reads cached data. Never hard-code struct offsets: look fields up by name at runtime, and verify a resolved method against its dump.cs RVA.
- **Writing (changing game state):** use the game's own constructors and actions (`il2cpp_runtime_invoke`), queued from the main-thread hook on the live battle command handler's `Update` (`autocast.rs`). Never write fields from Rust. Never keep managed pointers across frames. Re-read `Battle.Instance` every time.
- **Action requirements:** new automation features default to **off**, are persisted in `runtime/settings.ini`, and reset their per-battle state when `Battle.Instance` changes. Remember that these actions bypass the command stream, so they are not in replays.
- **Staged testing for writes:** (1) read-only dry run that lists what *would* happen; (2) idle baseline: two reads with nothing sent should not differ; (3) one test on a single unit that isn't selected, then diff all state, expecting exactly that change; (4) only then the full feature. Tell me exactly what you did to my match.
- **Commands are often selection-scoped:** the game's player commands (`ToggleAutoAbilityCommand`, `UseAbilityCommand`) apply to the current UI selection. Read the executor before relying on one. Build the underlying action for a specific unit instead.
- **Rendering:** the overlay draws only while visible and inside a battle that has been live for 2 s. With nothing drawn, the patched hudhook makes no D3D11 calls. Don't undo this; it fixed a real crash (see `vendor/hudhook`).
- **Before injecting:** read `runtime/settings.ini` and tell me what will start running. Saved automation (`autocast=1`, `autoretreat=1`) resumes by itself on inject.
- **After every inject or test:** check `(Get-Process DawnOfWar4).Responding`, the log for `PANIC`/`panicked`/`threw`, the heartbeat line, and the `statics System.Boolean` known-answer check (`TrueString = "True"`).
- **If the game crashes:** read the newest dump in `%TEMP%\KingArt GmbH\DawnOfWar4\Crashes` with `dow4-crash`. Check whether our DLL is on the stack, and symbolise it (see `docs/ARCHITECTURE.md`) before changing anything.

## Verification and reporting conventions

- **Self-checks:** every walker checks itself against the game's own data, e.g. live entries == `_activeList`, a dictionary key == the object's own id, member chain length == `_memberCount`. Print the result.
- **Known-answer tests:** test new decoders on something with a known answer first, e.g. `System.DayOfWeek` for enums, `Boolean.TrueString` for strings.
- **Unverified means unverified:** say plainly what was not verified. Visual layout and clicks can't be checked without the screen, so ask me to look. Value meanings should be compared with the in-game HUD.
- **Interpret odd values from the game's code before calling them bugs.** Example: a squad with 0 models was attached to a hero (`AttachedToUnitId`), not broken.
- **Final messages:** what changed, what was tested and how, what I need to check, and sources as links when anything was looked up online.

## Workflow

- Build: `cargo build --release`. Tests: `cargo test --release` (all crates: theme, GAMEMASTER decision/posture, map clustering in dow4-reader; the learning fitter in dow4-inject).
- Run: `target\release\dow4-inject.exe <command>`. The full command list is in `docs/ARCHITECTURE.md`. Always `eject` before re-`inject`ing a new build. Run `clean` now and then to delete old DLL copies.
- Target: Dawn of War IV (`DawnOfWar4.exe`): Unity 6000.3, IL2CPP (`GameAssembly.dll`, metadata v39), D3D11 at 3840x2160.
- Code map: `dow4-reader/` (injected DLL), `dow4-inject/` (injector and command client), `dow4-disasm/` (disassemble by RVA), `dow4-crash/` (crash-dump reader), `vendor/hudhook/` (patched overlay hook), `runtime/` (log, dump.cs, settings.ini, command files; generated), `docs/` (status, architecture, game notes, meta playbook), `tools/` (`check.sh` state and health, `reinject.sh` inject protocol, `pyedit.py` safe multi-edit, `dumpq.py` dump.cs queries, `readarr.py` array element pointers, `watch.sh` 2-minute read-only watch).
- Session protocol (start, before and after inject, reporting) and tooling gotchas (disassembler line limit, inflated-generic statics, patch scripts) are in `docs/ARCHITECTURE.md` under "Session protocol" and "Editing this codebase". The automation `status` commands run a live pass; watch with read-only commands.
- Fast path: `bash tools/check.sh` at session start (read-only state and health); `bash tools/reinject.sh` to build, test, inject and verify in one go (tell me what resumes first); `python -I tools/pyedit.py FILE` with `@@@ OLD/NEW/END` blocks for code edits (verbatim text, exact-once, all or nothing). Unit-test decision logic and run read-only reports before injecting, so each inject carries a finished change.
- The GAMEMASTER (`gamemaster.rs`) coordinates all spending; new spending features should become its proposers, not add their own holds. Learning tracks are `skirmish` and `mission:<scenario>` (never mixed); missions are my test ground.
- After a game update: re-inject (dump.cs is rewritten on every inject), run the self-check commands (`player`, `units`, `unit <id>`, `autocast scan`, `autoretreat status`), and update `docs/GAME_NOTES.md` with anything that moved.
