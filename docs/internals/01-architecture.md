# Compiler architecture

Xenith has one supported execution path: parse, type-check, generate native
object code, link the runtime, and execute the resulting program.

```text
src/main.xen
    -> native lexer and parser     src/native/syntax.rs
    -> static checker              src/native/check.rs
    -> Cranelift code generation    src/native/codegen.rs
    -> host linker and C runtime   src/native/project.rs, runtime.rs
```

`xenith check` runs through static checking. `xenith build` generates an
executable under `target/host/debug`, and `xenith run` builds as needed before
launching it. Unsupported programs fail during parsing, checking, or code
generation; no alternate evaluator runs them.

## The compiler frontend

The frontend owns the language model used by code generation. It parses modules,
types, expressions, and statements into `native::syntax::Program`. The checker
resolves names, validates types and control flow, specializes generic uses, and
produces a `TypedProgram`. Code generation consumes only checked programs.

`xenith-analyzer` uses the same parser, project loader, and checker as the
compiler. Its syntax-backed source index provides compiler diagnostics,
completion, hover, signature help, semantic tokens, navigation, references,
rename, code actions, document and workspace symbols. Workspace symbol search
indexes `.xen` files under the project root and overlays open buffers. Local
name resolution respects function and brace-delimited scopes. It applies
incremental LSP text edits, checks diagnostics off the async executor, and
discards stale document versions. Parsing and type checking still rerun against
the updated project after edits. The analyzer is not yet backed by a persistent, project-wide semantic database;
cross-file references and rename need stronger symbol identity before they can
be considered safe.

## Native backend

`codegen.rs` lowers checked functions and data layouts through Cranelift. The
compiler writes an object file and invokes the host linker. The runtime source
is embedded in `runtime.rs`. It is compiled with optimisations the first time a
version of the compiler builds something, and kept in the user's cache folder:
`$XENITH_CACHE_DIR`, `$XDG_CACHE_HOME/xenith`, `~/Library/Caches/xenith` on macOS
or `~/.cache/xenith`. Deleting it is safe. Calls crossing the
generated-code/runtime boundary must agree on names, argument layouts, return
layouts, and ownership conventions.

SQLite support links the bundled SQLite implementation. Other operating-system
operations are provided by runtime functions exposed through standard modules.

Work that succeeds shouldn't pay for errors:

- A place that can raise has a constant `XenithErrorSite` in the object, with its
  function and source offset. The runtime finds the line and column only when an
  error is raised.
- Overflow, division and index checks are inline, and raise out of line in a cold
  block that leaves the function or goes to the `catch`.
- Runtime functions can raise unless they are listed in `NEVER_RAISE`. The
  compiler checks for an error after them.
- `for` over `range(...)` counts without making the list, and `items =
  append(items, value)` grows the list in place if nothing else uses it.

### Speed

- A call to a small function is replaced by its body (`lower_inlined`): a `return` jumps
  to the code after the call, and an error to the caller's error exit. `INLINE_WEIGHT`
  and its siblings say what is small. A function that calls itself is inlined into itself
  once.
- Functions are compiled after those they call. Callers don't check for an error after a
  function that can't leave one (`NEVER_FAIL`).
- `checks.rs` goes over each function before Cranelift does. It removes checks that an
  earlier one already made, bounds checks of a loop over `len(items)`, overflow checks of
  numbers that were compared before, and loads that nothing uses. It relies on lists only
  changing length in `append`, which gives the program a new pointer value.
- `compile.rs` turns the functions into machine code on all processor cores, while
  `codegen.rs` lowers the next ones on one thread. The object has them in the same order
  however many threads there are.
- `frames.rs` changes how a compiled function saves registers on AArch64. Cranelift moves
  the stack pointer once for each pair, and those moves wait for each other: `fib` spent
  almost half its time on that. When updating Cranelift, check that its saves still match.
- Counting a reference is done in place (`adjust_reference`). After an error it is a call,
  to keep that code small.
- A loop variable borrows its element from the list if nothing in the loop can replace
  elements (`keeps_elements`), and so do the parameters of an inlined function. The loop
  borrows the list too, if it belongs to a variable that the loop doesn't assign.
- `items = append(items, value)` stores the value in place if nothing else uses the list
  and it has room (`lower_append`). Otherwise `xenith_list_push` does it.
- `[]` is a constant in the object (`empty_list`), so the runtime must never write to a
  list without looking at its header first.
- An assignment that may leave a variable as it is, as `best = longer(user, best)`,
  counts references only on the paths that change it (`lower_replacement`).
- The runtime reuses freed blocks of up to 512 bytes. Build it with `-DXENITH_NO_POOLS` to
  have each one come from `malloc`, as with AddressSanitizer.
- Counts, pools and the current error have no locks. A host may call a library from
  several threads, but only one at a time.

### Ownership

Texts, lists, maps and closures are reference-counted. A `XenithRcHeader` comes right
before each one, also before a text in the source, whose header is all zeros: such a text
is never freed. So the runtime must not give a program a pointer to any other text; it
makes one with `xenith_text`.

- The value of an expression belongs to whoever uses it, except for a name and a part of
  one, which borrow from the variable (`is_owned`). What is kept is retained first
  (`emit_retain_borrowed`).
- An expression that only reads its operands gets them from `lower_operand`. `lower`
  releases them afterwards.
