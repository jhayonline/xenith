use super::syntax::Diagnostic;
use std::{fmt, io, path::PathBuf};
#[derive(Debug)]
pub enum NativeError {
    Usage(String),
    InvalidPackageName(String),
    ProjectNotFound,
    AlreadyExists(String),
    Io(io::Error),
    NotImplemented(String),
    /// The host toolchain is missing or failed: no `cc`, or a link error.
    Toolchain(String),
    Diagnostics {
        path: PathBuf,
        source: String,
        diagnostics: Vec<Diagnostic>,
    },
    DiagnosticsMany {
        entries: Vec<(PathBuf, String, Vec<Diagnostic>)>,
    },
}
impl NativeError {
    pub fn usage(m: impl Into<String>) -> Self {
        Self::Usage(m.into())
    }
    pub fn io(e: io::Error) -> Self {
        Self::Io(e)
    }
    pub fn not_implemented(m: impl Into<String>) -> Self {
        Self::NotImplemented(m.into())
    }
    pub fn toolchain(m: impl Into<String>) -> Self {
        Self::Toolchain(m.into())
    }
    /// The process exit status for this error, documented in the README:
    /// 1 for compile errors in the program, 2 for usage and project errors,
    /// 3 for toolchain and internal failures. 0 is success.
    pub fn exit_code(&self) -> i32 {
        match self {
            Self::Diagnostics { .. } | Self::DiagnosticsMany { .. } => 1,
            Self::Usage(_)
            | Self::InvalidPackageName(_)
            | Self::ProjectNotFound
            | Self::AlreadyExists(_) => 2,
            Self::Io(_) | Self::NotImplemented(_) | Self::Toolchain(_) => 3,
        }
    }
    pub fn diagnostics(path: PathBuf, source: String, diagnostics: Vec<Diagnostic>) -> Self {
        Self::Diagnostics {
            path,
            source,
            diagnostics,
        }
    }
    pub fn diagnostics_many(entries: Vec<(PathBuf, String, Vec<Diagnostic>)>) -> Self {
        Self::DiagnosticsMany { entries }
    }
}
impl fmt::Display for NativeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Usage(m) => write!(f, "{m}"),
            Self::InvalidPackageName(n) => write!(
                f,
                "invalid package name `{n}`: package names use lowercase letters, digits, and underscores"
            ),
            Self::ProjectNotFound => {
                write!(f, "no xenith.toml found in this directory or its parents")
            }
            Self::AlreadyExists(p) => write!(f, "project path already exists: {p}"),
            Self::Io(e) => write!(f, "{e}"),
            Self::NotImplemented(m) => {
                write!(f, "native compiler support is not implemented yet: {m}")
            }
            Self::Toolchain(m) => write!(f, "{m}"),
            Self::Diagnostics {
                path,
                source,
                diagnostics,
            } => {
                for (index, diagnostic) in diagnostics.iter().enumerate() {
                    if index > 0 {
                        writeln!(f)?;
                        writeln!(f)?;
                    }
                    render_diagnostic(f, path, source, diagnostic)?;
                }
                Ok(())
            }
            Self::DiagnosticsMany { entries } => {
                let mut first = true;
                for (path, source, diagnostics) in entries {
                    for diagnostic in diagnostics {
                        if !first {
                            writeln!(f)?;
                            writeln!(f)?;
                        }
                        first = false;
                        render_diagnostic(f, path, source, diagnostic)?;
                    }
                }
                Ok(())
            }
        }
    }
}

