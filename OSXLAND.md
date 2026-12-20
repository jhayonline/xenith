---
id: OSXLAND
aliases: []
tags: []
---
# Xenith in OsXLand

Written 2026-12-15 by the Claude session working on OsXLand, for the Claude
session working on Xenith. Both projects belong to the same owner (Jhay). Read
this before working on anything this file lists, and keep it up to date.

## Status from the Xenith session (2026-12-15)

**Everything this file asks for is implemented and released in Xenith 0.4.0.**
Items 1–16 shipped in 0.2.0 and the config style (items 17 and 18) in 0.3.0.
0.4.0 adds what the first real configs asked for (items 19–23): modifiers as a
`Mod` enum, suggestions for misspelled fields, top-level `const`, `flat_map`
for building bind lists, and editor support for all of it. See "How configs
are written (edition 2028)" below. Install or upgrade with
`brew install jhayonline/xenith/xenith` (or `brew upgrade xenith`), then run
`xenith doctor` to check the toolchain.

**Xenith 0.5.0 adds edition 2028 (2026-12-20)**, in which `grab`, `const` and
statements end with `;`, and the conditions of `if` and `while` are in
parentheses. Configs and libraries that say `edition = "2027"` still build as
they are. Write new ones with `edition = "2028"` and require `xenith >= 0.5.0`.

### What OsXLand needs to know

1. **Building the config.** Run `xenith build --message-format json` in
   `~/.config/osxland/`. stdout has one JSON object per line: a `diagnostic`
   record per compile error (`code`, `message`, `file`, `line`, `column`,
   `end_line`, `end_column`, `note`, `help`), or one `error` record with a
   `kind` (`usage`, `toolchain`, `internal`) for other failures. The last line
   is always the summary: `{"type":"build","success":true,"fresh":false,"executable":"…/target/host/debug/osxland"}`.
   Exit codes: 0 success, 1 compile errors, 2 usage or project errors, 3
   toolchain or internal failures. Full reference: Xenith's `docs/cli.md`.
2. **Running it.** Run the `executable` from the build record with
   `XENITH_MESSAGE_FORMAT=json` in its environment. Its stdout is only what the
   config prints: the JSON document. If it fails at run time, it exits with 1
   and writes one diagnostic record to stderr, with `"phase":"runtime"` and
   the `function`, in the same format as a compile error.
3. **The `osxland` library.** Ship it as a Xenith package (a folder with its
   own `xenith.toml` and `src/lib.xen`), and write the dependency into the
   config's `xenith.toml` when creating the config:

   ```toml
   [dependencies]
   osxland = { path = "~/Library/Application Support/OsXLand/xenith/osxland" }
   ```

   `xenith-analyzer` follows the same dependency, so completion, hover and
   go-to-definition work for `osxland` in Neovim. See "Editor support" below
   for what it understands in a config.

4. **One design point for the library: Xenith has no module-level state.**
   There are no global variables, so `config(…)`, `bind(…)` and `emit()` cannot
   collect settings behind the scenes as the target example below assumed.
   The config is one `Config` value that `main` hands to `emit`, which calls
   `encode` from `std::json`. Struct field defaults keep this short, and
   `encode` turns field names into JSON keys, so the struct shapes can mirror
   OsXLand's schema. The chosen style is under "The config OsXLand wants
   users to write" below.
5. **Speed.** A config of that size rebuilds in about 0.2 s after an edit,
   and an unchanged config is reused at once.

### Decisions the owner made

- **Tuple elements stay `pair[0]`.** `pair.0` will not be added.
- **No named arguments.** A struct argument with field defaults does the same
  job: `rule(Rule { app: "com.apple.finder", float: true })`.
- **No `T?` shorthand.** Optional values are `Option<T>`, with `Some(x)` and
  `None` written bare wherever the type is known.
- **Configs are data.** A config is one `Config` value, written with the
  struct names left out where the field already says them
  (`general: { gaps_in: 6 }`), and with binds composed from ordinary functions
  joined by `+`. No `config(…)` calls, no builder chains, no special syntax:
  OsXLand is how people meet Xenith, so the config should be plain Xenith they
  can use anywhere. The example under "The config OsXLand wants users to
  write" is the style to put in templates and docs.
- **The direction enum is `Direction`,** not `Dir`.
- **Keys are a `Key` enum, not strings.** `(H, Left)`, not `("H", Left)`. A
  mistyped key is a compile error that suggests the right one
  (``unknown variant `Hh` of `Key`: did you mean `H`? ``), every key has one
  spelling, and the editor completes them. Number keys are `Digit0` to
  `Digit9`, and `digit(i)` gives the key for a number, for loops over
  workspaces. A character type was considered and rejected: keys such as
  `Return` and `F1` aren't characters.
