# The `xenith` command

| Command | What it does |
|---|---|
| `xenith new <name>` | Create a project folder with `xenith.toml` and `src/main.xen` |
| `xenith check` | Check the project, or a package with only `src/lib.xen`, for errors without building |
| `xenith build` | Build the project's executable |
| `xenith run [args...]` | Build, then run with the arguments |
| `xenith doctor` | Check that this machine can build Xenith programs |
| `xenith --version` | Print the compiler version and newest edition, e.g. `xenith 0.8.1 (edition 2028)` |

`check`, `build` and `run` work in the project that contains the current
folder: the nearest folder above it with a `xenith.toml`.

## Where the executable goes

`xenith build` writes `target/host/debug/<folder>`, named after the project
folder (not the package name), and prints `Built <path>`, or `Fresh <path>` when
nothing changed. The program's own output never mixes with the compiler's: run
the executable directly to get exactly what it prints.

## Exit codes

| Code | Meaning |
|---|---|
| 0 | Success |
| 1 | The program has compile errors |
| 2 | Usage or project error: unknown command or option, no `xenith.toml`, a project for a newer edition |
| 3 | Toolchain or internal failure: no C compiler, a failed link, an I/O error |

`xenith run` exits with these codes when it cannot build; once the program
runs, it exits with the program's own status.

## Machine-readable output

`xenith check` and `xenith build` take `--message-format json` (or
`--message-format=json`). stdout then holds one JSON object per line, ending
with a summary record. Human-readable errors are the default
(`--message-format human`).

A compile error:

```json
{"type":"diagnostic","severity":"error","code":"XEN1001","message":"unknown function `lenght`","file":"/home/me/app/src/main.xen","line":2,"column":22,"end_line":2,"end_column":28,"note":"the compiler cannot find a function with this name","help":"check the function name and import it with `grab { name } from \"module\"` if it lives in another file"}
```

Lines and columns count from 1, columns in characters; `end_line` and
`end_column` are just past the reported text. Any of `line`, `column`,
`end_line`, `end_column`, `note` and `help` may be `null`.

Any other failure is one record with a `kind` of `usage`, `toolchain` or
`internal`:

```json
{"type":"error","kind":"toolchain","message":"no C compiler found: ..."}
```

The summary record comes last, and always:

```json
{"type":"build","success":true,"fresh":false,"executable":"/home/me/app/target/host/debug/app"}
{"type":"build","success":false}
{"type":"check","success":true}
```

## Runtime errors

A built program that stops on an uncaught error prints it to stderr and exits
with status 1. With `XENITH_MESSAGE_FORMAT=json` in its environment, it prints
one JSON object instead, with the fields of a compile diagnostic, plus
`"phase":"runtime"` and the `function` it happened in:

```json
{"type":"diagnostic","phase":"runtime","severity":"error","code":"XEN004","message":"index out of bounds","file":"/home/me/app/src/helper.xen","line":2,"column":17,"end_line":null,"end_column":null,"note":null,"help":"check the collection index or map key before accessing it","function":"pick"}
```

## Dependencies

A project can import library packages declared in its `xenith.toml`:

```toml
[dependencies]
osxland = { path = "~/Library/Application Support/OsXLand/xenith/osxland" }
```

A path may be absolute, start with `~/`, or be relative to that `xenith.toml`.

A dependency with a version, such as `orm = "1.0"`, is a package that
[ace](https://github.com/jhayonline/ace) fetches. It puts the packages of a project in
`.ace/packages`, and the compiler looks for them there, in the project's folder or one above it.
A package from a folder gets the packages of the project that uses it, if they are there, and
else its own. So a program never has two copies of one.

A library package has its own `xenith.toml` and a `src/lib.xen`:
`grab { bind } from "osxland"` imports from `src/lib.xen`, and
`grab { ... } from "osxland/keys"` from `src/keys.xen`. Each package resolves
imports against its own manifest, so libraries can depend on other libraries.
Imports that are not dependencies or `std::` modules are files next to the
importing file. A name that is both a dependency and such a file is an error.

## Editions and compatibility

`xenith.toml` names the language edition a project is written for:

```toml
[package]
name = "app"
edition = "2028"
```

A change that could stop an existing program from compiling ships only behind
a new edition, so a project keeps compiling with every later compiler that
supports its edition. A compiler refuses a project for an edition newer than it
knows, with exit code 2 and a message saying to update `xenith`. Each package is read
by the rules of its own edition, so a project can use a library of another one.

| Edition | Since | Changes |
| --- | --- | --- |
| 2027 | 0.1.0 | The first edition |
| 2028 | 0.5.0 | Statements, `grab` and `const` end with `;`. The conditions of `if` and `while` are in parentheses |

To move a project to a new edition, change `edition` in its `xenith.toml` and run
`xenith check`, which lists every place to update.

## Toolchain

Xenith links programs with the system C compiler, `cc`, against SQLite and
OpenSSL. On macOS that means the Xcode Command Line Tools
(`xcode-select --install`) and Homebrew's OpenSSL (`brew install openssl`, or
set `OPENSSL_DIR`); on Debian or Ubuntu, `build-essential`, `libsqlite3-dev`,
`libssl-dev` and `libcrypt-dev`. `xenith doctor` checks all of it by building
and running a small program, and says how to fix what is missing.
