# Getting started

Install Xenith with Homebrew, and check that the machine can build programs:

```sh
brew install jhayonline/xenith/xenith
xenith doctor
```

To build it from source instead, run `cargo install --path .` in the repository.

Create a project and compile it:

```sh
xenith new hello
cd hello
xenith check
xenith build
xenith run
```

`src/main.xen` is the entry point. The program's `main() -> i32` return value
becomes its process exit code. Xenith always checks and compiles the program;
it has no interpreter or REPL execution mode.

```xenith
function main() -> i32 {
    echo("Hello, world");
    return 0;
}
```

`xenith check` reports syntax and type errors without building an executable.
`xenith build` writes the native executable under `target/host/debug`, and
`xenith run` builds as needed and executes it.
Pass program arguments after `--`, for example `xenith run -- input.json output.json`.

For language syntax, continue to [the guide](README.md).