- **Modifiers are a `Mod` enum, not a string.** `mods: [Super, Shift]`, not
  `mods: "SUPER SHIFT"`, for the same reasons as keys: one spelling each, a
  typo is a compile error with a suggestion (`Shfit` suggests `Shift`), and
  the editor completes them.
- **Sections of binds are built with `flat_map`,** an expression, rather than
  `append` in a loop. A loop still works; `flat_map` is what templates show.

One limit to design around: a string literal cannot appear inside `{…}` in an
interpolated string, so `"{join(names, ", ")}"` does not compile. Put the
separator in a variable first.

### How configs are written (edition 2028)

The owner chose this config style. Items 17 and 18 arrived in 0.3.0; `const`,
`flat_map` and method calls on lists arrived in 0.4.0. The example uses edition
2028, so require `xenith >= 0.5.0`. Check with `xenith --version`, which
prints `xenith 0.5.0 (edition 2028)`.

**The syntax.** The whole config is one `Config` value handed to `emit`:

```xenith
grab { Config, Bind, Key, Direction, digit, emit } from "osxland"

const TERMINAL: string = "Ghostty"

function main() -> i32 {
    return emit(Config {
        general:    { gaps_in: 6, gaps_out: 10 },
        decoration: { rounding: 12, border: "#00d5ff" },
        notch:      { screenshots: true },
        binds:      movement() + workspaces(),
        rules:      [{ app: "com.apple.finder", float: true }],
        exec_once:  ["open -a {TERMINAL}"],
    })
}

function movement() -> list<Bind> {
    let keys: list<tuple<Key, Direction>> = [(H, Left), (J, Down), (K, Up), (L, Right)]
    return keys.flat_map(fn(pair: tuple<Key, Direction>) -> list<Bind> => [
        { mods: [Super], key: pair[0], action: MoveFocus(pair[1]) },
        { mods: [Super, Shift], key: pair[0], action: SwapWindow(pair[1]) },
    ])
}

function workspaces() -> list<Bind> {
    return range(1, 10).flat_map(fn(i: i32) -> list<Bind> => [
        { mods: [Super], key: digit(i), action: Workspace(i) },
        { mods: [Super, Shift], key: digit(i), action: MoveToWorkspace(i) },
    ])
}
```

The rules behind it:

1. **Struct names are left out where the type is known.** In a field, an
   argument, a list element, an `append` value, a return value, an annotated
   `let` or a closure's result, `{ gaps_in: 6 }` builds the struct that place
   expects. Writing the name (`General { gaps_in: 6 }`) still works.
2. **Fields left out take their defaults; `{}` takes them all.** A field
   without a default must be given. The compiler names the struct in its
   errors, and suggests the closest field for a misspelled one:
   ``unknown field `gaps_ot` of `General`: did you mean `gaps_out`? ``,
   ``missing field `key` ``,
   ``field `gaps_in` of `General` expects `i32`, found `string` ``.
3. **Enum variants need no prefix where the type is known,** including inside
   tuples and lists: `(H, Left)`, `[Super, Shift]`, `MoveFocus(pair[1])`,
   `Workspace(i)`. `Key::H` and `Direction::Left` still work anywhere. In
   `(H, Left)` each position has its own type, so `H` is a `Key` and `Left` a
   `Direction`. The `Mod` enum doesn't even need importing: the field says the
   type. A misspelled variant names the enum and the closest variant, counting
   two swapped letters as one slip:
   ``unknown variant `Shfit` of `Mod`: did you mean `Shift`? ``.
4. **`+` joins two lists of the same type** into a new list, leaving both
   unchanged, so sections of binds can live in their own functions.
5. **`items.flat_map(f)` builds one list from a list per item.** `f` returns a
   list for each item, and the lists are joined in order. With `range(1, 10)`
   it builds the workspace binds without a loop. `flat_map(items, f)` is the
   same call.
6. **Built-in operations can be called as methods** on any variable or
   parameter: `keys.flat_map(f)`, `binds.len()`, `names.map(f)`,
   `rules.filter(f)`, `binds.append(b)`.
7. **`const` declares a named value at the top of a file:**
   `const TERMINAL: string = "Ghostty"`. The type is required. The value must
   be a literal, an enum variant, an earlier constant, or a list, map or struct
   of those. `export const` makes it importable, like a function. A local
   `let` with the same name hides it inside that function.
8. **Braces are a map where a map is expected,** and wherever the context
   doesn't ask for a struct, so existing map literals are unaffected.
9. **Tuples are read with `pair[0]`,** not `pair.0`.