fn render_diagnostic(
    f: &mut fmt::Formatter<'_>,
    path: &std::path::Path,
    source: &str,
    diagnostic: &Diagnostic,
) -> fmt::Result {
    let code = diagnostic_code(&diagnostic.message);
    // A span that does not fit this source belongs to another file; report
    // the message without a location rather than slice out of bounds.
    let Some(span) = diagnostic.span.filter(|span| span_fits(source, *span)) else {
        write!(f, "error: {} [{code}]", diagnostic.message)?;
        if let Some((explanation, suggestion)) = diagnostic_help(&diagnostic.message) {
            writeln!(f)?;
            writeln!(f, "note: {explanation}")?;
            if let Some(suggestion) = suggestion {
                write!(f, "help: {suggestion}")?;
            }
        }
        return Ok(());
    };
    let prefix = &source[..span.start];
    let line_start = prefix.rfind('\n').map_or(0, |index| index + 1);
    let line_end = source[span.start..]
        .find('\n')
        .map_or(source.len(), |index| span.start + index);
    let line = &source[line_start..line_end];
    let line_number = source[..line_start]
        .bytes()
        .filter(|byte| *byte == b'\n')
        .count()
        + 1;
    let column = source[line_start..span.start].chars().count() + 1;
    let marker = " ".repeat(column - 1);
    let width = source[span.start..span.end].chars().count().max(1);
    write!(
        f,
        "{}:{}:{}: error: {} [{code}]\n{} | {}\n{} | {}{}",
        path.display(),
        line_number,
        column,
        diagnostic.message,
        line_number,
        line,
        " ".repeat(line_number.to_string().len()),
        marker,
        "^".repeat(width),
    )?;
    if let Some((explanation, suggestion)) = diagnostic_help(&diagnostic.message) {
        writeln!(f)?;
        writeln!(f, "note: {explanation}")?;
        if let Some(suggestion) = suggestion {
            write!(f, "help: {suggestion}")?;
        }
    }
    if let Some((misspelled, replacement)) = typo_suggestion(source, &diagnostic.message) {
        writeln!(f)?;
        write!(
            f,
            "help: did you mean `{replacement}` instead of `{misspelled}`?"
        )?;
    }
    if let Some(name) = diagnostic
        .message
        .strip_prefix("duplicate binding `")
        .and_then(|tail| tail.strip_suffix('`'))
    {
        if let Some(previous) = source[..span.start].find(name) {
            let previous_prefix = &source[..previous];
            let previous_line_start = previous_prefix.rfind('\n').map_or(0, |index| index + 1);
            let previous_line_end = source[previous..]
                .find('\n')
                .map_or(source.len(), |index| previous + index);
            let previous_line_number = source[..previous_line_start]
                .bytes()
                .filter(|byte| *byte == b'\n')
                .count()
                + 1;
            let previous_column = source[previous_line_start..previous].chars().count() + 1;
            writeln!(f)?;
            writeln!(f)?;
            writeln!(f, "note: previous binding `{name}` here")?;
            writeln!(
                f,
                "{} | {}",
                previous_line_number,
                &source[previous_line_start..previous_line_end]
            )?;
            write!(
                f,
                "{} | {}{}",
                " ".repeat(previous_line_number.to_string().len()),
                " ".repeat(previous_column - 1),
                "^".repeat(name.chars().count())
            )?;
        }
    }
    Ok(())
}

pub fn diagnostic_code(message: &str) -> &'static str {
    if message.starts_with("unknown name")
        || message.starts_with("unknown function")
        || message.starts_with("unknown variant")
        || message.starts_with("unknown field")
    {
        "XEN1001"
    } else if message.starts_with("unknown type")
        || message.starts_with("unknown struct")
        || message.starts_with("unknown enum")
    {
        "XEN1002"
    } else if message.starts_with("type mismatch") || message.starts_with("return type mismatch") {
        "XEN2001"
    } else if message.starts_with("argument")
        || message.starts_with("function value `") && message.contains("type mismatch")
        || message.starts_with("field type mismatch")
        || message.starts_with("field `") && message.contains("expects")
        || message.starts_with("constant `") && message.contains("is declared")
    {
        "XEN2001"
    } else if message.contains("duplicate") {
        "XEN2002"
    } else if message.contains("cannot infer") || message.contains("type arguments") {
        "XEN2003"
    } else if message.contains("imported name") || message.contains("import namespace") {
        "XEN1003"
    } else if message.contains("division by zero") {
        "XEN3001"
    } else if message.contains("index") || message.contains("key") {
        "XEN3002"
    } else if message.starts_with("expected") || message.starts_with("unexpected") {
        "XEN0001"
    } else {
        "XEN0000"
    }
}

