# Xenith

**A blazingly fast, memory-safe, strictly typed programming language.**

Xenith is a general-purpose language that compiles to native code. Its speed
rivals C, C++, Rust and Go, and you never manage memory by hand.

- **Blazingly fast.** In [our benchmarks](#performance) it averages within 4% of C++ and
  Rust, ahead of Go, and 17 times as fast as Python. Programs start in about 1.5 ms.
- **Memory safe.** There are no pointers and nothing to free. Memory is released as
  soon as nothing uses it, without garbage collection pauses.
- **Strictly typed.** Mistakes are found before the program runs. Number types never mix
  silently, and a value that may be missing says so in its type.
- **Small.** A "hello" program is a 169 KB executable that uses 1.4 MB of memory.

```xenith
struct Player {
    name: string,
    score: i32
}

function best(players: list<Player>) -> Player {
    let mut leader = players[0];
    for (player in players) {
        if (player.score > leader.score) leader = player;
    }

    return leader;
}

function main() -> i32 {
    let players = [
        Player { name: "Ama", score: 31 },
        Player { name: "Kofi", score: 47 }
    ];
    let leader = best(players);

    echo("{leader.name} leads with {leader.score}");
    return 0;
}
```

Xenith is the game scripting language of the **Khadi** game engine and the config
language of **[OsXLand](https://github.com/jhayonline/OsXLand)**, a tiling window
manager for macOS.

## Performance

Milliseconds to run the same program in each language. Lower is better.

| | Xenith | C | C++ | Rust | Go | Python |
|---|---:|---:|---:|---:|---:|---:|
| Recursion (`fib(38)`) | 70 | 58 | 61 | 58 | 85 | 2122 |
| Float maths (Mandelbrot) | 101 | 79 | 78 | 91 | 90 | 2464 |
| Lists (prime sieve) | 29 | 23 | 28 | 23 | 24 | 696 |
| Structs in a list | 12 | 8 | 8 | 7 | 33 | 1157 |
| Counting words in a map | 66 | 91 | 44 | 54 | 58 | 186 |
| Many small objects (trees) | **22** | 29 | 37 | 33 | 25 | 322 |
| Building texts | **61** | 197 | 97 | 97 | 98 | 313 |
| **Average, Xenith = 1** | **1.00** | 1.10 | 0.97 | 0.96 | 1.23 | 16.9 |

Bold times are the fastest in their row. On the same average, Swift takes 1.5 times as
long as Xenith, Dart 2.3, LuaJIT 3.1, PHP with its JIT 4.9, PHP 9.0 and Lua 11.9.

Compiling is fast too: a generated program of 4,000 functions builds in about 0.27
seconds.

<details>
<summary>How this was measured</summary>

- Xenith 0.8.1 on an Apple M5, in December 2026. Times are for the whole process, the
  best of up to nine runs. The average is the geometric mean of the seven programs.
- Apple clang 21 with `-O2` for C and C++, Rust 1.100 with `opt-level=3`, Go 1.27,
  Python 3.15, Swift 6.4 with `-O`, Dart 3.14 compiled ahead of time, LuaJIT 2.1,
  PHP 8.5 and Lua 5.5.
- Each program uses the same algorithm, written the usual way for its language. C formats
  its texts with `snprintf`, which makes it slow at words and texts; C tuned by hand
  would be faster.
- Xenith checks list indexes and integer overflow in all of these. C and C++ check
  neither, and Rust release builds and Go don't check overflow.
- These are small programs. Yours will differ, so measure what matters to you.

</details>

## Safety

These are errors with a file and line, never undefined behavior:

| Mistake | When it is caught |
|---|---|
| Wrong type, or mixing two number types, such as `u8` and `i32` | Before the program runs |
| A number written where its type can't hold it, such as `let level: u8 = 256` | Before the program runs |
| `null` where a value is expected | Before the program runs |
| Changing a variable that isn't `mut` | Before the program runs |
| Index outside a list | While it runs |
| Integer overflow in any size, a conversion that doesn't fit, division by zero | While it runs |

Errors while a program runs can be handled with `try` and `catch`. Memory is
reference-counted, so there is no use after free and no double free to make. Code in other languages
that a program calls through `external` functions is outside these guarantees.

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

## Language and libraries

Xenith has functions, structs, enums, pattern matching, closures, generic functions and
structs, lists, maps, tuples and optional values. Conditions must be `bool`, and numeric
types do not mix implicitly. The standard modules include filesystem, environment,
configuration, text, JSON, SQLite, TCP and TLS. Tasks let a server handle many clients at
once, without locks.

See the [tutorial](docs/tutorial/README.md) to learn the language and the
[compiler notes](docs/internals/README.md) for how it works inside: programs are checked,
compiled to native code through Cranelift, and linked with a small C runtime.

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
