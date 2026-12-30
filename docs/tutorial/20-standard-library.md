# Standard modules

Import only the names a program uses:

```xenith
grab { Outcome } from "std::outcome";
grab { Value, JsonError, parse, get, at, kind, as_string, as_i64, stringify } from "std::json";
grab { connect, read, write, close } from "std::net";
grab { unix_millis, monotonic_millis, sleep_millis } from "std::time";
grab { integer, byte_array } from "std::random";
grab { hash_password, check_password, sha256 } from "std::crypto";
grab { open, execute, prepare, bind_i64, bind_string, step, column_i64, column_string, finalize, close } from "std::db";
grab { parse as parse_args, has_flag, option } from "std::cli";
grab { read_stdin, write_stdout_line, write_stderr_line } from "std::io";
grab { run as run_process } from "std::process";
grab { join, split, from_bytes } from "std::text";
grab { from_list, slice } from "std::bytes";
grab { gzip, gunzip } from "std::compress";
grab { spawn, wait_all } from "std::task";
grab { get, replace, publish } from "std::shared";
grab { server, secure } from "std::tls";
```

Modules are checked and compiled as part of the project. Their exports are
listed in `src/native/project.rs`; the operating-system and database primitives
are implemented in the generated native runtime.

## Error handling conventions

`std::json.parse`, `get`, `at`, `set`, `remove`, `append`, `set_at`,
`remove_at`, `length`, `keys`, `kind`, `is_null`, `stringify`, `format`,
`object`, `f64_value`, scalar decoders, and `validate` return an `Outcome`.
Match `Pass(value)` for success and `Fail(error)` for invalid JSON, missing
keys, invalid array access, or invalid conversions; `JsonError` provides a
stable code, message, and help text. Other standard-library calls are still
being migrated to `Outcome`; their current error behavior is documented with
each module.
Tuples remain appropriate for ordinary multi-part data such as `(value, found)`
or `(status, stdout, stderr)`.

```xenith
let parsed = parse(input);
match (parsed) {
    Pass(value) => echo("JSON is valid")
    Fail(error) => echo("{error.code}: {error.message} — {error.help}")
}
```

## Structs and JSON

`serialize` writes a value as JSON, and `deserialize` makes one from JSON. The type that you
write says what it makes. Neither needs an import:

```xenith
let user: User = deserialize(text);
let text = serialize(user);
```

A whole program:

```xenith
struct User {
    name: string,
    age: i32,
    email: Option<string>,
    tags: list<string> = []
}

function main() -> i32 {
    let text = "{{\"name\": \"Ama\", \"age\": 30}}";
    let user: User = deserialize(text);

    echo(user.name);
    echo(serialize(user));
    return 0;
}
```

- The type can also come from a result, a parameter or a field, as in
  `return deserialize(text);`. Where nothing says it, write `deserialize<User>(text)`.
- A field with a default, or of type `Option`, may be missing. Any other has to be there.
- Fields that the struct doesn't have are ignored.
- Nothing is converted: `"30"` and `30.5` aren't an `i32`, and neither is a number that
  doesn't fit in one.
- What doesn't fit raises an error with the code `XEN-JSON` that says where it is, such as
  `users[1].name: expected a string, found a number` or `age is missing`. Catch it with
  `try` if the text comes from somewhere else.
- A document can be nested 128 deep.

## Data and storage