pub fn typo_suggestion(source: &str, message: &str) -> Option<(String, String)> {
    let unknown = [
        "unknown name `",
        "unknown type `",
        "unknown struct `",
        "unknown enum `",
        "unknown function `",
    ]
    .iter()
    .find_map(|prefix| message.strip_prefix(prefix)?.strip_suffix('`'))?;
    let mut candidates: Vec<String> = source
        .split(|character: char| !(character.is_ascii_alphanumeric() || character == '_'))
        .filter(|word| !word.is_empty())
        .map(str::to_owned)
        .chain(["string", "char", "bool", "bytes", "null"].map(str::to_owned))
        .chain(super::syntax::NUMBER_TYPES.iter().map(|(name, _)| (*name).to_owned()))
        .collect();
    candidates.sort();
    candidates.dedup();
    let best = candidates
        .into_iter()
        .filter(|candidate| candidate != unknown)
        .map(|candidate| (edit_distance(unknown, &candidate), candidate))
        .min_by_key(|(distance, candidate)| (*distance, candidate.len()))?;
    let threshold = (unknown.chars().count() / 3).max(1);
    (best.0 <= threshold).then_some((unknown.to_owned(), best.1))
}

/// The name that a file uses without having it, if that is what `message` is about.
pub fn missing_name(message: &str) -> Option<&str> {
    if let Some(rest) = message.strip_prefix("no function `") {
        return rest.split_once("` for `").map(|(name, _)| name);
    }
    let kinds = ["name", "type", "struct", "enum", "function"];
    kinds.iter().find_map(|kind| {
        let rest = message.strip_prefix("unknown ")?.strip_prefix(kind)?;
        rest.strip_prefix(" `")?.split('`').next()
    })
}

/// The candidate closest to a misspelled `name`: one that differs only in
/// case, or else one within a few edits.
pub fn closest<'a>(name: &str, candidates: impl Iterator<Item = &'a str> + Clone) -> Option<&'a str> {
    if let Some(same) = candidates.clone().find(|candidate| candidate.eq_ignore_ascii_case(name)) {
        return Some(same);
    }
    let threshold = (name.chars().count() / 3).max(1);
    candidates
        .map(|candidate| (edit_distance(name, candidate), candidate))
        .filter(|(distance, _)| *distance <= threshold)
        .min_by_key(|(distance, candidate)| (*distance, candidate.len()))
        .map(|(_, candidate)| candidate)
}

/// Edits between two names, counting a swap of neighbouring letters
/// (`Shfit` for `Shift`) as one edit.
fn edit_distance(left: &str, right: &str) -> usize {
    let a: Vec<char> = left.chars().collect();
    let b: Vec<char> = right.chars().collect();
    let mut table = vec![vec![0usize; b.len() + 1]; a.len() + 1];
    for (i, row) in table.iter_mut().enumerate() {
        row[0] = i;
    }
    for j in 0..=b.len() {
        table[0][j] = j;
    }
    for i in 1..=a.len() {
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            let mut best = (table[i - 1][j] + 1)
                .min(table[i][j - 1] + 1)
                .min(table[i - 1][j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                best = best.min(table[i - 2][j - 2] + 1);
            }
            table[i][j] = best;
        }
    }
    table[a.len()][b.len()]
}

/// Whether an error is about a task where its result belongs.
pub fn needs_await(message: &str) -> bool {
    let type_after = |words: &str| {
        let rest = message.split_once(words)?.1;
        rest.strip_prefix('`')?.split_once('`').map(|(ty, _)| ty)
    };
    let expected = ["expects ", "expected "].iter().find_map(|words| type_after(words));
    let found = ["found ", "has type "].iter().find_map(|words| type_after(words));
    matches!((expected, found), (Some(expected), Some(found)) if *found == format!("Task<{expected}>"))
}