- A function releases its parameters, so the caller gives it references of its own.
- What isn't in a variable yet is held in `IN_FLIGHT`, so that an error releases it too.
- `references` says which lanes of a type hold references. Lists, maps and closures know
  it from an `XenithDescriptor`, a constant in the object.

`tests/native_text_ownership.rs` checks that programs free everything. To find a use after
that, build with a `cc` in `PATH` that adds `-fsanitize=address`, and a new
`XENITH_CACHE_DIR`.

`mut` parameters exist only up to code generation, where `mutation.rs` turns them into
return values. Before that, `shadow.rs` gives variables that hide others their own names.

## Tasks, the network and TLS

`src/native/tasks.c`, `src/native/crypto.c`,
`src/native/compress.c` and `src/native/shared.c` are part of the runtime; `runtime.rs` puts them between its own two halves.

- Each task has a stack of its own, and `xenith_switch_stacks`, in assembly for arm64 and
  x86-64, goes from one to another. Only one runs at a time, on the program's own thread.
  The current error belongs to a task, so a switch saves and restores it.
- Whatever waits calls `xenith_wait_socket`, `xenith_sleep` or `xenith_blocking`. Without
  other tasks these just block. Otherwise the scheduler runs another task, and sleeps in
  `kqueue` or `epoll` when none can go on.
- `xenith_blocking` gives a call that can only block to a helper thread. That call must not
  touch the runtime, which has no locks.
- Host functions may let other tasks run, so they must not keep pointers into something
  that another task could change or free.
- The runtime opens the TLS library with `dlopen` when a program first uses it, so programs
  don't depend on it. `xenith_secure` has the TLS state of a connection by its number.

### async and await

The checker turns each `async function load(id: i64) -> User` into two ordinary ones
(`with_starters`). One has the body. The other has the name, gives a `Task<User>`, and does
this, where the calls with a space in their names are lowered by `lower_task_call`:

```
let task = async new<User>();
async run(task, fn() -> null { async finish(task, body(id)); });
return task;
```

- The parser makes the same of an `async fn`, and a call of `await` of an `await`.
- A task is an `XenithPromise`: a counted block with the state, the error and the result.
  The closure that the task runs holds it too, so it lasts until the task is over.
- `await load(1)` calls the body directly, without a task (`DIRECT_AWAITS`).
- Where an ordinary function is expected, the body takes the place of an `async` function
  (`ORDINARY`). So does it in the interface of a library, whose host waits.
- `await` of a list calls a generated function, as `flat_map` does.
- An error that ends such a task is kept in the promise. Freeing one that nobody waited for
  reports it.

`tests/native_tasks.rs` and `tests/native_async.rs` cover this. AddressSanitizer is told about
every switch.

Most host functions are in the table `check::host_functions`. The C function for `name` is
`xenith_name`; integers are passed as `int64_t`, and it writes the parts of its result to
`out`, also after an error.

## Libraries

A program without `main` that exports functions from its main file builds as a shared
library with these symbols:

| Symbol | Meaning |
| --- | --- |
| `const char xenith_interface[]` | JSON that lists the exported functions, the external ones and the layout of every struct |
| `int64_t xenith_export_NAME(int64_t count, void **arguments, const int64_t *strides, void *result)` | Runs the function `count` times and returns how often it ran without an error |
| `void (*xenith_host)(int64_t function, void **arguments, void *result)` | Set by the program that loads the library, to provide external functions |

A struct's values lie one after another, each at the next multiple of its own size, and
a struct inside another is its values in a row. So where a struct's values are depends on
where it starts: one that follows a `bool` is packed differently from the same struct on
its own. For each field the interface gives its `offset` in the struct and its `lanes`,
the sizes of its values in order, with which a program that loads the library can place
them wherever the field's struct is.

`arguments` points to each argument. After each run, an argument moves on by its stride in
bytes, so one call can go over a whole array. `mut` parameters are written back in place. If
the function panics, `xenith_error_message` and its siblings describe the error until
`xenith_error_clear`.

`xenith_host` gets the position of the function in `externals`. Generic external functions
are listed once for each type they are used with. The host owns the texts, lists and maps
it is given, as arguments of external functions, as results and in `mut` parameters that a
function changed. It frees them with `xenith_release`. A text that the host passes or
returns can be anywhere in memory: the library copies it, and the host keeps its own.
That goes only for the texts in the value itself: one in a list that the host makes has to
come from the library.
`tests/native_library.rs` shows all of this in Rust.

## Project and module loading

`project.rs` locates `xenith.toml`, loads imported source and standard modules,
and prepares the complete program before checking. Standard modules are source
strings in `standard_native_source`; their public functions wrap compiler
runtime primitives.

`names.rs` then resolves each file by itself and puts the files together as one program.
Every declaration of a module gets a name that no other has, such as `size$one~5f3a$`, so
the checker and code generation can go by name alone. Declarations of the main file keep
their plain names, unless something else goes by it. Only declarations of standard modules
that the program uses are kept. `names::display` turns the names in messages back into
those of the source, and adds the module where two would look the same.

Which function `value.name()` calls depends on the type of the value, so the checker
decides that, in `method_of`. The analyzer has its own index and follows the same rule in
`WorkspaceIndex::method`.

## Important constraints

- The compiler's source parser and checker define the language. Do not add a
  feature only to a runtime helper or documentation example.
- Keep frontend diagnostics and the LSP aligned with source spans and types.
- Runtime struct layouts are mirrored by codegen offsets. Change both sides
  together and verify all consumers.
- Generic code is specialized for concrete types before code generation.
