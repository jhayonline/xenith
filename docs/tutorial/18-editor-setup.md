# Editor setup

The `xenith-analyzer` binary speaks the Language Server Protocol and uses
Xenith's parser, project loader, and type checker. It provides completion,
hover, signature help, semantic tokens, go to definition, references, rename,
code actions, document symbols, workspace symbol search, and compiler
diagnostics with error codes, explanations, typo suggestions, and quick fixes.
Completion and hover follow the type a place expects: inside `{ }` written
without a struct name they offer that struct's fields, and where an enum is
expected they list its variants first, so bare variants such as `Left` resolve
to their enum. Top-level constants complete and resolve across modules, also
inside string interpolations. These keep working while a file is half typed.

Completion also knows what a file has not imported yet. A name from the standard
library, a dependency or another file of the package is offered with its module beside
it, and choosing it writes the `grab` as well: a new line, or one more name in the
`grab` of that module when there is one. Inside a `grab` statement, the braces offer the
names of the module and the quotes offer the modules, those that have the listed names
first. With no module written yet, choosing a name writes the rest of the statement:

```xenith
grab { Rou| }                  # choose Router
grab { Router } from "web";    # and the statement is finished
```

Install it with `cargo install --path .` and configure your editor to launch
`xenith-analyzer` over stdio for `.xen` files.

The repository includes filetype detection, syntax highlighting, indentation,
and LSP configuration for Neovim in `editors/nvim`. The plugin starts the analyzer
that `cargo build --release` made in the same checkout, or the installed one if there
is none. Workspace symbols include
unopened `.xen` files. Local navigation and rename respect lexical scopes;
project-wide reference and rename identity is still being developed.