pub fn diagnostic_help(message: &str) -> Option<(&'static str, Option<&'static str>)> {
    if needs_await(message) {
        return Some((
            "an `async` function gives a task, whose result `await` waits for",
            Some("put `await` before the value"),
        ));
    }
    if message == super::syntax::MISSING_ASYNC {
        return Some((
            "`async` in its declaration tells that a function waits for others",
            Some("put `async` before `function` or `fn`"),
        ));
    }
    if message.starts_with("unknown variant `") {
        Some((
            "an enum value is expected here, so the name must be one of its variants",
            None,
        ))
    } else if message.starts_with("unknown name `") {
        Some((
            "this name is not declared in the current scope",
            Some("check the spelling, or declare it with `let` before using it"),
        ))
    } else if message.starts_with("unknown function `") {
        Some((
            "the compiler cannot find a function with this name",
            Some(
                "check the function name and import it with `grab { name } from \"module\"` if it lives in another file",
            ),
        ))
    } else if message.starts_with("no function `") {
        Some((
            "a method is a function whose first parameter has the type of the value before the dot; this file has to declare or import it, unless it comes from the module of that type",
            Some("check the name, or import the function with `grab { name } from \"module\"`"),
        ))
    } else if message.starts_with("unknown type `") {
        Some((
            "this type name is not declared or imported in this module",
            Some("declare the type, or add it to a `grab { ... } from \"module\"` import"),
        ))
    } else if message.starts_with("unknown enum `") {
        Some((
            "this enum is not declared or imported in this module",
            Some("declare the enum, or import it from the module where it is exported"),
        ))
    } else if message.starts_with("unknown field `") {
        Some((
            "this field does not exist on the value's struct type",
            Some(
                "use a field declared by the struct, or change the value to the intended struct type",
            ),
        ))
    } else if message.starts_with("ambiguous imported name `") {
        Some((
            "two imports introduce the same local name, so the compiler cannot tell which one you mean",
            Some("rename one import with `as`, or remove the duplicate import"),
        ))
    } else if message.starts_with("cannot find imported module `") {
        Some((
            "the module path does not resolve to a Xenith source file",
            Some("check the path relative to this file and confirm the target file ends in `.xen`"),
        ))
    } else if message.starts_with("immutable binding `") {
        Some((
            "this binding cannot be assigned to after it is created",
            Some("use `let mut` when declaring a value that must change"),
        ))
    } else if message.ends_with("so it must be a variable") {
        Some((
            "the function writes its result back, so there must be something to write to",
            Some("store the value in a `let mut` binding first, then use that"),
        ))
    } else if message.ends_with("so call it in a statement of its own") {
        Some((
            "a change in the middle of an expression would be easy to miss",
            Some("write `let result = f(x)` first, then use `result`"),
        ))
    } else if message == "an external function has no body" {
        Some((
            "the program that loads this library provides the function",
            Some("remove the body, or remove `external`"),
        ))
    } else if message == "tuple elements cannot be changed" {
        Some((
            "a tuple keeps the values it was created with",
            Some("create a new tuple, or use a struct for values that change"),
        ))
    } else if message == "compound assignment would evaluate its target twice" {
        Some((
            "`a[f()] += 1` reads and writes `a[f()]`, so it would call `f` twice",
            Some("store the index in a binding first, then use that"),
        ))
    } else if message == "if condition must be bool"
        || message == "while condition must be bool"
        || message == "for condition must be bool"
    {
        Some((
            "conditions must evaluate to true or false",
            Some("compare values explicitly, for example `if (count > 0)`"),
        ))
    } else if message == "arithmetic operands require integers" {
        Some((
            "arithmetic operators need numeric operands of compatible types",
            Some("check that both sides are numbers of the same type, such as two `i32` or two `f64` values"),
        ))
    } else if message == "comparison operands must have the same type" {
        Some((
            "a comparison can only compare values with the same type",
            Some("convert or adjust one side so both expressions have matching types"),
        ))
    } else if message.starts_with("return type mismatch") {
        Some((
            "the function promises to return one type, but this `return` produces another",
            Some(
                "make the returned value match the declared `-> type`, or change the function's result type if that is the intended API",
            ),
        ))
    } else if message.starts_with("argument") || message.contains("argument type mismatch") {
        Some((
            "the argument's type does not match the corresponding parameter's type",
            Some(
                "pass a value of the parameter's declared type, or change the parameter type if the function should accept this value",
            ),
        ))
    } else if message.starts_with("function `")
        && message.contains(" expects ")
        && message.contains("arguments")
    {
        Some((
            "the call supplies a different number of arguments than the function declares",
            Some("pass one value for each parameter, in the declared order"),
        ))
    } else if message.starts_with("cannot infer type arguments")
        || message.starts_with("cannot infer all type parameters")
        || message.starts_with("generic function `")
    {
        Some((
            "the compiler cannot determine a concrete type for every generic parameter from this call",
            Some(
                "pass an argument whose type reveals the missing type, or give the value an explicit type",
            ),
        ))
    } else if message == super::check::MISSING_MAIN {
        Some((
            "an executable project needs exactly one entry function named `main`",
            Some("add one `function main() -> i32` and remove or rename any extra main functions"),
        ))
    } else if message == "main must return -> i32" {
        Some((
            "the executable entry point must return an i32 exit code",
            Some(
                "declare `function main() -> i32` and return an `i32` value, usually `0i32` for success",
            ),
        ))
    } else if message == "main takes no parameters" {
        Some((
            "Xenith starts `main` without passing arguments",
            Some(
                "read command-line arguments through `std::env` instead of adding parameters to `main`",
            ),
        ))
    } else if message == "for-in expects a list or map with one or two bindings" {
        Some((
            "a `for-in` loop needs a list or map and either one binding or a key/value pair",
            Some("use `for item in items` for a list, or `for key, value in map` for a map"),
        ))
    } else if message == "list index must be i32" || message == "collection index must be i32" {
        Some((
            "list and collection indexes use i32 values",
            Some("convert the index to `i32` before indexing"),
        ))
    } else if message == "map key type mismatch" || message == "map keys must be string" {
        Some((
            "Xenith maps are keyed by strings, and a lookup key must match the map's key type",
            Some("use a string key such as `map[\"name\"]`"),
        ))
    } else if message == "panic expects one string message" {
        Some((
            "`panic` reports a string message and stops the program",
            Some("pass exactly one string, for example `panic(\"invalid input\")`"),
        ))
    } else if message.starts_with("duplicate binding `") {
        Some((
            "this name is already declared in the same function scope",
            Some(
                "rename one binding, or use a nested block if you intended a separate local scope",
            ),
        ))
    } else if message.starts_with("duplicate parameter `") {
        Some((
            "function parameters must have distinct names",
            Some("give each parameter a different name"),
        ))
    } else if message.starts_with("type mismatch") {
        Some((
            "the value's actual type does not match the type required by its annotation or existing binding",
            Some(
                "use a value of the expected type, or change the annotation if the new type is intentional",
            ),
        ))
    } else if message == "for initializer must be a binding" {
        Some((
            "the first part of a `for` loop creates its loop variable",
            Some("start the loop with a binding, for example `for (let mut i: i32 = 0; ...)`"),
        ))
    } else if message == "for step must be an assignment" {
        Some((
            "the final part of a `for` loop updates a binding",
            Some("use an assignment such as `i = i + 1i32` for the loop step"),
        ))
    } else if message.starts_with("function value `") && message.contains("expects ") {
        Some((
            "this function value was called with the wrong number of arguments",
            Some("pass one argument for each parameter in the function type"),
        ))
    } else if message == "echo expects one string" {
        Some((
            "`echo` prints one string value",
            Some("convert or format the value as a string before calling `echo`"),
        ))
    } else if message == "len expects string, bytes, list, or map" {
        Some((
            "`len` works on strings, bytes, lists, and maps",
            Some("pass one of those collection or text values to `len`"),
        ))
    } else if message.starts_with("map expects") || message.starts_with("map on bytes expects") {
        Some((
            "`map` transforms each item and needs a callback whose input and result types match the collection",
            Some(
                "pass a typed list or bytes value and a callback with the required input and output types",
            ),
        ))
    } else if message.starts_with("filter expects")
        || message.starts_with("filter on bytes expects")
    {
        Some((
            "`filter` keeps items for which its callback returns `bool`",
            Some(
                "pass a typed list or bytes value and a predicate with the required input type and `bool` result",
            ),
        ))
    } else if message.starts_with("find expects") || message.starts_with("find on bytes expects") {
        Some((
            "`find` searches a collection with a predicate that returns `bool`",
            Some(
                "pass a typed list or bytes value and a predicate with the required input type and `bool` result",
            ),
        ))
    } else if message.starts_with("reduce callback must") {
        Some((
            "the value to start with says what the callback keeps and returns",
            Some("the first parameter and the result are of that type, and the second is an item of the list"),
        ))
    } else if message.starts_with("match on `") && message.contains("add a `_` case") {
        Some((
            "the cases don't cover every value of the type",
            Some("end the match with `_ => ...` for the values that no case names"),
        ))
    } else if message.starts_with("reduce expects") {
        Some((
            "`reduce` combines list items into one accumulator value",
            Some(
                "pass a typed list, an initial accumulator, and a callback whose input and result types agree",
            ),
        ))
    } else if message.starts_with("append expects")
        || message.starts_with("append value type mismatch")
    {
        Some((
            "`append` adds one value to a list, and that value must match the list element type",
            Some("append one value of the list's declared element type"),
        ))
    } else if message.starts_with("contains expects")
        || message.starts_with("contains key must be string")
    {
        Some((
            "`contains` checks for a value in a list or a string key in a map",
            Some("pass a list and a matching element, or a map and a string key"),
        ))
    } else if message == "unary `-` requires an integer" {
        Some((
            "unary minus can only be applied to a numeric value",
            Some("use a number that can be below zero after `-`, such as an `i32` or an `f64`"),
        ))
    } else if message == "integer overflow" {
        Some((
            "this integer operation exceeds the range of its declared integer type",
            Some("use a wider type such as `i64`, or change the value or operation"),
        ))
    } else if message.starts_with("closures cannot capture mutable binding") {
        Some((
            "native closures copy captured values when they are created, so mutable captures would become stale",
            Some("capture an immutable value, or pass the changing value as a function argument"),
        ))
    } else if message == super::syntax::MATCH_CASE {
        Some((
            "a value that is worked out, or a name, can't be a case",
            Some("compare with `if` and `else if`, or look the value up in a map"),
        ))
    } else if message == "division by zero" {
        Some((
            "the divisor is known to be zero",
            Some("guard the divisor before dividing"),
        ))
    } else if message.starts_with("closure reference cycle") {
        Some((
            "reference counting cannot reclaim a cycle of closures that own one another",
            Some(
                "capture an immutable value or pass the function as an argument instead of storing a closure back into its own environment",
            ),
        ))
    } else if message.starts_with("unknown struct") {
        Some((
            "the compiler cannot find this struct declaration",
            Some("check the spelling or import the struct from its module"),
        ))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::{Diagnostic, NativeError, diagnostic_code, diagnostic_help, typo_suggestion};

    #[test]
    fn a_span_outside_its_source_renders_without_a_location() {
        let error = NativeError::diagnostics(
            std::path::PathBuf::from("src/main.xen"),
            "fn main() -> i32 { return 0 }".into(),
            vec![Diagnostic {
                message: "unknown name `missing`".into(),
                span: Some(crate::native::syntax::Span::new(600, 628)),
            }],
        );
        let rendered = error.to_string();
        assert!(rendered.starts_with("error: unknown name `missing`"), "{rendered}");
        assert_eq!(error.diagnostic_records()[0].line, None);
    }

    #[test]
    fn a_swap_of_neighbouring_letters_is_one_edit() {
        assert_eq!(super::closest("Shfit", ["Super", "Shift", "Ctrl"].into_iter()), Some("Shift"));
        assert_eq!(super::closest("gaps_ot", ["gaps_in", "gaps_out"].into_iter()), Some("gaps_out"));
        assert_eq!(super::closest("Banana", ["Super", "Shift"].into_iter()), None);
    }

    #[test]
    fn diagnostics_have_stable_reference_codes() {
        assert_eq!(diagnostic_code("unknown name `sting`"), "XEN1001");
        assert_eq!(diagnostic_code("return type mismatch in `main`"), "XEN2001");
    }

    #[test]
    fn unknown_name_suggests_a_nearby_builtin_type() {
        assert_eq!(
            typo_suggestion("let value: sting = \"hello\"", "unknown name `sting`"),
            Some(("sting".into(), "string".into()))
        );
    }

    #[test]
    fn type_errors_include_direct_next_steps() {
        let message = "return type mismatch in `main`: expected `i32`, found `string`";
        let (explanation, help) = diagnostic_help(message).unwrap();
        assert!(explanation.contains("promises to return"));
        assert!(help.unwrap().contains("match the declared"));
        assert_eq!(
            diagnostic_code(
                "argument 1 to `save` has type `string`, but the parameter expects `i64`"
            ),
            "XEN2001"
        );
    }
}
impl std::error::Error for NativeError {}

/// One diagnostic as `--message-format json` reports it. Lines and columns
/// count from 1, columns in characters, matching the human output; `end_*`
/// is just past the reported span.
#[derive(Debug, Clone, PartialEq)]
pub struct DiagnosticRecord {
    pub file: PathBuf,
    pub line: Option<usize>,
    pub column: Option<usize>,
    pub end_line: Option<usize>,
    pub end_column: Option<usize>,
    pub code: &'static str,
    pub message: String,
    pub note: Option<String>,
    pub help: Option<String>,
}

impl NativeError {
    /// The diagnostics this error carries, empty for other kinds of error.
    pub fn diagnostic_records(&self) -> Vec<DiagnosticRecord> {
        let entries: Vec<(&PathBuf, &String, &Vec<Diagnostic>)> = match self {
            Self::Diagnostics {
                path,
                source,
                diagnostics,
            } => vec![(path, source, diagnostics)],
            Self::DiagnosticsMany { entries } => entries
                .iter()
                .map(|(path, source, diagnostics)| (path, source, diagnostics))
                .collect(),
            _ => Vec::new(),
        };
        let mut records = Vec::new();
        for (path, source, diagnostics) in entries {
            for diagnostic in diagnostics {
                let (note, suggestion) = match diagnostic_help(&diagnostic.message) {
                    Some((note, suggestion)) => (Some(note.to_string()), suggestion.map(str::to_string)),
                    None => (None, None),
                };
                let typo = typo_suggestion(source, &diagnostic.message).map(|(misspelled, replacement)| {
                    format!("did you mean `{replacement}` instead of `{misspelled}`?")
                });
                let span = diagnostic.span.filter(|span| span_fits(source, *span));
                let start = span.map(|span| line_column(source, span.start));
                let end = span.map(|span| line_column(source, span.end));
                records.push(DiagnosticRecord {
                    file: path.clone(),
                    line: start.map(|(line, _)| line),
                    column: start.map(|(_, column)| column),
                    end_line: end.map(|(line, _)| line),
                    end_column: end.map(|(_, column)| column),
                    code: diagnostic_code(&diagnostic.message),
                    message: diagnostic.message.clone(),
                    note,
                    help: typo.or(suggestion),
                });
            }
        }
        records
    }

    /// What kind of failure this is, as `--message-format json` names it.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Diagnostics { .. } | Self::DiagnosticsMany { .. } => "compile",
            Self::Usage(_) | Self::InvalidPackageName(_) | Self::ProjectNotFound | Self::AlreadyExists(_) => "usage",
            Self::Toolchain(_) => "toolchain",
            Self::Io(_) | Self::NotImplemented(_) => "internal",
        }
    }
}