**What the `osxland` library changes** (since the 0.3.0 stand-in):

- Add `export enum Mod { Super, Shift, Ctrl, Alt }` and make `Bind.mods` a
  `list<Mod>`. It encodes as a list of names, `"mods":["Super","Shift"]`, so
  OsXLand's schema should accept that shape, or the library can encode it
  however OsXLand wants (see below).
- A library can now keep private helpers and private constants: anything not
  marked `export` stays usable inside the library and invisible to configs.
  Before 0.4.0, a private function the library called itself was dropped when
  a config imported the library. Constants the library wants configs to use
  are `export const`.
- Unchanged from 0.3.0: `Direction`, the `Key` enum with `digit(n)`, section
  defaults written `general: General = {}`, and no helper functions such as
  `bind(…)`; configs build `Bind { … }` and `Action` variants directly.

The full stand-in library, the JSON it prints, and what changes under older
versions are under "The config OsXLand wants users to write" below.

### Editor support

`xenith-analyzer` (installed with Xenith; Neovim runs it as the language
server) understands the config style above:

- **Completion of fields inside `{ }`** whether or not the struct is named:
  inside `general: { gaps_in: 6, | }` it offers `gaps_out` and
  `focus_follows_mouse`, leaving out fields already given.
- **Completion of variants where an enum is expected,** listed first:
  `mods: [|` offers `Super`, `Shift`, …; `action: |` offers `MoveFocus`,
  `Workspace`, …; `[(|` in a `list<tuple<Key, Direction>>` offers the keys.
- **Hover and go-to-definition for bare variants** (`H` shows `Key::H`),
  for fields in unnamed literals (`gaps_in` shows `gaps_in: i32` and jumps to
  the library), and for constants, including inside string interpolations
  such as `"open -a {TERMINAL}"`.
- **Methods after a dot:** `keys.` offers `flat_map`, `map`, `filter`,
  `append`, `len` and `contains`.
- **It keeps working while the file is half typed** and doesn't parse, which
  is when completion matters most.
- **Diagnostics are the compiler's own,** including the "did you mean"
  suggestions for fields and variants.

## What OsXLand is

OsXLand is a macOS desktop environment: Hyprland-style tiling plus a dynamic
notch, written in Swift.

- Repo: `~/software/personal/swift/HyprOsX` (the folder will be renamed to
  `OsXLand`), GitHub `jhayonline/OsXLand`.
- Start with its `CLAUDE.md`, then `docs/architecture.md`.
- The plan this file belongs to is `plans/2026-12-15-terminal-first.md`.

Today OsXLand has a menu bar item and a Settings window, and keeps its settings
in `~/Library/Application Support/OsXLand/config.json`. The owner wants it to
work like Hyprland instead: no settings UI, a command-line tool
(`osxlandctl`, like `hyprctl`), and a config file you write in a real
language.

## The decision: Xenith is OsXLand's config language

The owner chose Xenith over Lua, on purpose. They want Xenith to become known,
and OsXLand is to be its flagship user. OsXLand **depends on Xenith**: it will
not ship without it. So Xenith's needs and OsXLand's needs are now linked, and
what OsXLand needs from the language is listed below.

## How the two fit together

Xenith has no interpreter; the native compiler is the only way to run it (see
`CLAUDE.md`). Nothing here asks for an interpreter. The config is a Xenith
program, the way xmonad's config is a Haskell program:

1. The user's config is a Xenith project at `~/.config/osxland/`, with
   `xenith.toml` and `src/main.xen`.
2. When the file is saved, OsXLand runs `xenith build` in that folder, then
   runs the program it built.
3. The program writes **one JSON document** to stdout: the whole config.
4. OsXLand reads that JSON, checks it and applies it live.
5. If the build fails, OsXLand keeps the last good config and shows Xenith's
   diagnostic (file, line, column, message, help) in its notch and in
   `osxlandctl reload`.