- **`std::json`** `encode(value)` turns any value into a JSON string: a struct
  becomes an object keyed by field name, leaving out `None` fields; lists and
  tuples become arrays; `map<string, V>` becomes an object; `Some(x)` encodes
  `x` and `None` is `null`. An enum variant without a value is its name as a
  string, and one with a value is `{"Name": value}`. Bytes, functions, maps
  with non-string keys and variants with several values have no JSON form.
  `serialize(value)` is the same without the import, and
  [`deserialize(text)`](#structs-and-json) goes the other way. Beyond encoding,
  `std::json` validates JSON, pretty-prints arbitrary JSON with `format`,
  returns a quoted JSON string from `escape`, decodes objects, and converts
  string, integer, floating-point, and boolean scalar values. `parse`, `get`,
  `at`, `set`, `remove`, `append`, `set_at`, `remove_at`, `length`, `keys`,
  `kind`, `is_null`, `stringify`, `format`, `object`, `f64_value`, scalar decoders, and `validate` return
  `Outcome` values; on success, `Value` is an immutable view. `get` and `at`
  traverse object fields and array elements recursively. Create objects and
  arrays with `create_object` and `create_array`; update them with `set`, object
  `remove`, `append`, `set_at`, and array `remove_at`. `length` counts object
  fields or array elements, and `keys` returns an array `Value` that can be traversed
  with `at`. Create scalar values with `string_value`, `integer`,
  `f64_value`, `boolean_value`, and `null_value`. Use `kind`, `is_null`,
  `as_string`, `as_i64`, `as_f64`, and `as_boolean` to inspect and read
  values. `stringify` and `format` produce formatted JSON, and `object` decodes
  a JSON object into a string map. Successful mutations return new immutable
  values, leaving the original intact. `_or_panic` names are temporary
  compatibility wrappers for existing programs.
  Parsing and traversal validate nested containers iteratively, without a fixed
  nesting-depth limit. `Value` remains an immutable source-text view, so each
  traversal scans the source text; this keeps the representation simple and
  avoids allocating a second tree for small CLI and data programs.
- **`std::db`** works with SQLite connections, SQL execution, transactions,
  table queries, and typed row helpers. `prepare` creates a reusable SQLite
  statement; bind values by 1-based parameter index with `bind_i64`,
  `bind_f64`, `bind_string`, `bind_bool`, or `bind_null`. `step` returns true
  for a row and false when the statement is done. Read result columns by
  0-based index with `column_i64`, `column_f64`, `column_string`, and
  `column_is_null`, and their number and names with `column_count` and
  `column_name`. `row` gives all columns at once, as a `list<Option<string>>`
  in which `NULL` is `None`. Use `reset` to reuse a statement and `finalize`
  when done.
  Create schemas with SQL. Database failures, including SQL execution and
  transaction failures, raise catchable errors. Bind user-provided values
  instead of interpolating them into SQL.
- **`std::config`** reads application configuration.

## Operating system and network

- **`std::fs`** reads, writes, and manages files and directories. Fallible
  operations return `Outcome<T, FsError>`; `exists`, `is_file`, and `is_dir`
  remain boolean checks. `FsError` carries a diagnostic code, message, and help
  text. Match `Outcome::Pass(value)` or `Outcome::Fail(error)` to handle a
  result explicitly. `read_bytes`, `write_bytes` and `append_bytes` are for files that aren't
  text, and `read_part(path, start, length)` reads a piece of a large one. `modified(path)` tells when a file last changed, in milliseconds since 1970.
  `rename(path, new_path)` moves a file or directory in one step: others see either the old
  or the new one, and never half of it. It replaces a file, but not a directory with files.
- **`std::env`** reads process arguments and environment variables. `get`
  returns `(value, found)` because an unset variable is a normal lookup result;
  `cwd` returns `Outcome<string, EnvError>` when the working directory cannot
  be read.
- **`std::cli`** parses `std::env.args()` into positional arguments, valued
  options, and flags. It accepts `--key=value`, `--key value`, short options,
  grouped short flags, and `--` to end option parsing. `parse` returns the
  tuple `(positionals, options, flags)` and raises on malformed arguments.
  Repeated options use the last value; short option names are one-character
  keys such as `"n"`. Use `--key=value` when a value begins with `-`.
- **`std::io`** reads all standard input and writes to standard output or
  standard error. Fallible operations return `Outcome<T, IoError>`.
- **`std::process`** runs a program directly with an argument list (without a
  shell), captures stdout and stderr, and reports its exit status. `run` returns
  `Outcome<ProcessOutput, ProcessError>`; a nonzero child exit status is a
  normal result in `ProcessOutput.status`. `become(program, arguments)` puts the program in
  the place of this one, with the same terminal. Nothing after it runs, so it only gives a
  value, a `ProcessError`, if the program can't be started.
- **`std::net`** provides raw TCP listeners and connections, byte reads and
  writes, timeouts, and local and peer addresses. Fallible operations raise
  catchable errors; successful writes and timeout changes return `null`. It
  does not implement application protocols. To serve many connections at once,
  `poller()` makes a set of sockets to wait on, `watch` and `unwatch` put one
  in and take it out, and `ready(poller, maximum, timeout_ms)` waits and gives
  back those that can be read: a listener with a client to `accept`, or a
  connection with bytes to `read`, where a read of no bytes means the client
  has closed. A negative timeout waits without end, and a closed socket leaves
  the poller by itself. Most servers are simpler with a task for each
  connection.
- **`std::tls`** makes connections of `std::net` secure, which is what HTTPS
  is. See [Secure connections](#secure-connections).
- **`std::task`** runs several things at a time. See [Tasks](#tasks).
- **`std::time`** provides Unix seconds and milliseconds, monotonic elapsed
  milliseconds, and millisecond sleep. Use monotonic time for measuring
  durations; Unix time can change when the system clock is adjusted. It also has
  `DateTime`. See [Money, dates and identifiers](#money-dates-and-identifiers).
- **`std::decimal`** and **`std::uuid`** provide `Decimal` and `Uuid`. See
  [Money, dates and identifiers](#money-dates-and-identifiers).
- **`std::regex`** finds what fits a pattern. See [Patterns](#patterns).
- **`std::types`** says what a type is made of. See [Types](#types).
- **`std::random`** provides uniformly distributed inclusive integer ranges
  and random bytes from the operating system's random source. Integer bounds
  must be ordered, and byte requests are limited to 64 MiB. Failures are
  catchable runtime errors.

## Built-ins

The compiler also provides a small set of global built-ins, including `echo`,
`len`, `append`, `contains`, `range`, `map`, `filter` and `flat_map`. Their
accepted argument types are checked by the compiler.
`range(start, end)` takes two `i32` or two `i64` values and returns the list of
integers from `start` up to, not including, `end`.
`flat_map(items, callback)` calls `callback` on each item and joins the lists
it returns, in order. Any built-in can be called as a method on a value, so
`range(1, 4).flat_map(f)` is `flat_map(range(1, 4), f)`.

## Patterns

**`std::regex`** has `Regex`, a regular expression. Write its pattern in `raw("...")`, where a
backslash needs no second one:

```xenith
grab { Regex } from "std::regex";

let code = Regex::new(raw("^[A-Z]{3}-\d+$"));
if (code.matches("ABC-42")) echo("a product code");

let date = Regex::new(raw("(?<year>\d{4})-(?<month>\d\d)"));
for (found in date.find_all("from 2026-12 to 2027-03")) echo("{found.text} at {found.start}");

echo(date.replace("due 2026-12", "$month/$year")); # due 12/2026
```

| Function | Result |
|---|---|
| `Regex::new(pattern)` | for a pattern you wrote yourself; a wrong one raises an error |
| `Regex::from_text(pattern)` | an `Outcome`, for a pattern from outside; its error says what is wrong and where |
| `regex.matches(text)` | whether it matches anywhere; use `^` and `$` for the whole text |
| `regex.find(text)` | the first `Match`, or `None` |
| `regex.find_all(text)` | the list of all matches |
| `regex.replace(text, with)` | the text with every match replaced; `$1`, `$name` and `${name}` are its groups, and `$$` is a `$` |
| `regex.replace_with(text, make)` | the same, with what `make(match)` returns |
| `regex.split(text)` | the parts between the matches |

A `Match` has `text`, `start` and `end`. `found.group(1)` and `found.named("year")` give the
text of a group, or `None` if that group wasn't part of the match.

Patterns look like those of other languages: `.`, `[a-z]`, `[^a-z]`, `\d`, `\w`, `\s`, `\b`, `^`,
`$`, `|`, `(...)`, `(?:...)`, `*`, `+`, `?`, `{2,5}`, and `*?` for as few as possible. `(?i)` at the
start ignores the case of the letters A to Z, `(?m)` lets `^` and `$` match at each line, and
`(?s)` lets `.` match a line break. `\d`, `\w`, `\s` and `\b` only know ASCII. For a `"` write
`\x22`.

The time a pattern takes grows evenly with the text, so no text can make one hang. That is why
a pattern can't look ahead or behind, or refer back to a group. Patterns are prepared once and
kept, so it is fine to call `Regex::new` where you need it.

## Money, dates and identifiers

Each of these is an ordinary struct. `from_text` reads one from a text and gives `None` if it
isn't one, `"{value}"` writes it, and in JSON it is a text.

**`std::decimal`** has `Decimal`, a number that is exact, which an `f64` isn't. Use it for
money. It holds about 18 digits, and at most 18 of them after the point.

```xenith
grab { Decimal } from "std::decimal";

let price = Decimal::of("12.50");
let total = price * Decimal::whole(3) + Decimal::of("0.99");

echo("{total} {total.fixed(2)}"); # 38.49 38.49
if (total > price) echo("more than one");
```

| Function | Result |
|---|---|
| `Decimal::of(text)` | the number in a text you wrote yourself; anything else raises an error |
| `Decimal::from_text(text)` | the number, or `None`, for text from outside |
| `Decimal::whole(number)` | a whole number as a decimal |
| `+`, `-`, `*`, `/` and comparisons | exact, except that `/` rounds the last digit it can hold |
| `number.round(places)` | rounded; half goes away from zero, so `0.125` becomes `0.13` |
| `number.fixed(places)` | a text with exactly that many places, such as `12.50` |
| `number.to_f64()` | the nearest `f64` |

A decimal has no zeros at the end, so `12.50` and `12.5` are the same value, written `12.5`.
A result that doesn't fit raises an error.

**`std::uuid`** has `Uuid`: `Uuid::new()` makes a random one, and `Uuid::from_text(text)`
reads one.

**`std::time`** has `DateTime`, a moment in UTC:

```xenith
grab { DateTime } from "std::time";

let now = DateTime::now();
let due = now.add_days(30);

echo("{due}"); # 2027-01-27T14:30:00.25Z
if (due > now) echo("{due.seconds_since(now)} seconds left");
```

`DateTime::from_text` reads `2026-12-28T14:30:00+01:00` and shorter forms down to
`2026-12-28`; without a zone it is UTC. `date.parts()` has the `year`, `month`, `day`, `hour`,
`minute`, `second` and `weekday`, from 1 for Monday. `date.unix()` and
`DateTime::from_unix(seconds)` go to and from Unix time.

## Types

**`std::types`** is for packages that work with any struct, such as one that stores them in a
database. The answers are put in when the program is compiled.

| Function | Result |
|---|---|
| `fields_of<User>()` | a `FieldInfo` for each field, in order |
| `name_of<User>()` | the name, `"User"` |
| `id_of<User>()` | a text that no other type has, even one with the same name |

`Fields<T, V>` holds a `V` for some fields of `T`, so that a package can take rules, labels or
widths for them. Whoever calls it writes the names of the fields without quotes, and the
compiler finds one that isn't there. `values` is the map with them:

```xenith
grab { Fields } from "std::types";

function show_widths<T>(value: T, widths: Fields<T, i32>) -> null {
    for (field, width in widths.values) echo("{field}: {width}");
}

user.show_widths({
    name: 20,
    email: 40
});
```

A `FieldInfo` has the `name` of the field, the type it `holds`, the `aliases` it is declared
with, whether it is `constant`, and the `default` as JSON if that is a text, a number or a bool.
Each alias has a `name` and its `arguments`, as `id_of` gives them. A field that is a
`PrimaryKey<BelongsTo<User>>` has two aliases, with the outer one first.

## Text

**`std::text`** works with strings:

| Function | Result |
|---|---|
| `join(parts, separator)` | the strings in `parts` with `separator` between them |
| `split(text, separator)` | the parts of `text` between the separators |
| `index_of(text, part)` | `Some(position)` of the first `part`, or `None` |
| `index_of_from(text, part, start)` | the same, looking from `start` on |
| `slice(text, start, end)` | the text from `start` up to, not including, `end` |
| `trim(text)` | `text` without white space around it |
| `starts_with(text, part)`, `ends_with(text, part)` | whether it does |
| `lower(text)`, `upper(text)` | with the letters `A` to `Z` changed; others stay |
| `replace(text, from, to)` | with every `from` replaced |
| `parse_i64(text)`, `parse_f64(text)` | `Some(number)`, or `None` if it isn't one |
| `chars(text)` | the characters of `text`, a `list<char>` |
| `from_chars(letters)` | the text of a `list<char>` |
| `from_bytes(data)` | an `Outcome` with the text, if `data` is valid UTF-8 |

Positions count bytes, as `len` does. To count or walk characters, use `chars`. `contains(text, part)` needs no import.

## Bytes

`bytes(text)` gives the bytes of a text, also of one with values in it: `bytes("hello {name}")`.
`+` joins two `bytes`.

**`std::bytes`** has `from_list(numbers)`, `slice(data, start, end)`,
`index_of(data, part)` and `index_of_from(data, part, start)`. `to_base64(data)` writes bytes
as text, and `from_base64(text)` gives `Some(data)`, or `None` if the text isn't base64.
`to_base64url` and `from_base64url` do the same with the letters that fit in an address or a
cookie, and without `=` at the end.

`join(parts)` makes one of a list of `bytes`. When there are many, that is much faster than
adding them with `+` one after another. `xor(data, key)` combines each byte with one of `key`,
from the start again when the key ends. That hides data, and doesn't protect it.

Protocols and file formats have numbers in them. `to_be_bytes(value, size)` writes an `i64` as 1
to 8 bytes with the largest part first, and `to_le_bytes` with the smallest first.
`from_be_bytes(data, start, size)` and `from_le_bytes` read one, without a sign unless it has all
8 bytes. For floats there are `f64_to_be_bytes(value)`, `f64_from_be_bytes(data, start, size)`
and the same two with `le`.

```xenith
grab { from_bytes } from "std::text";

function main() -> i32 {
    let name = "Ama";
    let greeting = "Hello, {name}";
    let data = bytes(greeting) + bytes("!");

    match from_bytes(data) {
        Pass(text) => echo("{len(data)} bytes: {text}")
        Fail(error) => echo("{error.message}")
    }
    return 0;
}
```

## Compression

**`std::compress`** has `gzip(data)`, and `gunzip(data, limit)` for the way back. Both give an
`Outcome`. A small file can become a huge one, so `limit` is the most bytes that the result may
have. They use zlib, which macOS and nearly every Linux system have, and other tasks run while
they work on large data.

## Passwords and signatures

**`std::crypto`** needs no library on the system.

```xenith
grab { hash_password, check_password } from "std::crypto";

function main() -> i32 {
    let stored = hash_password("correct horse battery staple");
    let fits = check_password("correct horse battery staple", stored);

    echo("{fits}");
    return 0;
}
```

- `hash_password(password)` gives a text to keep in place of the password. It uses scrypt with
  a random salt, and takes about a tenth of a second and 32 MB on purpose, so that guessing is
  slow. Other tasks run in the meantime.
- `check_password(password, stored)` tells whether it is the right one. If `stored` isn't such
  a text, that takes as long and gives `false`. So use `""` for an account that doesn't
  exist, and the time doesn't tell anyone that it doesn't.
- `sha256(data)` and `hmac_sha256(key, data)` give 32 bytes. HMAC signs data: only someone with
  the key can make or check the signature.
- `sha1(data)` and `md5(data)` are only for old protocols that ask for them, such as WebSocket and
  the logins of old databases. They aren't safe.
- `same(left, right)` compares bytes, and takes equally long wherever they differ. Use it for
  signatures and tokens.

Don't use `sha256` for passwords: it is fast, and so is guessing.

## Tasks

A task is a function that runs beside the rest of the program. An
[`async function`](README.md#doing-things-at-the-same-time) is the usual way to have one, and
`await` gives its result. `std::task` has what is below that. `spawn(work)` starts a task and
gives its number. When a task has to wait, for a connection, a timer, a database or another
program, the others run in the meantime:

```xenith
grab { spawn, wait_all } from "std::task";
grab { sleep_millis } from "std::time";

function main() -> i32 {
    for (name in ["slow", "quick"]) {
        spawn(fn() -> null {
            sleep_millis(name == "slow" ? 200i64 : 10i64);
            echo("{name}");
        });
    }

    wait_all();
    return 0;
}
```

This prints `quick` and then `slow`, after 200 milliseconds.

- `wait(task)` waits until one task is over, and `wait_all()` until all are, also those of
  `async` functions. The program
  ends when `main` returns, also if tasks are left.
- Only one task runs at any moment, and it changes only where one waits, so tasks need no
  locks. A long calculation holds up the others; `pause()` in it lets them have a turn.
- `try` and `catch` work in each task by itself. An error that a task from `spawn` doesn't
  catch ends the program, as in `main`.
- Each task has a stack of 1 MB, so very deep recursion belongs in `main`.
- Tasks may share a database connection. Its queries then run one after another, and so do
  transactions: give each task that needs `begin` a connection of its own.
- Reading and writing files, and reading standard input, hold up the others.

To use every processor, `workers(count)` turns the program into `count` processes and gives
each its number, from 1. Call it after `bind`, so that all of them accept connections from
the same listener, and before starting tasks or opening a database:

```xenith
let listener = bind("0.0.0.0:8080", 1024i64);
let number = workers(processors());
```

`wait_for_stop()` waits until someone asks the program to stop, with Ctrl-C or as a system does
when it shuts down. Without it, the program ends at once. With it, there is time to finish:

```xenith
function main() -> i32 {
    spawn(work);
    wait_for_stop();

    save_everything();
    return 0;
}
```

The program goes on until `main` returns. A second signal, more than half a second later, ends it
at once. With `workers`, each of them gets the signal.

Workers have no variables in common. One that fails is started again, and stopping the first
process stops them all.

## What workers share

**`std::shared`** is for numbers and messages that all processes of `workers` see. Without
workers it does the same in one process, so a program needs no second way.

A number has a name. `get(name)` gives it, or 0 if there is none. `replace(name, expected,
value, keep_ms)` changes it only if it is still `expected`, tells whether it was, and forgets it
after `keep_ms`. If it wasn't, another worker was faster, so look again:

```xenith
function count(name: string) -> i64 {
    while (true) {
        let before = get(name);
        if (replace(name, before, before + 1, 60000i64)) return before + 1;
    }

    return 0i64;
}
```

There is room for about 260,000 numbers. When it is full, one that would soon be forgotten
makes room, so this is for counting and not for keeping. A worker that is started again finds
the numbers as they were, and all are gone when the program ends.

Messages go through channels. `publish(channel, data)` sends `bytes` to every worker, also to
the one that sends, and all of them see the messages in the same order:

```xenith
let mut at = position();

while (true) {
    let message = next("news", at);
    at = message[1];
    handle(message[0]);
}
```

- `position()` is where the next message will be. `next(channel, position)` waits for a message
  from there on, and gives it with the position after it. Other tasks run in the meantime.
- A message can have 4 MB, and the last 16 MB are kept. A worker that falls behind further gets
  an error, and can go on from a new `position()`.
- `serial()` counts its own calls: 1, 2, 3. Workers that make the same calls in the same order
  get the same numbers, which is good for names.

## Secure connections

`std::tls` uses the system's TLS library: OpenSSL 3, or LibreSSL, which macOS has. Versions
of TLS before 1.2 are refused. The functions give an `Outcome`.

- `server(certificate, key)` reads a certificate chain and its private key from two PEM
  files. Do this once, when the program starts.
- `secure(server, connection)` makes an accepted connection secure. After that, `read`,
  `write`, `timeout` and `close` of `std::net` work on it as before.
- `connect(address, host)` connects to a server and checks that its certificate is for
  `host` and trusted by the system. `connect_trusting(address, host, certificates)` trusts
  the certificates in a file instead, as for one that you made yourself.
- `upgrade(connection, host)` makes a connection secure that is open already, for protocols that
  start without TLS, and `upgrade_trusting(connection, host, certificates)` trusts a file.
  `upgrade_unchecked(connection, host)` doesn't check who is there: nobody can listen, but it may
  be someone else who answers.

Set a `timeout` on a connection before `secure`, so that a client that says nothing doesn't
stay forever. Use tasks with TLS, not a poller: TLS may hold bytes already that a poller
doesn't know about. [`examples/http_hello`](../../examples/http_hello) serves HTTP and HTTPS.
