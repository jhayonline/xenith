# Xenith

Xenith is a strictly typed, compiled language. Programs are checked, compiled
to native code through Cranelift, and linked against a small generated C
runtime.

It is the gameplay language of **Khadi**, a 3D game engine, and the config
language of **[OsXLand](https://github.com/jhayonline/OsXLand)**, a tiling
window manager for macOS. It also builds command line tools and programs that
work with data.

## Install

```sh
brew install jhayonline/xenith/xenith
xenith doctor
```

`xenith doctor` checks that the machine can build programs. To build from
source, run `cargo install --path .` in this repository.

## Quick start

```sh
xenith new hello
cd hello
xenith run
```

`xenith check` reports mistakes without building, and `xenith build` makes the
executable without running it.

Projects use `xenith.toml` and `src/main.xen`. A program returns its process
status from `main`:

```xenith
function main() -> i32 {
    echo("Hello, Xenith");
    return 0;
}
```

## Games in Khadi

Khadi is a 3D game engine with a Rust core and a wgpu renderer. Games are
written only in Xenith, so making one never needs a Rust toolchain.
Components are plain structs and systems are functions that receive the
components they change as `mut` parameters. Saving a file reloads the code
while the game keeps running, and its world keeps its state.

```xenith
# Flies the camera through a yard of shipping containers.
export function fly(mut place: Transform3D, camera: Camera3D, frame: Frame) -> null {
    if (key_down(Left)) place.yaw += TURN * frame.delta;
    if (key_down(Right)) place.yaw -= TURN * frame.delta;

    let speed = key_down(Space) ? SPEED * 4.0 : SPEED;

    if (key_down(W)) {
        place.x -= sin(place.yaw) * speed * frame.delta;
        place.z -= cos(place.yaw) * speed * frame.delta;
    }
}
```

Khadi is in early development and not public yet.

## Configuring OsXLand

[OsXLand](https://github.com/jhayonline/OsXLand) is configured with a small
Xenith project in `~/.config/osxland`. The compiler checks the config before
OsXLand uses it, so a typo in a field or a key name is an error with its file
and line, not a setting that silently does nothing. OsXLand reloads the config
when it's saved.

```xenith
grab { Config, Bind, emit } from "osxland";

function main() -> i32 {
    return emit(Config {
        general: {
            gaps_in: 8,
            gaps_out: 8
        },
        binds: [
            { mods: [Super], key: Return, action: App("Terminal") },
            { mods: [Super], key: H, action: MoveFocus(Left) }
        ]
    });
}
```

See [OsXLand's config guide](https://github.com/jhayonline/OsXLand/blob/main/docs/config.md).

## Language and libraries

The compiler supports typed functions, structs, enums, pattern matching,
closures, generic functions and structs, lists, maps, and tuples. Conditions
must be `bool`; numeric types do not mix implicitly. The standard modules
include filesystem, environment, configuration, JSON, SQLite, and raw TCP
support.

See the [tutorial](docs/tutorial/README.md) for the current language subset and
the [compiler notes](docs/internals/README.md) for implementation details.

## Command line

`xenith --version` prints the compiler version and edition. `check` and `build` accept
`--message-format json` for tools, and exit codes separate program errors from
toolchain failures. Projects can depend on library packages through
`[dependencies]` in `xenith.toml`. See [the `xenith` command](docs/cli.md).

## Tools

`xenith-analyzer` provides compiler diagnostics with Xenith error codes and
suggestions, completion, hover, signature help, semantic tokens, navigation,
code actions, document symbols, and workspace symbol search over LSP. The
initial editor setup targets Neovim; the server uses the standard protocol and
can be connected to other LSP clients later. See the
[Editor setup](docs/tutorial/18-editor-setup.md).

## Current status

Xenith is under active development. The tutorial describes the language and
standard library, while the compiler notes describe the implementation.