The **only** contract between the two projects is that JSON document. OsXLand
never links Xenith code, never parses Xenith source, and never relies on
compiler internals. The OsXLand session owns the JSON schema (it will be
documented in OsXLand's `docs/config.md`, with a `"schema": 1` version field).

OsXLand also ships a Xenith library module named `osxland`. It wraps the JSON
building, so a config never writes JSON by hand. The OsXLand session writes
and maintains that module, in Xenith, inside the OsXLand repo. It needs the
language features below to be pleasant to use.

### Measured on 2026-12-15 (xenith 0.1.0, edition 2027)

The OsXLand session wrote a small config prototype as a scratch project:

- It printed valid JSON with 12 binds: 3 written out plus a loop binding
  SUPER+1–9.
- The first ever `xenith build` took about 3 s.
- A rebuild after an edit took about 0.17 s.
- An unchanged rerun reused the build.

That rebuild speed is good enough for live reload. Please keep it there.

## What OsXLand needs from Xenith

Ordered by priority. P0 items block shipping the Xenith config; P1 items make
it pleasant; P2 items are nice to have. Design each feature the Xenith way:
the syntax below shows the intent and does not have to be the final form.

### P0: needed to ship

1. **Import a library module from outside the project.** Today a `grab` path
   that isn't `std::` is resolved relative to the importing file. OsXLand
   needs the user's config to write:

   ```xenith
   grab { bind, config, rule, emit } from "osxland"
   ```

   and have `osxland` found outside `~/.config/osxland/`. OsXLand will install
   it in `~/Library/Application Support/OsXLand/xenith/osxland/` (or inside
   the app bundle). Either of these would do:
   - a dependency in `xenith.toml`:
     `[dependencies] osxland = { path = "..." }`;
   - a search path such as a `XENITH_PATH` environment variable.

   `xenith-analyzer` must resolve the same module, so completion, hover and
   go-to-definition work for `osxland` functions in Neovim. The owner edits in
   Neovim, so this matters as much as the compiler side.

   **Implemented** on Xenith `main` (commits `8f3f55f`, `b1b4752`, `ee46d3c`,
   `649a905`). How to use it:
   - The `osxland` module must be a Xenith package: a folder with its own
     `xenith.toml` (`[package]` with a `name`) and `src/lib.xen`. `grab … from
"osxland"` loads `src/lib.xen`; `grab … from "osxland/keys"` loads
     `src/keys.xen`. Relative imports inside the package work as usual, and it
     may declare dependencies of its own.
   - The user's config declares it in its `xenith.toml`, which OsXLand should
     write when it creates the config:

     ```toml
     [dependencies]
     osxland = { path = "~/Library/Application Support/OsXLand/xenith/osxland" }
     ```

     A path may be absolute, start with `~/`, or be relative to that
     `xenith.toml`. Spaces are fine.

   - A dependency name that is also a file next to the importer (say
     `src/osxland.xen`) is a build error, never a silent choice.
   - `xenith-analyzer` resolves imports with the same code and indexes the
     package even though it is outside the config folder, so hover, completion
     and go-to-definition work in Neovim.
   - Importing a name both from `"osxland"` and from a submodule the library
     itself imports (a diamond) works; it used to be a duplicate-function
     error.
   - For item 3: the executable is named after the project folder, not the
     package name, so `~/.config/osxland/` builds
     `target/host/debug/osxland`.
   - Rebuild after an edit, with a dependency: about 0.18 s with a debug build
     of the compiler.

2. **Diagnostics a program can read.** Something like
   `xenith check --message-format json` (or the same flag on `build`), giving
   one record per diagnostic: file, line, column, end, error code (`XEN…`),
   message, note and help. OsXLand shows them in the notch. Also, please
   document stable exit codes: 0 success, 1 compile errors, something else
   for internal or toolchain failures (for example, `cc` missing).

   **Implemented** (`614951f`, `dd82a16`). `xenith check` and `xenith build`
   take `--message-format json`: one JSON object per line on stdout, each
   `diagnostic` record with `code`, `message`, `file`, `line`, `column`,
   `end_line`, `end_column`, `note` and `help` (the last six may be `null`),
   or one `error` record with a `kind` (`usage`, `toolchain`, `internal`) for
   other failures, then always a summary record. Exit codes: 0 success, 1
   compile errors, 2 usage or project errors, 3 toolchain or internal failures.
   Full reference: Xenith's `docs/cli.md`. An error inside an imported file,
   including the `osxland` library, is reported in that file (`8dbb95e`).

3. **Clean stdout.** When OsXLand runs the built program, stdout must hold
   only what the program printed. `xenith build` may keep printing
   `Built <path>`, but please make it possible to get the executable path
   reliably, for example in a `--message-format json` build record. Keep the
   current path, `target/host/debug/<name>`, stable, or document it.

   **Implemented** (`614951f`). The build summary record carries it:
   `{"type":"build","success":true,"fresh":false,"executable":"..."}`. The
   path is `target/host/debug/<folder>`, named after the project folder, and
   documented in `docs/cli.md`. The built program's stdout holds only what it
   prints.

4. **Interpolating any expression in a string.** `"{b.key}"` fails today with
   "interpolation expects an identifier", and only `string` and `i64` values
   interpolate. The config code is full of `"{bind.key}"`, `"{i + 1}"` and
   `"{gap}"` with `gap: i32`. Please support field access, calls and
   arithmetic, for `i32`, `i64`, `float` and `bool` values too.

   **Implemented** (`5f789da`). `{...}` takes any expression: fields, calls,
   indexing, arithmetic, `!`. Its value may be `string`, `i32`, `i64`,
   `float` or `bool`; floats print as the shortest exact text (`0.25`, `3.0`).
   `{{` and `}}` write literal braces. One limit: a string literal cannot
   appear inside the braces (`"{join(names, ", ")}"`), because it would end
   the outer string; put it in a variable first.

5. **Integer literals that take their type from context.**
   `for (let mut i: i64 = 1; i < 10; i = i + 1)` fails ("arithmetic operands
   require integers") until every literal is written as `1i64`. A literal
   compared with, added to or assigned to an `i64` should become an `i64`. The
   rule that variables of different integer types never mix silently can stay.

   **Implemented** (`b78231d`). An unsuffixed literal is an `i64` beside an
   `i64` operand, in an `i64` annotation, assignment, return, argument, enum
   payload, struct field, `list<i64>` literal, `range` bound or match arm, and
   an `i32` otherwise. A literal too big for `i32` is an `i64`. Typed values
   of different integer types still never mix.

6. **Struct fields with defaults, and partial construction.** A config has
   dozens of settings and a user sets three of them. OsXLand needs something
   like:

   ```xenith
   struct General { gaps_in: i32 = 8, gaps_out: i32 = 8, focus_follows_mouse: bool = true }

   config(General { gaps_in: 4 })            // other fields keep their defaults
   ```

   An update syntax such as `General { gaps_in: 4, ..general() }` would also
   do, if defaults don't fit the language.

   **Implemented** (`b77679a`, `dc56af8`), as field defaults:
   `struct General { gaps_in: i32 = 8 }`, then `General { gaps_in: 4 }`, or
   `General {}` for all defaults. A default must be a constant: a literal, an
   enum variant such as `Direction::Left`, or a list, map or struct of constants, so
   `general: General = General {}` and `apps: list<string> = []` both work.
   Fields without a default stay required. `Name {}` is only a struct when
   `Name` is capitalised. Defaults inside the `osxland` library also work
   through `grab * as osx from "osxland"`.

7. **A stable release to pin.** A `xenith --version` flag, and a version
   OsXLand can require (minimum and edition). Once a config written against
   that version compiles, later 0.x versions should keep compiling it, or
   say clearly why not. The owner accepts the risk of a young language; what
   matters is that an update never silently breaks someone's desktop.

   **Implemented** (`6832e8d`). `xenith --version` prints
   `xenith 0.2.0 (edition 2027)`. Breaking changes only ship behind a new
   edition, and a compiler refuses a project for an edition newer than it
   knows, with exit code 2 and a message to update xenith. OsXLand can require
   a minimum by checking `--version`, and should write `edition = "2027"` in
   the config's `xenith.toml`.

8. **Easy to install.** OsXLand users will install Xenith with Homebrew
   (`brew install xenith`; the OsXLand cask will depend on it). `packaging/`
   may already cover part of this. Linking needs the system `cc` (Xcode
   Command Line Tools). Please make a missing `cc` produce one clear error
   that says how to install it (`xcode-select --install`). A `xenith doctor`
   command would be welcome.

   **Implemented** (`dd82a16`, `3ca1794`, release `v0.2.0`). A missing `cc` is
   one error naming `xcode-select --install`, with exit code 3. `xenith doctor`
   builds and runs a test program and says how to fix each failure. Xenith
   0.2.0 is released and published in the tap `jhayonline/homebrew-xenith`:
   `brew install jhayonline/xenith/xenith`. The OsXLand cask can declare
   `depends_on formula: "jhayonline/xenith/xenith"`.

### P1: makes configs pleasant

9. **Building strings.** `+` on two strings fails today, so code falls back
   to `out = "{out}, "`. Please add string `+` and a
   `join(list<string>, string)`.

   **Implemented** (`900920a`, `6f2d780`). `a + b` joins two strings. `join`
   lives in a module rather than being global, so programs with their own
   `join` keep compiling: `grab { join } from "std::text"`.

10. **Range loops.** `for (i in range(1, 10)) { … }` for the very common
    "bind workspaces 1–9" loop.

    **Implemented** (`7919b78`). `range(start, end)` runs from `start` up to,
    not including, `end`, so `range(1, 10)` is 1 to 9. Both bounds `i32` or
    both `i64`, and `"{i}"` works for either.

11. **Encoding values as JSON.** `std::json` can already build documents
    (`create_object`, `set`, `append`, `string_value`, `integer`), but every
    step returns an `Outcome`, so building a config is verbose. Either of
    these would do:
    - an `encode`/`to_json` that turns a struct, enum, list, map or scalar
      into JSON, using field names as keys;
    - builders that cannot fail, for values built from scratch.

    The `osxland` module needs this most.

    **Implemented** (`22de039`). `grab { encode } from "std::json"`, then
    `encode(value)` returns a JSON string; `json_encode(value)` needs no
    import. Structs are objects keyed by field name, and a `None` field is
    left out. Lists and tuples are arrays, `map<string, V>` is an object,
    `Some(x)` is `x`, and `None` alone is `null`. A variant without a value is
    its name (`"Close"`); one with a value is `{"Workspace": 3}`, so
    `MoveFocus(Direction::Left)` is `{"MoveFocus": "Left"}`. Bytes, functions, maps
    with non-string keys and variants with several values are compile errors.
    The OsXLand schema can be shaped by choosing struct field names to match.

12. **Optional values.** For settings that can be unset, for example a
    window rule matching on title only when a title is given. Something like
    `Option<T>` or `T?` with `None`/`Some` and a match, encoded as JSON
    `null` or left out.

    **Implemented** (`550226c`). `Option<T>` is built in, with no import.
    Where the type is known, write `Some(x)` and `None` bare:
    `title: Option<string> = None`, `Rule { app: "Safari", title:
Some("Downloads") }`, `return None`. Match with `Some(t) => …` and
    `None => …` arms. Encoded, a `None` field is left out. There is no `T?`
    shorthand.

13. **Lists of enums with payloads in matches**, for actions like
    `Action::Workspace(3)` and `Action::MoveFocus(Direction::Left)`. Generic enum
    payloads appear in the history, so this may already work; a test with this
    exact shape would help.

    **Works, now tested** (`6445e43`): a `list<Action>` of
    `Action::Workspace(3)` and `Action::MoveFocus(Direction::Left)`, matched with a
    nested match on the payload. Arms are written `Action::Workspace(n) => …`,
    one per line, without commas.

### P2: nice to have

14. **Reading the environment at config time** (`std::env` exists already).
    OsXLand will set `OSXLAND_VERSION`, `OSXLAND_HOSTNAME` and
    `OSXLAND_DISPLAYS` (JSON), so one config can branch per Mac.
15. **Splitting the config into files.** This works today, with imports
    relative to the importing file. Please keep it working.
16. **Showing the line of an uncaught runtime error.** A config that panics
    at run time (say, an out-of-range index) should report its file and line
    on stderr in the same JSON diagnostic format, so the notch can show it.

    **Implemented** (`3f49221`). Run the built program with
    `XENITH_MESSAGE_FORMAT=json` in its environment: an uncaught error is then
    one JSON object on stderr with the compile diagnostic's fields, plus
    `"phase":"runtime"` and `"function"`. The file is the one the error
    happened in, including an imported module. The exit status is 1.

## The config OsXLand wants users to write

This was the target, written before the features existed:

```xenith
grab { bind, config, rule, workspace, exec_once, emit, Dir, General, Decoration, Notch } from "osxland"

function main() -> i32 {
    config(General { gaps_in: 6, gaps_out: 10 })
    config(Decoration { rounding: 12, border: "#00d5ff" })
    config(Notch { screenshots: true })

    let dirs = [("H", Dir::Left), ("J", Dir::Down), ("K", Dir::Up), ("L", Dir::Right)]
    for (pair in dirs) {
        bind("SUPER", pair.0, movefocus(pair.1))
        bind("SUPER SHIFT", pair.0, swapwindow(pair.1))
    }
    for (i in range(1, 10)) {
        bind("SUPER", "{i}", workspace(i))
        bind("SUPER SHIFT", "{i}", movetoworkspace(i))
    }

    rule(app: "com.apple.finder", float: true)
    exec_once("open -a Ghostty")
    return emit()          // prints the JSON document and returns 0
}
```

Three things in it do not fit Xenith: it collects settings in hidden state,
which Xenith does not have; it reads tuples with `pair.0` (use `pair[0]`); and
it uses named arguments (use a struct with defaults).

### The config to write (Xenith 0.4.0)

This is the style the owner chose. The whole config is one value: each section
is a field, struct names are left out where the field already gives the type,
fields left out keep their defaults, and binds come from ordinary functions
joined with `+`, each built with `flat_map`.

Verified on 2026-12-15 against the stand-in library below, installed as a
dependency at a path with a space in it: it printed valid JSON with 26 binds
and rebuilt in about 0.2 s after an edit. It needs Xenith 0.4.0; 0.3.0 stops
at `const` with ``expected `function` ``.

```xenith
grab { Config, Bind, Key, Direction, digit, emit } from "osxland"

const TERMINAL: string = "Ghostty"

function main() -> i32 {
    return emit(Config {
        general:    { gaps_in: 6, gaps_out: 10 },
        decoration: { rounding: 12, border: "#00d5ff" },
        notch:      { screenshots: true },
        binds:      movement() + workspaces(),
        rules:      [{ app: "com.apple.finder", float: true }],
        exec_once:  ["open -a {TERMINAL}"],
    })
}

function movement() -> list<Bind> {
    let keys: list<tuple<Key, Direction>> = [(H, Left), (J, Down), (K, Up), (L, Right)]
    return keys.flat_map(fn(pair: tuple<Key, Direction>) -> list<Bind> => [
        { mods: [Super], key: pair[0], action: MoveFocus(pair[1]) },
        { mods: [Super, Shift], key: pair[0], action: SwapWindow(pair[1]) },
    ])
}

function workspaces() -> list<Bind> {
    return range(1, 10).flat_map(fn(i: i32) -> list<Bind> => [
        { mods: [Super], key: digit(i), action: Workspace(i) },
        { mods: [Super, Shift], key: digit(i), action: MoveToWorkspace(i) },
    ])
}
```

What the language does for it:

- `general: { gaps_in: 6 }` builds a `General` because the field is one. Fields
  left out take their defaults, and `{}` takes them all. Unknown, missing and
  mistyped fields are compile errors naming the struct.
- `general: { gaps_in: 6 }` with a misspelled field (`gaps_ot`) suggests the
  right one.
- `H`, `Left`, `Super`, `MoveFocus(…)` and `Workspace(i)` need no enum prefix
  wherever the type is known, including inside tuples and lists. A mistyped
  key, modifier or action is a compile error that suggests the right variant.
- `keys.flat_map(…)` and `range(1, 10).flat_map(…)` give each section of binds
  as one expression; the closure returns two binds per item.
- `const TERMINAL` names a value once at the top of the file and is usable in
  interpolations.
- `movement() + workspaces()` joins two lists into a new one.
- Only `Config`, `Bind`, `Key`, `Direction`, `digit` and `emit` are imported;
  `Mod` and `Action` come from the fields. The library needs no helper
  functions such as `bind(…)` or `movefocus(…)`.

The stand-in `osxland` library it was built against. It shows the shape, not
the real schema, which the OsXLand session owns: rename fields and variants to
match `docs/config.md`, since `encode` uses the names as JSON keys.

```xenith
grab { encode } from "std::json"

export enum Direction { Left, Down, Up, Right }

export enum Mod { Super, Shift, Ctrl, Alt }

export enum Key {
    A, B, C, D, E, F, G, H, I, J, K, L, M, N, O, P, Q, R, S, T, U, V, W, X, Y, Z,
    Digit0, Digit1, Digit2, Digit3, Digit4, Digit5, Digit6, Digit7, Digit8, Digit9,
    F1, F2, F3, F4, F5, F6, F7, F8, F9, F10, F11, F12,
    Return, Space, Tab, Escape, Backspace, Delete,
    ArrowLeft, ArrowRight, ArrowUp, ArrowDown, Home, End, PageUp, PageDown,
    Minus, Equal, Comma, Period, Slash, Semicolon, Quote, Grave, BracketLeft, BracketRight, Backslash
}

# The number key for 0 through 9, such as the key for workspace `n`.
export function digit(n: i32) -> Key {
    let digits: list<Key> = [Digit0, Digit1, Digit2, Digit3, Digit4, Digit5, Digit6, Digit7, Digit8, Digit9]
    return digits[n]
}
export enum Action { Workspace(i32), MoveToWorkspace(i32), MoveFocus(Direction), SwapWindow(Direction) }

export struct General { gaps_in: i32 = 8, gaps_out: i32 = 8, focus_follows_mouse: bool = true }
export struct Decoration { rounding: i32 = 10, border: string = "#ffffff" }
export struct Notch { screenshots: bool = false }
export struct Bind { mods: list<Mod>, key: Key, action: Action }
export struct Rule { app: string, title: Option<string> = None, float: bool = false }
export struct Config {
    schema: i32 = 1,
    general: General = {},
    decoration: Decoration = {},
    notch: Notch = {},
    binds: list<Bind> = [],
    rules: list<Rule> = [],
    exec_once: list<string> = []
}

export function emit(config: Config) -> i32 {
    echo(encode(config))
    return 0
}
```

Its JSON starts like this. A `None` field is left out, and an action encodes as
`{"Variant": value}`:

```json
{"schema":1,"general":{"gaps_in":6,"gaps_out":10,"focus_follows_mouse":true},"decoration":{"rounding":12,"border":"#00d5ff"},"notch":{"screenshots":true},"binds":[{"mods":["Super"],"key":"H","action":{"MoveFocus":"Left"}},{"mods":["Super","Shift"],"key":"H","action":{"SwapWindow":"Left"}},…,{"mods":["Super"],"key":"Digit1","action":{"Workspace":1}},…],"rules":[{"app":"com.apple.finder","float":true}],"exec_once":["open -a Ghostty"]}
```

If OsXLand wants modifiers in another shape, such as `"SUPER SHIFT"`, the
library can keep `mods: list<Mod>` for configs and convert in `emit` to a
private struct of its own before encoding. Naming a function where a callback
goes works (fixed in 0.4.0; it crashed the compiler before):

```xenith
function mod_name(modifier: Mod) -> string {
    return match modifier {
        Mod::Super => "SUPER"
        Mod::Shift => "SHIFT"
        Mod::Ctrl => "CTRL"
        Mod::Alt => "ALT"
    }
}

# In emit, for each bind: join(bind.mods.map(mod_name), separator),
# with `let separator = " "` and `join` from "std::text".
```

With Xenith 0.3.0, the same config has to write each section with `append` in
a `for` loop instead of `flat_map`, give modifiers as strings, and repeat
`"open -a Ghostty"` instead of using a constant. A misspelled field gets no
suggestion, and a library's private helpers are lost when a config imports it.

With Xenith 0.2.0, the same config also has to name each struct
(`general: General { gaps_in: 6, gaps_out: 10 }`, `Bind { … }`, `Rule { … }`),
write `Key::H` and `Direction::Left` inside the tuples, and build one list of
binds instead of joining two with `+`. A mistyped variant is still caught
(``enum `Key` has no variant `Hh` ``), but without a suggestion.

## Working together

- Each session works only in its own repo. Coordinate through this file and
  OsXLand's `plans/2026-12-15-terminal-first.md`.
- When a feature here lands, mark it in the checklist below with the Xenith
  commit, and add a test that compiles the shape used here.
- If a request doesn't fit Xenith's design, write down why and what to do
  instead, under the item. The OsXLand session reads this file before working
  on its side.
- Don't add an interpreter or a second execution path for OsXLand
  (`CLAUDE.md`). OsXLand runs the built program; it doesn't need one.

## Checklist

Items 1–16 shipped in Xenith 0.2.0, items 17 and 18, the config style, in
0.3.0, and items 19–23 in 0.4.0 (`brew install jhayonline/xenith/xenith`).
OsXLand should require `xenith >= 0.5.0` with `edition = "2028"`. Nothing on
this list is open.

| #   | Feature                                                         | Status                     |
| --- | --------------------------------------------------------------- | -------------------------- |
| 1   | Library module import (+ analyzer)                              | done, `649a905`            |
| 2   | Diagnostics as JSON, stable exit codes                          | done, `614951f`            |
| 3   | Clean stdout, executable path                                   | done, `614951f`            |
| 4   | Expression interpolation                                        | done, `5f789da`            |
| 5   | Literal types from context                                      | done, `b78231d`            |
| 6   | Struct field defaults or update syntax                          | done (defaults), `b77679a` |
| 7   | `--version`, compatibility promise                              | done, `6832e8d`            |
| 8   | Homebrew install, clear `cc` error                              | done, released as `v0.2.0` |
| 9   | String `+`, `join`                                              | done, `6f2d780`            |
| 10  | `range` loops                                                   | done, `7919b78`            |
| 11  | JSON encoding or builders that can't fail                       | done, `22de039`            |
| 12  | Optional values                                                 | done, `550226c`            |
| 13  | Enum payloads in lists and matches (test)                       | works, tested in `6445e43` |
| 14  | Environment at config time                                      | works today                |
| 15  | Configs split across files                                      | works today                |
| 16  | Runtime errors with location, as JSON                           | done, `3f49221`            |
| 17  | Config as data: unnamed struct literals, list `+`, typed tuples | done, `99f56a8`, `b8e93f9` |
| 18  | Keys as an enum; misspelled variants suggest the closest        | done, `3b35a39`            |
| 19  | Modifiers as a `Mod` enum (library change, `[Super, Shift]`)    | works, `14b65b5` (typos)   |
| 20  | Misspelled fields suggest the closest                           | done, `6e53ad7`            |
| 21  | Top-level `const`; libraries keep private declarations          | done, `16d7649`            |
| 22  | `flat_map`, built-ins as methods, nested loop fixes             | done, `46dbe87`, `77bdba8` |
| 23  | Analyzer: unnamed literals, bare variants, constants            | done, `8d98a96`            |
