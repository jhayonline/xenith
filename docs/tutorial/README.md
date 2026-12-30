# Xenith Guide

Xenith is a blazingly fast, memory-safe, strictly typed, general-purpose
language. `xenith check` reports errors before code generation; `xenith build`
creates a native executable.

## A small program

```xenith
function main() -> i32 {
    let count: i32 = 20 + 22;
    echo("answer: {count}");
    return 0;
}
```

Save this as `src/main.xen` in a project created with `xenith new`, then run
`xenith check` and `xenith run`.

## Core syntax

Every statement ends with `;`, and so do `grab`, `const` and `external function`.
Anything that ends with a block, such as `if`, `for`, `function` or `struct`, doesn't
need one. Projects of edition 2027 may leave it out; see
[editions](../cli.md#editions-and-compatibility).

Variables can infer their type, and `let mut` declares a reassignable binding:

```xenith
let label: string = "items";
let mut count = 0;
count = count + 1;
count += 1;
```

`+=`, `-=`, `*=` and `/=` also work on fields and elements. The variable that holds
them must be `mut`:

```xenith
let mut player = Player { name: "Ama", position: Point { x: 0.0, y: 0.0 } };
player.position.x += 1.5;
scores[0] -= 10;
```

A function can change a variable of its caller through a `mut` parameter. It works on a
copy, which replaces the caller's value when the function returns. If it panics, nothing
changes. Such a call needs a statement of its own, so that changes are easy to spot. A
function that returns nothing says `-> null`, and needs no `return` at its end:

```xenith
function move(mut player: Player, seconds: f64) -> null {
    player.position.x += player.speed * seconds;
}

move(player, 0.5);
player.move(0.5);
```

Types are explicit where inference is not enough. `bool`, `string`, `bytes`, `char` and
each of the number types are distinct.

A number has a fixed size, which is part of its type:

| Type | Values |
|---|---|
| `i8`, `i16`, `i32`, `i64`, `i128` | whole numbers, from `-128` to `127` for an `i8`, and on up |
| `u8`, `u16`, `u32`, `u64`, `u128` | whole numbers from `0`, to `255` for a `u8`, and on up |
| `f32` | numbers with a fraction, of about 7 digits (single precision) |
| `f64` | numbers with a fraction, of about 16 digits (double precision) |

A whole number written plainly is an `i32`, and one with a point is an `f64`. In a place
that has another number type, it is of that type: beside a value of it, in a field or an
argument of it, or where one is returned or assigned. It has to be a value of the type,
which is found before the program runs. Write the type after a number to fix it: `255u8`,
`5i64`, `0xffu8`, `1.5f32`.

```xenith
let red: u8 = 255;
let ratio: f32 = 0.5;
let mut total: i64 = 0;
for (let mut i: i64 = 1; i < 10; i = i + 1) {
    total = total + i;
}

let wrong: u8 = 256;    # an error: `256` does not fit in `u8`
```

Two types never mix, so `red + total` is an error. Write the conversion: the name of a
number type turns any number into one of that type, as in `i64(red) + total`. A
conversion to a whole number drops the fraction. If the value is not one of the new type,
the program stops with an integer overflow, which `try` can catch, and so does arithmetic
whose result its type can't hold. Nothing ever wraps around or is cut off silently.

```xenith
let wide = i64(red);        # 255
let small = u8(total);      # stops the program unless total is 0 to 255
let whole = i32(2.9);       # 2
let half = f64(red) / 2.0;  # 127.5
```

A `char` is one Unicode character, in single quotes: `'a'`, `'é'`, `'🔥'`. It has the
escapes of a string, `'\''` and `'\u{1F525}'`. `u32(letter)` is the number of the
character and `char(number)` the character of a number, if it is one. Chars compare with
`==` and `<`, and `"{letter}"` writes one. `chars(text)` and `from_chars(letters)` of
`std::text` go between a string and its characters.

```xenith
let letter = 'a';
let next = char(u32(letter) + 1);    # 'b'
```

Conditions require `bool`. Those of `if` and `while` are always in parentheses:

```xenith
if (count > 0) {
    echo("{label}: {count}");
} else {
    echo("empty");
}
```

A body of one statement doesn't need braces. It still ends with `;`, and an `else`
belongs to the nearest `if`. A `let` needs braces, since it would be gone at once:

```xenith
if (value < 0.0) return -value;

for (brick in bricks) despawn(brick.entity);

while (lives < 3) lives += 1;
```

`condition ? then : otherwise` gives one of two values, and works out only the one it
gives. Both have the same type, which the place it's used in may set, so bare variants
and `Some(…)` work too. It nests from the right:

```xenith
let size = count > 2 ? "big" : "small";
let key: Key = held ? Shift : Ctrl;
let grade = score >= 90 ? "A" : score >= 80 ? "B" : "C";
```

Strings support `\"`, `\\`, `\n`, `\r`, and `\t` escapes. `{...}` inside a
string interpolates an expression, such as `{name}`, `{bind.key}`, `{i + 1}` or
`{len(items)}`, whose value is a `string`, a `char`, a number or a `bool`.
Write `{{` and `}}` for literal braces inside a string. A string literal cannot
appear inside the braces. `+` joins two strings, or two lists of the same
type into a new list, leaving both unchanged:

```xenith
let combo: string = mods + "+" + key;
let binds: list<Bind> = movement() + workspaces();
```

In `raw("...")` every character stands for itself, so a backslash or a brace needs
nothing before it. Use it for patterns and paths. It ends at the next `"`:

```xenith
let code = raw("^[A-Z]{3}-\d+$");
```

`range(start, end)` is the list of integers from `start` up to, not including,
`end`, which makes counting loops short:

```xenith
for (i in range(1, 10)) {
    total = total + i;
}
```

Functions, records, and enums use declarations:

```xenith
struct Point {
    x: i32,
    y: i32
}

enum State { Ready, Failed(i32) }

function magnitude_squared(point: Point) -> i32 {
    return point.x * point.x + point.y * point.y;
}
```

A struct field can declare a default, and a struct literal may then leave the
field out. `Name {}` uses every default. A default must be a constant: a
literal, an enum variant, or a list, map or struct of constants.

```xenith
struct General {
    gaps_in: i32 = 8,
    gaps_out: i32 = 8,
    focus_follows_mouse: bool = true
}

let general: General = General { gaps_in: 4 };
```

End a literal with `..Default::default()` to show the reader that the other fields have
their defaults. It changes nothing else: a field without a default still has to be written.

```xenith
let general = General {
    gaps_in: 4,
    ..Default::default()
};
```

Where a struct is expected, such as a field, an argument, a list element or an
annotated `let`, leave its name out and write only the braces. Fields left out
take their defaults, and `{}` takes them all. The parts of a list, tuple or map
literal likewise take the types their place expects, so enum variants need no
prefix there either:

```xenith
enum Direction { Left, Down, Up, Right }
struct Decoration {
    rounding: i32 = 10,
    border: string = "#ffffff"
}
struct Config {
    general: General = {},
    decoration: Decoration = {},
    keys: list<tuple<string, Direction>> = []
}

let config: Config = {
    general:    { gaps_in: 6, gaps_out: 10 },
    decoration: { border: "#00d5ff" },
    keys:       [("H", Left), ("L", Right)],
};
```

Braces are a map wherever a map is expected, and everywhere the context does
not ask for a struct. How a key is written always says what it is:

```xenith
let point: Point = { x: 1, y: 2 };      # without quotes: a field of a struct
let ages = { "Ama": 30, "Kofi": 28 };   # in quotes: a key of a map
let one = { (name): 30 };               # in parentheses: the value of a variable
```

`{ name: 30 }` as a map is an error, so a variable is never used as a key by mistake.

A misspelled field or variant is a compile error that names the closest one:
``unknown field `gaps_ot` of `General`: did you mean `gaps_out`? ``.

`const` gives a value a name at the top of a file. The type is required, and
the value must be a constant: a literal, an enum variant, an earlier constant,
or a list, map or struct of those. `export const` makes it importable like a
function, and a local `let` of the same name hides it inside that function.

```xenith
const TERMINAL: string = "Ghostty";
const SIZES: list<i32> = [4, 8, 16];

function main() -> i32 {
    echo("open -a {TERMINAL}");
    return SIZES[0];
}
```

Generic functions and structs are specialized from concrete uses. Generic
collection helpers can therefore work across element types:

```xenith
function first<T>(items: list<T>) -> T {
    return items[0];
}
```

A struct or enum can have type parameters too, and any type can take their place, also one
of your own. What a function needs to know comes from its arguments:

```xenith
struct Page<T> {
    items: list<T>,
    number: i32 = 1
}

function next<T>(page: Page<T>, items: list<T>) -> Page<T> {
    return Page<T> { items: items, number: page.number + 1 };
}

function main() -> i32 {
    let users: Page<User> = Page<User> { items: [User { name: "Ama" }] };
    let more = users.next([User { name: "Kofi" }]);

    echo("{more.number} {more.items[0].name}");
    return 0;
}
```

A function can belong to a type. It is declared in the same file, with the name of the type
in front, and called the same way:

```xenith
struct Point {
    x: i32,
    y: i32
}

function Point::origin() -> Point {
    return Point { x: 0, y: 0 };
}

let start = Point::origin();
```

If its first parameter is the type itself, it is a method as well: `Point::length(point)` is
also `point.length()`. Some names have a meaning, so that a type of your own works like a
built-in one:

| Function | What it is for |
|---|---|
| `add`, `subtract`, `multiply`, `divide` | `+`, `-`, `*` and `/` between two values of the type |
| `compare`, an `i32` below, at or above 0 | `<`, `<=`, `>`, `>=`, `==` and `!=` |
| `to_text`, a `string` | the value in `"{value}"` |
| `from_text`, an `Option` of the type | with `to_text`, the type is a text in JSON |

```xenith
function Point::add(left: Point, right: Point) -> Point {
    return Point { x: left.x + right.x, y: left.y + right.y };
}

let sum = Point::origin() + Point { x: 1, y: 2 };
```

`User::find()` also calls a generic function `find<T>()`, with `User` as its first type. So
one function works for every type: `User::find()`, `Post::find()`. The name of a field after a
type, as in `User::email`, is a `Field<User, string>`: it says which field is meant and what
it holds, and its `name` is `"email"`. With it a function can take only values that fit:

```xenith
function equals<S, T>(field: Field<S, T>, value: T) -> string {
    return field.name + " = " + serialize(value);
}

User::email.equals("ama@shop.com");
User::email.equals(3); # an error: a `string` is needed
```

`type` gives a type another name. Both names mean the same, so an `Id` is used as the number
that it is:

```xenith
type Id = i64;
type Pairs<T> = list<tuple<T, T>>;
```

With `const`, a field of the type is the same in every value. Its value stands in the struct,
nothing can change it, and JSON doesn't have it:

```xenith
type Table = const string;

struct User {
    table: Table = "users",
    name: string
}

echo(serialize(User { name: "Ama" }));
```

In a terminal this prints JSON with a line for each part, however it is printed:

```json
{
  "name": "Ama"
}
```

In a file or for another program the text stays as it is, on one line.

A struct can use the functions next to the aliases of its fields as its own. That is how a
package can give your structs methods without an import for each one. In an alias,
`type Owner<T> = T::Id;` is the type of the field that `T` declares as an `Id`. A
generic function can use it for a parameter: with `function find<T>(id: Owner<T>)`, what
`find<User>(...)` takes depends on `User`.

Where the arguments don't show a type, it comes from what the result is for: the type of a
variable, a parameter, a field or the function's own result.

```xenith
let user: User = deserialize(text);
```

Without any of those, write it in the call: `deserialize<User>(text)`. Of several type
arguments, those at the end can be left out if the rest of the call shows them.

Closures can be passed to collection operations and can capture immutable
locals. Capturing a mutable binding is currently rejected; update mutable state
outside the closure instead. Xenith counts the references to text, lists, maps and
closures, and frees each one as soon as nothing uses it, so a program that runs for a
long time doesn't fill up memory. It detects closure reference cycles and
raises a catchable error; it does not collect cycles. External resources such
as database handles and prepared statements still need explicit `close` and
`finalize` calls.

`map`, `filter` and `flat_map` take a list and a callback: a closure, or the
name of a function. `flat_map` joins the lists the callback returns for each
item, so one item can become several. Built-in operations can also be called
as methods, with the value before the dot: `numbers.map(double)` is
`map(numbers, double)`, and `items.len()` is `len(items)`.

```xenith
function double(n: i32) -> i32 {
    return n * 2;
}

function main() -> i32 {
    let numbers: list<i32> = [1, 2, 3];
    let doubled: list<i32> = numbers.map(double);
    let large: list<i32> = numbers.filter(fn(n: i32) -> bool => n > 1);
    let repeated: list<i32> = numbers.flat_map(fn(n: i32) -> list<i32> => [n, n]);
    echo("{doubled[2]} {large.len()} {len(repeated)}");
    return 0;
}
```

`reduce` works a list down to one value. It takes the value to start with and a callback
that gets what there is so far and the next item, and returns what there is then. That
value can be of any type, and need not be the type of the items:

```xenith
struct Item {
    name: string,
    price: f64,
}

function main() -> i32 {
    let items = [
        Item {
            name: "pen",
            price: 1.5,
        },
        Item {
            name: "book",
            price: 12.25,
        },
    ];

    let total = items.reduce(0.0, fn(sum: f64, item: Item) -> f64 => sum + item.price);
    let names = items.reduce("", fn(text: string, item: Item) -> string => text + item.name + " ");
    echo("{total} {names}");

    return 0;
}
```

A closure can have a body with several statements, as a function does:

```xenith
function main() -> i32 {
    let limit = 10;
    let describe = fn(n: i32) -> string {
        if (n > limit) return "{n} is a lot";

        return "{n} is fine";
    };

    echo(describe(3));
    echo(describe(30));
    return 0;
}
```

`append(list, value)` gives a list with one more element. Assign it to the same variable
to build a list step by step. That is fast: the list grows in place if no other variable
has it, and is copied if one does, so appending never changes another variable's list.

```xenith
function main() -> i32 {
    let mut squares: list<i32> = [];
    for (n in range(1, 6)) squares = append(squares, n * n);

    let before = squares;
    squares = append(squares, 36);

    echo("{len(before)} {len(squares)}");
    return 0;
}
```

This prints `5 6`. Assigning an element is different: after `let mut same = squares;`,
both variables have the same list, so `same[0] = 100;` also changes `squares[0]`.

A map keeps values under `string` keys. `counts[word] = 1` replaces the value of
a key, or adds the key if the map doesn't have it, and `remove(counts, word)`
takes one out. Reading a key that isn't there is a runtime error, so look with
`contains` first. Finding a key takes about as long in a large map as in a small
one.

```xenith
function main() -> i32 {
    let mut counts: map<string, i32> = {};

    for (word in ["pear", "fig", "pear"]) {
        if (contains(counts, word)) {
            counts[word] = counts[word] + 1;
        } else {
            counts[word] = 1;
        }
    }

    for (word, count in counts) echo("{word}: {count}");
    return 0;
}
```

A loop goes over the keys a map was written with in alphabetical order, then
over the added ones in the order they were added. It doesn't visit keys that its
own body adds.

The [`data_summary` example](../../examples/data_summary/README.md) combines a
generic function, captured threshold, `filter`/`map`, and explicit SQLite
resource cleanup in one compiled data program.

The [`json_db_tool` example](../../examples/json_db_tool/README.md) combines
JSON traversal and construction with SQLite prepared statements, transactional
imports, CLI commands, and rollback and resource cleanup after a failed batch.

## Optional values

`Option<T>` holds a value that may be absent: `Some(value)` or `None`. Where
the expected type is known, such as a field, an argument or a return value,
write `Some(...)` and `None` without the enum's name, and `match` on them:

```xenith
struct Rule {
    app: string,
    title: Option<string> = None
}

function describe(rule: Rule) -> string {
    return match rule.title {
        Some(title) => "{rule.app}: {title}"
        None => rule.app
    };
}
```

Without an expected type, `Some(value)` is an `Option` of what the value is, and a `None`
beside it is the same:

```xenith
let first = Some(1);                          # Option<i32>
let title = named ? Some("Notes") : None;     # Option<string>
```

A `None` alone doesn't say what could be there, so write the type:
`let mut title: Option<string> = None;`.

`match` also picks by a number, a char, a string or a bool. Each case is one or more
plain values with `|` between them, and `_` takes every other value:

```xenith
function kind(letter: char) -> string {
    return match letter {
        'a' | 'e' | 'i' | 'o' | 'u' => "vowel"
        ' ' | '\n' => "space"
        _ => "other"
    };
}

function size(count: u8) -> string {
    return match count {
        0 => "none"
        1 | 2 | 3 => "few"
        _ => "many"
    };
}
```

The cases are of the type that is matched, so `300` is not a case of a `u8`. `_` comes
last and is always needed, except for a bool with both `true` and `false`. A case is a
value that is written out: for a range or a name, compare with `if` and `else if`.

## Error handling

Use `try` and `catch` to recover from runtime errors. The catch binding is an
`Error` value with `message`, `code`, `name`, `hint`, `function`, `file`,
`offset`, `line`, and `column` fields. `panic(message)` raises a catchable
`XEN300` error, and ends a function as a `return` does. An error that reaches `main` uncaught is printed with its
location and hint, then exits with a failure status.

```xenith
function main() -> i32 {
    let divisor: i32 = 0;
    try {
        return 12 / divisor;
    } catch (err) {
        echo("{err.code}: {err.message}");
        return 1;
    }
}
```

## Doing things at the same time

An `async function` is one that others can run beside. `await` waits for its result:

```xenith
grab { sleep_millis } from "std::time";

async function load_name(id: i32) -> string {
    sleep_millis(100i64);

    return "user {id}";
}

async function main() -> i32 {
    let name = await load_name(1);
    echo(name);

    return 0;
}
```

Without `await`, the call starts the function and goes on at once. It gives a
`Task<string>`, and `await` makes that a `string` where it is needed. These two take 100
milliseconds together, not 200:

```xenith
let first = load_name(1);
let second = load_name(2);
echo("{await first} and {await second}");
```

- `await` on a list of tasks gives a list of their results, in the same order:
  `let names = await [1, 2, 3].map(load_name);`
- An error in the function is raised by `await`, so put that in the `try`. An error that
  nobody waits for is printed, and the program goes on.
- `await` can only be used in an `async function`, an `async fn(...) -> T` or a closure
  inside one of them. An ordinary function can call an `async` one without `await`, for
  work that nobody has to wait for: `send_mail(user);`.
- An `async` function can be given to whoever expects an ordinary one, such as an
  `fn(Request) -> Response`. Its caller then waits for the result.
- An `async` function can't have `mut` parameters.
- To use a part of a result, put the `await` in parentheses: `(await user).name`.

This helps with what has to be waited for: a timer, a connection, a database or another
program. Calculations still take turns, and so do two queries on one database connection.
[Tasks](20-standard-library.md#tasks) says more about how they take turns.

## Projects and modules

`xenith new name` creates a project with `src/main.xen`. `grab` imports
functions and types from another Xenith module or a standard module. Exported
declarations are available to importing modules. A module path names a file
next to the importing file, or a library package declared under
`[dependencies]` in `xenith.toml`; see [the `xenith` command](../cli.md).

The standard modules currently offer `std::fs`, `std::env`, `std::config`,
`std::cli`, `std::io`, `std::process`, `std::json`, `std::db`, `std::net`,
`std::tls`, `std::task`, `std::time`, `std::random`, `std::crypto`,
`std::compress`, `std::shared`, `std::text`, `std::bytes`, `std::decimal`,
`std::regex`, `std::uuid` and `std::types`. See
[standard modules](20-standard-library.md).

A name means what the file that uses it says it means: a variable, a declaration of the
file, something it imports, or something built in. Two modules can export the same name,
and a file has to import each name it writes, types included. `as` renames an import, and
`* as` puts a whole module behind one name:

```xenith
grab { open as open_shop } from "shop";
grab * as door from "door";

function visit(front: door.Door) -> null {
    open_shop();
    door.open(front);
}
```

Others can import from a file what it imports by name, so a package can offer all of its
parts through `lib.xen`.

A method is the exception: `value.name()` also finds the functions that the module of the
value's type exports, or the module of what a list, map or tuple holds. So
`request.query("page")` and `rows.query("name")` can be two functions in one file, and
neither has to be imported. A function that the file declares or imports itself comes
first, if it takes such a value.

## Libraries

A project whose `main.xen` has no `main` but exports functions is a library. `xenith build`
turns it into a shared library, which a program in another language can load. Functions
declared with `external` come from that program:

```xenith
external function play_sound(name: string) -> null;

export function hit(mut lives: i32) -> null {
    lives -= 1;

    play_sound("hit");
}
```

[Compiler architecture](../internals/01-architecture.md#libraries) explains how to load one.

## Current limits

The native compiler is the only supported execution path. How fast programs are, next to
other languages, is in the [README](../../README.md#performance). See
[editor setup](18-editor-setup.md) for compiler-backed diagnostics.