/// Whether `span` lies inside `source` on character boundaries.
fn span_fits(source: &str, span: super::syntax::Span) -> bool {
    span.start <= span.end
        && span.end <= source.len()
        && source.is_char_boundary(span.start)
        && source.is_char_boundary(span.end)
}

/// The 1-based line and character column of a byte offset.
fn line_column(source: &str, offset: usize) -> (usize, usize) {
    let prefix = &source[..offset];
    let line_start = prefix.rfind('\n').map_or(0, |index| index + 1);
    let line = prefix.bytes().filter(|byte| *byte == b'\n').count() + 1;
    (line, prefix[line_start..].chars().count() + 1)
}

impl DiagnosticRecord {
    pub fn to_json(&self) -> String {
        let mut fields = vec![
            ("type", json_string("diagnostic")),
            ("severity", json_string("error")),
            ("code", json_string(self.code)),
            ("message", json_string(&self.message)),
            ("file", json_string(&self.file.display().to_string())),
        ];
        for (name, value) in [
            ("line", self.line),
            ("column", self.column),
            ("end_line", self.end_line),
            ("end_column", self.end_column),
        ] {
            fields.push((name, value.map_or_else(|| "null".to_string(), |value| value.to_string())));
        }
        fields.push(("note", self.note.as_deref().map_or_else(|| "null".to_string(), json_string)));
        fields.push(("help", self.help.as_deref().map_or_else(|| "null".to_string(), json_string)));
        json_object(&fields)
    }
}

pub fn json_object(fields: &[(&str, String)]) -> String {
    let body: Vec<String> = fields
        .iter()
        .map(|(name, value)| format!("{}:{value}", json_string(name)))
        .collect();
    format!("{{{}}}", body.join(","))
}

pub fn json_string(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for character in text.chars() {
        match character {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            control if (control as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", control as u32)),
            other => out.push(other),
        }
    }
    out.push('"');
    out
}
