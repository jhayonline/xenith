use super::generics::{applied, change_arguments};
use std::path::Path;

#[derive(Debug, Clone, PartialEq)]
pub enum Type {
    I8,
    I16,
    I32,
    I64,
    I128,
    U8,
    U16,
    U32,
    U64,
    U128,
    F32,
    F64,
    /// One Unicode character.
    Char,
    Bool,
    Null,
    String,
    Bytes,
    List(Box<Type>),
    Map(Box<Type>, Box<Type>),
    Tuple(Vec<Type>),
    Function(Vec<Type>, Box<Type>),
    /// What calling an `async` function gives, until `await` gives its result.
    Task(Box<Type>),
    Named(String),
    /// A type parameter declared on a generic function.
    Generic(String),
}
/// The number types, by the name each is written with.
pub const NUMBER_TYPES: [(&str, Type); 12] = [
    ("i8", Type::I8),
    ("i16", Type::I16),
    ("i32", Type::I32),
    ("i64", Type::I64),
    ("i128", Type::I128),
    ("u8", Type::U8),
    ("u16", Type::U16),
    ("u32", Type::U32),
    ("u64", Type::U64),
    ("u128", Type::U128),
    ("f32", Type::F32),
    ("f64", Type::F64),
];

impl Type {
    /// The number type written `name`.
    pub fn number(name: &str) -> Option<Type> {
        NUMBER_TYPES.iter().find(|(written, _)| *written == name).map(|(_, ty)| ty.clone())
    }

    /// How a number type or `char` is written.
    pub fn scalar_name(&self) -> Option<&'static str> {
        if *self == Type::Char {
            return Some("char");
        }
        NUMBER_TYPES.iter().find(|(_, ty)| ty == self).map(|(name, _)| *name)
    }

    pub fn is_integer(&self) -> bool {
        self.limits().is_some()
    }

    pub fn is_float(&self) -> bool {
        matches!(self, Type::F32 | Type::F64)
    }

    /// Whether it is an integer or a floating-point number.
    pub fn is_number(&self) -> bool {
        self.is_integer() || self.is_float()
    }

    /// Whether an integer type has values below zero.
    pub fn is_signed(&self) -> bool {
        matches!(self, Type::I8 | Type::I16 | Type::I32 | Type::I64 | Type::I128)
    }

    /// How many bits a number or a `char` takes.
    pub fn bits(&self) -> u32 {
        match self {
            Type::I8 | Type::U8 => 8,
            Type::I16 | Type::U16 => 16,
            Type::I32 | Type::U32 | Type::F32 | Type::Char => 32,
            Type::I64 | Type::U64 | Type::F64 => 64,
            Type::I128 | Type::U128 => 128,
            _ => 0,
        }
    }

    /// The smallest and the largest value of an integer type.
    pub fn limits(&self) -> Option<(i128, u128)> {
        Some(match self {
            Type::I8 => (i8::MIN.into(), i8::MAX as u128),
            Type::I16 => (i16::MIN.into(), i16::MAX as u128),
            Type::I32 => (i32::MIN.into(), i32::MAX as u128),
            Type::I64 => (i64::MIN.into(), i64::MAX as u128),
            Type::I128 => (i128::MIN, i128::MAX as u128),
            Type::U8 => (0, u8::MAX.into()),
            Type::U16 => (0, u16::MAX.into()),
            Type::U32 => (0, u32::MAX.into()),
            Type::U64 => (0, u64::MAX.into()),
            Type::U128 => (0, u128::MAX),
            _ => return None,
        })
    }
}

/// Whether the integer literal `value`, which the parser gave the type `from`, is a value
/// of the integer type `to`. A `u128` above the largest `i128` is kept as its bits, which
/// read as an `i128` are below zero.
pub fn literal_fits(value: i128, from: &Type, to: &Type) -> bool {
    let Some((smallest, largest)) = to.limits() else {
        return false;
    };
    if *from == Type::U128 && value < 0 {
        return *to == Type::U128;
    }
    if value < 0 { value >= smallest } else { value as u128 <= largest }
}

#[derive(Debug, Clone)]
pub struct Program {
    pub file: String,
    pub source: String,
    pub imports: Vec<Import>,
    pub structs: Vec<Struct>,
    pub enums: Vec<Enum>,
    pub functions: Vec<Function>,
    pub constants: Vec<Constant>,
    pub aliases: Vec<Alias>,
    /// Whether names stand for declarations already. See `names`.
    pub linked: bool,
}
/// `const NAME: type = value` at the top level of a module.
#[derive(Debug, Clone)]
pub struct Constant {
    pub name: String,
    pub exported: bool,
    pub ty: Type,
    pub value: Expr,
    /// The span of the constant's name.
    pub span: Span,
    pub file: String,
}
#[derive(Debug, Clone)]
pub struct Enum {
    pub name: String,
    pub exported: bool,
    pub type_params: Vec<String>,
    pub variants: Vec<EnumVariant>,
}
#[derive(Debug, Clone)]
pub struct EnumVariant {
    pub name: String,
    pub payload: Vec<Type>,
}
/// `type Name<T> = target;`, another name for a type. A linked program has none left.
#[derive(Debug, Clone)]
pub struct Alias {
    pub name: String,
    pub exported: bool,
    pub type_params: Vec<String>,
    pub target: Type,
    /// `type Key<T> = T::Id;` stands for the type of the field in `T` that is declared as an
    /// `Id`. This is that `Id`, and `T` the target.
    pub field: Option<Type>,
    /// `type Table = const string;`: a field of this type is the same in every value.
    pub constant: bool,
    pub span: Span,
}
#[derive(Debug, Clone)]
pub struct Import {
    pub names: Vec<ImportName>,
    pub namespace: Option<String>,
    pub path: String,
}
#[derive(Debug, Clone)]
pub struct ImportName {
    pub original: String,
    pub local: String,
}
#[derive(Debug, Clone)]
pub struct Struct {
    pub name: String,
    pub exported: bool,
    pub type_params: Vec<String>,
    pub fields: Vec<Field>,
    /// The file that declares the struct, for diagnostics about its fields.
    pub file: String,
    /// The modules that declare the aliases its fields use. Their functions are methods of
    /// the struct too. Found when the program is linked.
    pub modules: Vec<String>,
}
#[derive(Debug, Clone)]
pub struct Field {
    pub name: String,
    pub ty: Type,
    /// The type as it is written, if it is an alias, and then the alias inside of it, and so
    /// on: `PrimaryKey<BelongsTo<User>>` has two. Found when the program is linked.
    pub aliases: Vec<Type>,
    /// Whether it always has its default, and so isn't a part of what a value says. Found
    /// when the program is linked.
    pub constant: bool,
    /// The span of the field's name.
    pub span: Span,
    /// `name: type = default`. A struct literal that leaves the field out
    /// gets this value; it must be a constant.
    pub default: Option<Expr>,
}
#[derive(Debug, Clone)]
pub struct Function {
    pub name: String,
    pub file: String,
    pub source: std::sync::Arc<str>,
    pub span: Span,
    pub exported: bool,
    /// Whether the program that loads this one as a library provides the function, so
    /// that there is no body.
    pub external: bool,
    /// `async function`. The checker turns it into two ordinary ones.
    pub asynchronous: bool,
    pub type_params: Vec<String>,
    pub params: Vec<Parameter>,
    pub result: Type,
    pub body: Vec<Stmt>,
}
#[derive(Debug, Clone)]
pub struct Parameter {
    pub name: String,
    /// Whether changes to the parameter also change the caller's argument.
    pub mutable: bool,
    pub ty: Type,
}
#[derive(Debug, Clone)]
pub enum Stmt {
    Stop,
    Skip,
    While {
        condition: Expr,
        body: Vec<Stmt>,
    },
    For {
        init: Box<Stmt>,
        condition: Expr,
        step: Box<Stmt>,
        body: Vec<Stmt>,
    },
    ForIn {
        names: Vec<String>,
        /// Where each name is written.
        spans: Vec<Span>,
        iterable: Expr,
        body: Vec<Stmt>,
    },
    If {
        condition: Expr,
        then_body: Vec<Stmt>,
        else_body: Vec<Stmt>,
    },
    Let {
        name: String,
        mutable: bool,
        ty: Option<Type>,
        value: Expr,
        /// Where the name is written. Empty in a statement that the compiler made.
        span: Span,
    },
    Assign {
        name: String,
        value: Expr,
        /// Where the name being assigned is written.
        span: Span,
    },
    IndexAssign {
        base: Expr,
        index: Expr,
        value: Expr,
    },
    /// `target` is an `Expr::Field`.
    FieldAssign {
        target: Expr,
        value: Expr,
    },
    Return(Expr),
    Panic {
        value: Expr,
        span: Span,
    },
    TryCatch {
        body: Vec<Stmt>,
        binding: String,
        catch_body: Vec<Stmt>,
    },
    Expr(Expr),
}
#[derive(Debug, Clone)]
pub enum Expr {
    /// The value, its type, and whether a suffix (`i32` or `i64`) fixed that
    /// type. An unsuffixed literal is `i32` unless its context needs `i64`;
    /// the checker decides.
    Int(i128, Type, bool),
    /// The value, and like an integer its type and whether a suffix (`f32` or `f64`)
    /// fixed it. Without one it is an `f64` unless its context needs an `f32`.
    Float(f64, Type, bool),
    Bool(bool),
    Null,
    String(String),
    Interpolated(Vec<InterpolationPart>, Span),
    Bytes(String, Span),
    List(Vec<Expr>, Span),
    Map(Vec<(Expr, Expr)>, Span),
    Tuple(Vec<Expr>),
    Name(String),
    Closure {
        params: Vec<Parameter>,
        result: Type,
        /// What it returns, or an `Expr::Block`.
        body: Box<Expr>,
        span: Span,
    },
    /// The statements of a closure such as `fn(n: i32) -> i32 { return n; }`. Never found
    /// anywhere else.
    Block(Vec<Stmt>),
    /// `Name::member`, or `Name::member(...)` if it is `called`. When names are linked, the
    /// members of anything but an enum become something else.
    EnumVariant {
        enum_name: String,
        variant: String,
        arguments: Vec<Expr>,
        called: bool,
    },
    Match {
        subject: Box<Expr>,
        arms: Vec<MatchArm>,
    },
    Call {
        name: String,
        /// Whether it is written `value.name(...)`. The value is the first argument.
        method: bool,
        /// The types written in `name<User>(...)`, or none.
        type_arguments: Vec<Type>,
        arguments: Vec<Expr>,
        span: Span,
    },
    StructLiteral {
        name: String,
        fields: Vec<(String, Expr)>,
    },
    Field {
        base: Box<Expr>,
        name: String,
    },
    Index {
        base: Box<Expr>,
        index: Box<Expr>,
        span: Span,
    },
    Neg(Box<Expr>),
    Not(Box<Expr>),
    Logical(Box<Expr>, String, Box<Expr>),
    /// `condition ? then : otherwise`
    Conditional {
        condition: Box<Expr>,
        then: Box<Expr>,
        otherwise: Box<Expr>,
    },
    Compare(Box<Expr>, String, Box<Expr>),
    Binary(Box<Expr>, char, Box<Expr>, Span),
    Located(Box<Expr>, Span),
}

pub fn unlocated(expression: &Expr) -> &Expr {
    match expression {
        Expr::Located(inner, _) => unlocated(inner),
        expression => expression,
    }
}

/// The variable that holds a place such as `player.position.x` or `items[0].count`.
pub fn place_root(place: &Expr) -> Option<&str> {
    match unlocated(place) {
        Expr::Name(name) => Some(name),
        Expr::Field { base, .. } | Expr::Index { base, .. } => place_root(base),
        _ => None,
    }
}

/// Whether evaluating an expression again is sure to give the same result and to do
/// nothing else.
pub fn same_every_time(expression: &Expr) -> bool {
    match unlocated(expression) {
        Expr::Int(..) | Expr::Float(..) | Expr::Bool(_) | Expr::String(_) | Expr::Name(_) => true,
        Expr::Field { base, .. } => same_every_time(base),
        Expr::Index { base, index, .. } => same_every_time(base) && same_every_time(index),
        Expr::Neg(value) => same_every_time(value),
        Expr::Binary(left, _, right, _) => same_every_time(left) && same_every_time(right),
        _ => false,
    }
}

pub fn expression_span(expression: &Expr) -> Option<Span> {
    match expression {
        Expr::Located(_, span)
        | Expr::Interpolated(_, span)
        | Expr::Bytes(_, span)
        | Expr::List(_, span)
        | Expr::Map(_, span)
        | Expr::Call { span, .. }
        | Expr::Index { span, .. }
        | Expr::Binary(_, _, _, span)
        | Expr::Closure { span, .. } => Some(*span),
        _ => None,
    }
}
#[derive(Debug, Clone)]
pub enum InterpolationPart {
    Text(String),
    /// An expression inside `{...}`: a name, a field, a call, arithmetic.
    Expr(Expr),
}
#[derive(Debug, Clone)]
pub struct MatchArm {
    pub enum_name: Option<String>,
    pub variant: Option<String>,
    pub binding: Option<String>,
    /// The numbers, chars, texts or bools that the case is for, as in `'a' | 'e' => 1`.
    /// Empty in a case that names a variant, and in `_`.
    pub values: Vec<Expr>,
    pub body: Box<Expr>,
}
#[derive(Debug, Clone)]
pub struct Diagnostic {
    pub message: String,
    pub span: Option<Span>,
}

impl Diagnostic {
    pub(super) fn at(message: impl Into<String>, span: Span) -> Self {
        Self {
            message: message.into(),
            span: Some(span),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub start: usize,
    pub end: usize,
}

impl Span {
    pub const fn new(start: usize, end: usize) -> Self {
        Self { start, end }
    }
}

#[derive(Debug, Clone)]
struct Token {
    text: String,
    span: Span,
}

/// Whether the quotes after these tokens are those of `raw("...")`, where every character
/// stands for itself. A method or a function of a type can have that name, too. The analyzer
/// reads source the same way, but its `::` are two tokens.
pub fn opens_raw<'a>(mut before: impl DoubleEndedIterator<Item = &'a str>) -> bool {
    if before.next_back() != Some("(") || before.next_back() != Some("raw") {
        return false;
    }

    match before.next_back() {
        Some("." | "::") => false,
        Some(":") => before.next_back() != Some(":"),
        _ => true,
    }
}

fn lex(source: &str) -> Vec<Token> {
    let mut out = Vec::new();
    let mut word = String::new();
    let mut word_start = 0;
    let mut in_comment = false;
    let mut in_string = false;
    let mut raw = false;
    let mut escaped = false;
    // Inside a `char` such as `'a'`.
    let mut in_character = false;
    for (index, c) in source.char_indices() {
        if in_character {
            word.push(c);
            let closes = c == '\'' && !escaped;
            escaped = c == '\\' && !escaped;
            // One that is never closed ends with its line, so that the rest still reads.
            if closes || c == '\n' {
                out.push(Token {
                    text: std::mem::take(&mut word),
                    span: Span::new(word_start, index + c.len_utf8()),
                });
                in_character = false;
                escaped = false;
            }
            continue;
        }
        if in_string {
            word.push(c);
            if escaped {
                escaped = false;
            } else if c == '\\' && !raw {
                escaped = true;
            } else if c == '"' {
                out.push(Token {
                    text: std::mem::take(&mut word),
                    span: Span::new(word_start, index + c.len_utf8()),
                });
                in_string = false;
            }
            continue;
        }
        if in_comment {
            if c == '\n' {
                in_comment = false;
            } else {
                continue;
            }
        }
        if c == '"' {
            if !word.is_empty() {
                out.push(Token {
                    text: std::mem::take(&mut word),
                    span: Span::new(word_start, index),
                });
            }
            word_start = index;
            word.push(c);
            raw = opens_raw(out.iter().map(|token| token.text.as_str()));
            in_string = true;
        } else if c == '\'' {
            if !word.is_empty() {
                out.push(Token {
                    text: std::mem::take(&mut word),
                    span: Span::new(word_start, index),
                });
            }
            word_start = index;
            word.push(c);
            in_character = true;
        } else if c == '#' {
            if !word.is_empty() {
                out.push(Token {
                    text: std::mem::take(&mut word),
                    span: Span::new(word_start, index),
                });
            }
            in_comment = true;
        } else if c.is_whitespace() {
            if !word.is_empty() {
                out.push(Token {
                    text: std::mem::take(&mut word),
                    span: Span::new(word_start, index),
                });
            }
        } else if "{}[](),:;=+-*/.<>!&|?".contains(c) {
            if !word.is_empty() {
                out.push(Token {
                    text: std::mem::take(&mut word),
                    span: Span::new(word_start, index),
                });
            }
            out.push(Token {
                text: c.to_string(),
                span: Span::new(index, index + c.len_utf8()),
            });
        } else {
            if word.is_empty() {
                word_start = index;
            }
            word.push(c);
        }
    }
    let source_end = source.len();
    if !word.is_empty() {
        out.push(Token {
            text: word,
            span: Span::new(word_start, source_end),
        });
    }
    let mut merged = Vec::new();
    let mut index = 0;
    while index < out.len() {
        if out[index].text == ":"
            && out[index].span.end
                == out
                    .get(index + 1)
                    .map(|token| token.span.start)
                    .unwrap_or_default()
            && out.get(index + 1).map(|token| token.text.as_str()) == Some(":")
        {
            merged.push(Token {
                text: "::".into(),
                span: Span::new(out[index].span.start, out[index + 1].span.end),
            });
            index += 2;
        } else if matches!(out[index].text.as_str(), "=" | "-")
            && out[index].span.end
                == out
                    .get(index + 1)
                    .map(|token| token.span.start)
                    .unwrap_or_default()
            && out.get(index + 1).map(|token| token.text.as_str()) == Some(">")
        {
            merged.push(Token {
                text: format!("{}>", out[index].text),
                span: Span::new(out[index].span.start, out[index + 1].span.end),
            });
            index += 2;
        } else if matches!(
            out[index].text.as_str(),
            "<" | ">" | "!" | "=" | "+" | "-" | "*" | "/"
        )
            && out[index].span.end
                == out
                    .get(index + 1)
                    .map(|token| token.span.start)
                    .unwrap_or_default()
            && out.get(index + 1).map(|token| token.text.as_str()) == Some("=")
        {
            merged.push(Token {
                text: format!("{}=", out[index].text),
                span: Span::new(out[index].span.start, out[index + 1].span.end),
            });
            index += 2;
        } else if matches!(out[index].text.as_str(), "&" | "|")
            && out[index].span.end
                == out
                    .get(index + 1)
                    .map(|token| token.span.start)
                    .unwrap_or_default()
            && out.get(index + 1).map(|token| token.text.as_str()) == Some(out[index].text.as_str())
        {
            merged.push(Token {
                text: format!("{}{}", out[index].text, out[index].text),
                span: Span::new(out[index].span.start, out[index + 1].span.end),
            });
            index += 2;
        } else {
            merged.push(out[index].clone());
            index += 1;
        }
    }
    merged
}
/// What is wrong with the type `float`, which is how `f64` was written once.
pub const NO_FLOAT: &str = "there is no type `float`: write `f64`, or `f32` for the smaller one";

/// The file that declarations written by the compiler are in.
pub const GENERATED: &str = "std::generated";

pub fn parse(file: &Path, source: &str) -> Result<Program, Vec<Diagnostic>> {
    match parse_recovering(file, source) {
        (Some(program), errors) if errors.is_empty() => Ok(program),
        (_, errors) => Err(errors),
    }
}

/// Also returns the program if all that is wrong with it is punctuation, such as a
/// missing `;`, so that editor features keep working while someone is typing.
pub fn parse_recovering(file: &Path, source: &str) -> (Option<Program>, Vec<Diagnostic>) {
    let tokens = lex(source);
    // Those of the compiler tell declarations of the same name apart. See `names`.
    let foreign = tokens.iter().find(|token| token.text.contains('$') && !token.text.starts_with('"'));
    if let Some(token) = foreign.filter(|_| file != Path::new(GENERATED)) {
        return (None, vec![Diagnostic::at("invalid identifier", token.span)]);
    }
    let mut p = Parser {
        spans: tokens.iter().map(|token| token.span).collect(),
        tokens: tokens.into_iter().map(|token| token.text).collect(),
        i: 0,
        source_end: source.len(),
        source: source.into(),
        file: file.display().to_string(),
        missing: vec![],
        // The compiler may use `await` where it likes.
        waits: file == Path::new(GENERATED),
    };
    let result = p.program();
    let mut missing = p.missing;
    match result {
        Ok(program) => (Some(program), missing),
        Err(mut errors) => {
            errors.append(&mut missing);
            errors.sort_by_key(|error| error.span.map_or(0, |span| span.start));
            (None, errors)
        }
    }
}
/// Whether a statement ends with `}` and so needs no `;`.
/// The character an escape such as `\n` in a literal stands for.
fn escaped_character(escaped: char) -> Option<char> {
    Some(match escaped {
        '"' => '"',
        '\\' => '\\',
        'n' => '\n',
        'r' => '\r',
        't' => '\t',
        '0' => '\0',
        '{' => '{',
        '}' => '}',
        _ => return None,
    })
}

fn ends_with_block(statement: &Stmt) -> bool {
    match statement {
        Stmt::If { .. }
        | Stmt::While { .. }
        | Stmt::For { .. }
        | Stmt::ForIn { .. }
        | Stmt::TryCatch { .. } => true,
        Stmt::Expr(value) => matches!(unlocated(value), Expr::Match { .. }),
        _ => false,
    }
}
struct Parser {
    tokens: Vec<String>,
    spans: Vec<Span>,
    i: usize,
    source_end: usize,
    source: std::sync::Arc<str>,
    file: String,
    /// Missing punctuation that parsing continued after.
    missing: Vec<Diagnostic>,
    /// Whether this is in something `async`, where `await` may be used.
    waits: bool,
}
/// What is wrong when a statement or declaration has no `;`.
/// What is wrong with a case of a `match` that is neither a variant nor a plain value.
pub const MATCH_CASE: &str = "a case of a `match` is a variant, `_`, or plain values such as `1`, `'a'` or `\"on\"`";
/// A text, a number or a bool, as opposed to a name.
fn is_plain_value(token: &str) -> bool {
    matches!(token, "true" | "false" | "-") || token.starts_with(|first: char| first == '"' || first == '\'' || first.is_ascii_digit())
}
pub const MISSING_SEMICOLON: &str = "expected `;`";
/// What is wrong when a condition isn't in parentheses.
pub const LET_AS_BODY: &str =
    "a `let` would be gone as soon as it was made: put the body in braces";
pub const MISSING_PARENTHESES: &str = "a condition needs parentheses: `(condition)`";
/// What is wrong with an `await` in a function that isn't `async`.
pub const MISSING_ASYNC: &str = "`await` can only be used in an `async function` or an `async fn`";

// What the parts of a task are called in the program. A name with a space can't be anyone
// else's.
/// `await task`, a call with the task as its argument.
pub const AWAIT: &str = "await";
/// Makes a task for a result of the type that is written.
pub const NEW_TASK: &str = "async new";
/// Starts a function for a task.
pub const RUN_TASK: &str = "async run";
/// Gives a task its result.
pub const FINISH_TASK: &str = "async finish";
const TASK: &str = "async task";
const TASK_BODY: &str = "async body";

fn internal_call(name: &str, type_arguments: Vec<Type>, arguments: Vec<Expr>) -> Expr {
    Expr::Call {
        name: name.into(),
        method: false,
        type_arguments,
        arguments,
        span: Span::new(0, 0),
    }
}

/// The body of a function that starts `work`, which gives a `result`, and returns the task.
pub fn start_task(result: &Type, work: Expr) -> Vec<Stmt> {
    let task = || Expr::Name(TASK.into());
    let finish = internal_call(FINISH_TASK, vec![], vec![task(), work]);
    let run = Expr::Closure {
        params: vec![],
        result: Type::Null,
        body: Box::new(Expr::Block(vec![Stmt::Expr(finish), Stmt::Return(Expr::Null)])),
        span: Span::new(0, 0),
    };
    vec![
        Stmt::Let {
            name: TASK.into(),
            mutable: false,
            ty: Some(Type::Task(Box::new(result.clone()))),
            value: internal_call(NEW_TASK, vec![result.clone()], vec![]),
            span: Span::new(0, 0),
        },
        Stmt::Expr(internal_call(RUN_TASK, vec![], vec![task(), run])),
        Stmt::Return(task()),
    ]
}

/// The function that the body made by `start_task` calls.
pub fn started_function(body: &[Stmt]) -> Option<&str> {
    let [Stmt::Let { name, .. }, Stmt::Expr(Expr::Call { arguments, .. }), _] = body else {
        return None;
    };
    let [_, Expr::Closure { body, .. }] = arguments.as_slice() else {
        return None;
    };
    let Expr::Block(statements) = &**body else {
        return None;
    };
    let Some(Stmt::Expr(Expr::Call { arguments, .. })) = statements.first() else {
        return None;
    };
    match arguments.as_slice() {
        [_, Expr::Call { name: function, .. }] if name == TASK => Some(function),
        _ => None,
    }
}

/// `async fn(...) -> T { ... }`: a closure that starts a task with this body.
fn async_closure(params: Vec<Parameter>, result: Type, body: Expr, span: Span) -> Expr {
    let work = Expr::Closure {
        params: vec![],
        result: result.clone(),
        body: Box::new(body),
        span,
    };
    let mut statements = vec![Stmt::Let {
        name: TASK_BODY.into(),
        mutable: false,
        ty: None,
        value: work,
        span: Span::new(0, 0),
    }];
    statements.extend(start_task(&result, internal_call(TASK_BODY, vec![], vec![])));
    Expr::Closure {
        params,
        result: Type::Task(Box::new(result)),
        body: Box::new(Expr::Block(statements)),
        span,
    }
}

/// Whether a closure is an `async fn`.
pub fn is_async_closure(closure: &Expr) -> bool {
    let Expr::Closure { body, .. } = closure else {
        return false;
    };
    matches!(&**body, Expr::Block(statements)
        if matches!(statements.first(), Some(Stmt::Let { name, .. }) if name == TASK_BODY))
}

/// Makes an `async fn` an ordinary closure, which gives its result when it is called.
pub fn make_ordinary(closure: &mut Expr) {
    if !is_async_closure(closure) {
        return;
    }
    let Expr::Closure { result, body, .. } = closure else {
        return;
    };
    let Expr::Block(statements) = &mut **body else {
        return;
    };
    if let Stmt::Let { value: Expr::Closure { result: given, body: inner, .. }, .. } =
        statements.swap_remove(0)
    {
        *result = given;
        *body = inner;
    }
}

impl Parser {
    /// Parse the expression inside `{...}` of a string. `offset` is where
    /// `text` starts in the source, so its spans point into the file.
    fn interpolated_expression(&self, text: &str, offset: usize) -> Result<Expr, Vec<Diagnostic>> {
        let tokens = lex(text);
        let mut parser = Parser {
            spans: tokens
                .iter()
                .map(|token| Span::new(token.span.start + offset, token.span.end + offset))
                .collect(),
            tokens: tokens.into_iter().map(|token| token.text).collect(),
            i: 0,
            source_end: offset + text.len(),
            source: self.source.clone(),
            file: self.file.clone(),
            missing: vec![],
            waits: self.waits,
        };
        let expression = parser.expr()?;
        if let Some(extra) = parser.tokens.get(parser.i) {
            return Err(vec![Diagnostic::at(
                format!("unexpected `{extra}` in interpolation"),
                parser.location(),
            )]);
        }
        if !parser.missing.is_empty() {
            return Err(parser.missing);
        }
        Ok(expression)
    }
    fn peek(&self) -> Option<&str> {
        self.tokens.get(self.i).map(String::as_str)
    }
    fn location(&self) -> Span {
        self.tokens
            .get(self.i)
            .and_then(|_| self.spans.get(self.i).copied())
            .unwrap_or_else(|| Span::new(self.source_end, self.source_end))
    }
    fn previous_location(&self) -> Span {
        self.spans
            .get(self.i.saturating_sub(1))
            .copied()
            .unwrap_or_else(|| self.location())
    }
    fn take(&mut self) -> Option<String> {
        let x = self.tokens.get(self.i).cloned();
        self.i += 1;
        x
    }
    fn identifier(&mut self, description: &str) -> Result<String, Vec<Diagnostic>> {
        let name = self.take().ok_or_else(|| {
            vec![Diagnostic::at(
                format!("expected {description}"),
                self.location(),
            )]
        })?;
        if is_identifier(&name) {
            Ok(name)
        } else {
            Err(vec![Diagnostic::at(
                format!("invalid {description} `{name}`"),
                self.previous_location(),
            )])
        }
    }
    fn need(&mut self, s: &str) -> Result<(), Vec<Diagnostic>> {
        if self.take().as_deref() == Some(s) {
            Ok(())
        } else {
            Err(vec![Diagnostic::at(
                format!("expected `{s}`"),
                self.previous_location(),
            )])
        }
    }
    /// Ends a statement or declaration that isn't a block.
    fn semicolon(&mut self) {
        if self.peek() == Some(";") {
            self.take();
        } else {
            self.missing
                .push(Diagnostic::at(MISSING_SEMICOLON, self.previous_location()));
        }
    }
    fn variant_binding(&mut self) -> Result<Option<String>, Vec<Diagnostic>> {
        if self.peek() != Some("(") {
            return Ok(None);
        }
        self.take();
        let name = self.identifier("variant binding")?;
        self.need(")")?;
        Ok(Some(name))
    }
    fn ty(&mut self) -> Result<Type, Vec<Diagnostic>> {
        match self.take().as_deref() {
            Some(name) if Type::number(name).is_some() => Ok(Type::number(name).expect("checked")),
            Some("char") => Ok(Type::Char),
            // It is read as the `f64` that it was, so that every one in a file is reported at once.
            Some("float") => {
                self.missing.push(Diagnostic::at(NO_FLOAT, self.previous_location()));
                Ok(Type::F64)
            }
            Some("bool") => Ok(Type::Bool),
            Some("null") => Ok(Type::Null),
            Some("string") => Ok(Type::String),
            Some("bytes") => Ok(Type::Bytes),
            Some("list") => {
                self.need("<")?;
                let element = self.ty()?;
                self.need(">")?;
                Ok(Type::List(Box::new(element)))
            }
            Some("map") => {
                self.need("<")?;
                let key = self.ty()?;
                self.need(",")?;
                let value = self.ty()?;
                self.need(">")?;
                Ok(Type::Map(Box::new(key), Box::new(value)))
            }
            Some("tuple") => {
                self.need("<")?;
                let mut elements = vec![self.ty()?];
                while self.peek() == Some(",") {
                    self.take();
                    elements.push(self.ty()?);
                }
                self.need(">")?;
                Ok(Type::Tuple(elements))
            }
            Some("fn") => {
                self.need("(")?;
                let mut parameters = Vec::new();
                if self.peek() != Some(")") {
                    parameters.push(self.ty()?);
                    while self.peek() == Some(",") {
                        self.take();
                        parameters.push(self.ty()?);
                    }
                }
                self.need(")")?;
                self.need("->")?;
                Ok(Type::Function(parameters, Box::new(self.ty()?)))
            }
            Some("Task") if self.peek() == Some("<") && !self.has_own_task() => {
                self.need("<")?;
                let result = self.ty()?;
                self.need(">")?;
                Ok(Type::Task(Box::new(result)))
            }
            Some(name) if is_identifier(name) => {
                let mut name = name.to_owned();
                // `db.Row`, a type of the module imported as `db`.
                if self.peek() == Some(".") {
                    self.take();
                    name = format!("{name}__{}", self.identifier("type name")?);
                }
                if self.peek() == Some("<") {
                    self.take();
                    let mut arguments = vec![self.ty()?];
                    while self.peek() == Some(",") {
                        self.take();
                        arguments.push(self.ty()?);
                    }
                    self.need(">")?;
                    Ok(Type::Named(applied(&name, &arguments)))
                } else {
                    Ok(Type::Named(name))
                }
            }
            Some(name) => Err(vec![Diagnostic::at(
                format!("invalid type name `{name}`"),
                self.previous_location(),
            )]),
            None => Err(vec![Diagnostic::at("expected type", self.location())]),
        }
    }
    /// Whether the file declares or imports a type `Task<...>` of its own.
    fn has_own_task(&self) -> bool {
        self.tokens.windows(3).any(|tokens| {
            matches!(tokens[0].as_str(), "struct" | "enum") && tokens[1] == "Task" && tokens[2] == "<"
        })
    }
    /// `Name<T> = type;`, after `type`.
    fn alias(&mut self, exported: bool) -> Result<Alias, Vec<Diagnostic>> {
        let span = self.location();
        let name = self.identifier("type name")?;
        let type_params = self.type_parameter_names()?;
        self.need("=")?;
        let constant = self.peek() == Some("const");
        if constant {
            self.take();
        }
        let mut target = self.ty()?;
        genericize_type(&mut target, &type_params.iter().cloned().collect());
        let mut field = None;
        if self.peek() == Some("::") {
            self.take();
            field = Some(self.ty()?);
        }
        self.semicolon();
        Ok(Alias { name, exported, type_params, target, field, constant, span })
    }

    /// `::member` or `::member(...)`, after the name of a type.
    fn type_member(&mut self, type_name: String) -> Result<Expr, Vec<Diagnostic>> {
        self.need("::")?;
        let variant = self.identifier("enum variant name")?;
        let called = self.peek() == Some("(");
        let mut arguments = Vec::new();
        if called {
            self.take();
            while self.peek() != Some(")") {
                if !arguments.is_empty() {
                    self.need(",")?;
                }
                arguments.push(self.expr()?);
            }
            self.need(")")?;
        }
        Ok(Expr::EnumVariant { enum_name: type_name, variant, arguments, called })
    }

    fn type_parameter_names(&mut self) -> Result<Vec<String>, Vec<Diagnostic>> {
        let mut names = Vec::new();
        if self.peek() != Some("<") {
            return Ok(names);
        }
        self.take();
        while self.peek() != Some(">") {
            let name = self.identifier("type parameter")?;
            if names.contains(&name) {
                return Err(vec![Diagnostic::at(
                    format!("duplicate type parameter `{name}`"),
                    self.previous_location(),
                )]);
            }
            names.push(name);
            if self.peek() == Some(",") {
                self.take();
            } else if self.peek() != Some(">") {
                return Err(vec![Diagnostic::at(
                    "expected `,` or `>` after type parameter",
                    self.location(),
                )]);
            }
        }
        self.need(">")?;
        Ok(names)
    }
    fn program(&mut self) -> Result<Program, Vec<Diagnostic>> {
        let mut errors = vec![];
        // An error that ends the reading must not hide those before it.
        self.declarations(&mut errors).map_err(|mut last| {
            errors.append(&mut last);
            errors
        })
    }
    fn declarations(&mut self, errors: &mut Vec<Diagnostic>) -> Result<Program, Vec<Diagnostic>> {
        let mut functions = vec![];
        let mut structs = vec![];
        let mut enums = vec![];
        let mut constants = vec![];
        let mut aliases = vec![];
        let mut imports = vec![];
        while self.i < self.tokens.len() {
            if self.peek() == Some("grab") {
                self.take();
                if self.peek() == Some("*") {
                    self.take();
                    self.need("as")?;
                    let namespace = self.identifier("module namespace")?;
                    self.need("from")?;
                    let path = self.take().ok_or_else(|| {
                        vec![Diagnostic::at("expected module path", self.location())]
                    })?;
                    imports.push(Import {
                        names: vec![],
                        namespace: Some(namespace),
                        path: path.trim_matches('"').to_string(),
                    });
                    self.semicolon();
                    continue;
                }
                self.need("{")?;
                let mut names = vec![];
                while self.peek() != Some("}") {
                    let original = self.identifier("import name")?;
                    let local = if self.peek() == Some("as") {
                        self.take();
                        self.identifier("import alias")?
                    } else {
                        original.clone()
                    };
                    names.push(ImportName { original, local });
                    if self.peek() == Some(",") {
                        self.take();
                    } else {
                        break;
                    }
                }
                self.need("}")?;
                self.need("from")?;
                let path = self
                    .take()
                    .ok_or_else(|| vec![Diagnostic::at("expected module path", self.location())])?;
                let path = path.trim_matches('"').to_string();
                imports.push(Import {
                    names,
                    namespace: None,
                    path,
                });
                self.semicolon();
                continue;
            }
            let exported = if self.peek() == Some("export") {
                self.take();
                true
            } else {
                false
            };
            if self.tokens.get(self.i).map(String::as_str) == Some("struct") {
                self.take();
                let name = self.identifier("struct name")?;
                let type_params = self.type_parameter_names()?;
                self.need("{")?;
                let mut fields = vec![];
                while self.peek() != Some("}") && self.peek().is_some() {
                    let span = self.location();
                    let field = match self.identifier("field name") {
                        Ok(field) => field,
                        Err(mut field_errors) => {
                            errors.append(&mut field_errors);
                            self.synchronize_struct_field();
                            continue;
                        }
                    };
                    if let Err(mut field_errors) = self.need(":") {
                        errors.append(&mut field_errors);
                        self.synchronize_struct_field();
                        continue;
                    }
                    let ty = match self.ty() {
                        Ok(ty) => ty,
                        Err(mut field_errors) => {
                            errors.append(&mut field_errors);
                            self.synchronize_struct_field();
                            continue;
                        }
                    };
                    let mut ty = ty;
                    let generic_names = type_params
                        .iter()
                        .cloned()
                        .collect::<std::collections::HashSet<_>>();
                    genericize_type(&mut ty, &generic_names);
                    let default = if self.tokens.get(self.i).map(String::as_str) == Some("=") {
                        self.take();
                        match self.expr() {
                            Ok(default) => Some(default),
                            Err(mut field_errors) => {
                                errors.append(&mut field_errors);
                                self.synchronize_struct_field();
                                continue;
                            }
                        }
                    } else {
                        None
                    };
                    fields.push(Field {
                        name: field,
                        ty,
                        aliases: Vec::new(),
                        constant: false,
                        span,
                        default,
                    });
                    if self.tokens.get(self.i).map(String::as_str) == Some(",") {
                        self.take();
                    }
                }
                if let Err(mut closing_errors) = self.need("}") {
                    errors.append(&mut closing_errors);
                }
                structs.push(Struct {
                    name,
                    exported,
                    type_params,
                    fields,
                    file: self.file.clone(),
                    modules: Vec::new(),
                });
                continue;
            }
            // `const` is a keyword only here, where no declaration could
            // start with it before; elsewhere it is still an ordinary name.
            if self.tokens.get(self.i).map(String::as_str) == Some("const") {
                self.take();
                let span = self.location();
                let name = self.identifier("constant name")?;
                self.need(":")?;
                let ty = self.ty()?;
                self.need("=")?;
                let value = self.expr()?;
                self.semicolon();
                constants.push(Constant {
                    name,
                    exported,
                    ty,
                    value,
                    span,
                    file: self.file.clone(),
                });
                continue;
            }
            // `type` is a keyword only here, like `const`.
            if self.peek() == Some("type") {
                self.take();
                aliases.push(self.alias(exported)?);
                continue;
            }
            if self.tokens.get(self.i).map(String::as_str) == Some("enum") {
                self.take();
                let name = self.identifier("enum name")?;
                let type_params = self.type_parameter_names()?;
                self.need("{")?;
                let mut variants = vec![];
                while self.peek() != Some("}") && self.peek().is_some() {
                    let variant_name = self.identifier("enum variant name")?;
                    let payload = if self.peek() == Some("(") {
                        self.take();
                        let mut payload = vec![];
                        if self.peek() != Some(")") {
                            payload.push(self.ty()?);
                            while self.peek() == Some(",") {
                                self.take();
                                payload.push(self.ty()?);
                            }
                        }
                        self.need(")")?;
                        payload
                    } else {
                        vec![]
                    };
                    let generic_names = type_params
                        .iter()
                        .cloned()
                        .collect::<std::collections::HashSet<_>>();
                    let payload = payload
                        .into_iter()
                        .map(|mut ty| {
                            genericize_type(&mut ty, &generic_names);
                            ty
                        })
                        .collect();
                    variants.push(EnumVariant {
                        name: variant_name,
                        payload,
                    });
                    if self.peek() == Some(",") {
                        self.take();
                    }
                }
                self.need("}")?;
                enums.push(Enum {
                    name,
                    exported,
                    type_params,
                    variants,
                });
                continue;
            }
            // `external` is a keyword only here, like `const`.
            let external = self.peek() == Some("external");
            if external {
                self.take();
            }
            let asynchronous = !external && self.peek() == Some("async");
            if asynchronous {
                self.take();
            }
            if !matches!(self.peek(), Some("function" | "fn")) {
                if errors.is_empty() {
                    errors.push(Diagnostic::at("expected `function`", self.location()));
                }
                self.synchronize_top_level();
                continue;
            }
            let function_span = self.location();
            self.take();
            let mut name = self.identifier("function name")?;
            // `function User::new()` belongs to the type `User`.
            if self.peek() == Some("::") {
                self.take();
                name = format!("{name}::{}", self.identifier("function name")?);
            }
            if name == "raw" {
                errors.push(Diagnostic::at(
                    "a function can't be named `raw`: `raw(\"...\")` is a text",
                    self.previous_location(),
                ));
            }
            let mut type_params = Vec::new();
            if self.peek() == Some("<") {
                self.take();
                while self.peek() != Some(">") {
                    let parameter = self.identifier("type parameter")?;
                    if type_params.contains(&parameter) {
                        return Err(vec![Diagnostic::at(
                            format!("duplicate type parameter `{parameter}`"),
                            self.previous_location(),
                        )]);
                    }
                    type_params.push(parameter);
                    if self.peek() == Some(",") {
                        self.take();
                    } else if self.peek() != Some(">") {
                        return Err(vec![Diagnostic::at(
                            "expected `,` or `>` after type parameter",
                            self.location(),
                        )]);
                    }
                }
                self.need(">")?;
            }
            self.need("(")?;
            let mut params = vec![];
            while self.tokens.get(self.i).map(String::as_str) != Some(")") {
                let mutable = self.peek() == Some("mut");
                if mutable {
                    if asynchronous {
                        errors.push(Diagnostic::at(
                            "an `async` function can't have `mut` parameters: its caller has gone on by the time they change",
                            self.location(),
                        ));
                    }
                    self.take();
                }
                let parameter_name = self.identifier("parameter name")?;
                self.need(":")?;
                let parameter_type = self.ty()?;
                params.push(Parameter {
                    name: parameter_name,
                    mutable,
                    ty: parameter_type,
                });
                if self.tokens.get(self.i).map(String::as_str) == Some(",") {
                    self.take();
                } else if self.tokens.get(self.i).map(String::as_str) != Some(")") {
                    return Err(vec![Diagnostic {
                        message: "expected `,` or `)` after parameter".into(),
                        span: Some(self.location()),
                    }]);
                }
            }
            self.need(")")?;
            if self.peek() != Some("->") {
                return Err(vec![Diagnostic::at(
                    "expected `->` and the type that the function returns, or `-> null` if it returns nothing",
                    self.location(),
                )]);
            }
            self.take();
            let mut result = self.ty()?;
            let mut body = if external {
                if self.peek() == Some("{") {
                    return Err(vec![Diagnostic::at(
                        "an external function has no body",
                        self.location(),
                    )]);
                }
                self.semicolon();
                vec![]
            } else {
                let outside = self.waits;
                self.waits |= asynchronous;
                let block = self.block();
                self.waits = outside;
                match block {
                    Ok(body) => body,
                    Err(mut block_errors) => {
                        errors.append(&mut block_errors);
                        vec![]
                    }
                }
            };
            if result == Type::Null && !external {
                body.push(Stmt::Return(Expr::Null));
            }
            let generic_names = type_params
                .iter()
                .cloned()
                .collect::<std::collections::HashSet<_>>();
            for parameter in &mut params {
                genericize_type(&mut parameter.ty, &generic_names);
            }
            genericize_type(&mut result, &generic_names);
            genericize_statements(&mut body, &generic_names);
            functions.push(Function {
                name,
                file: self.file.clone(),
                source: self.source.clone(),
                span: function_span,
                exported,
                external,
                asynchronous,
                type_params,
                params,
                result,
                body,
            });
        }
        if errors.is_empty() {
            Ok(Program {
                file: self.file.clone(),
                source: self.source.to_string(),
                imports,
                structs,
                enums,
                functions,
                constants,
                aliases,
                linked: false,
            })
        } else {
            Err(std::mem::take(errors))
        }
    }
    fn synchronize_statement(&mut self) {
        while !matches!(
            self.peek(),
            Some(";" | "let" | "return" | "if" | "while" | "for" | "stop" | "skip" | "}")
        ) && self.peek().is_some()
        {
            self.take();
        }
        if self.peek() == Some(";") {
            self.take();
        }
    }
    fn synchronize_struct_field(&mut self) {
        while !matches!(self.peek(), Some("," | "}" | "fn" | "function" | "struct"))
            && self.peek().is_some()
        {
            self.take();
        }
        if self.peek() == Some(",") {
            self.take();
        }
    }
    /// Whether a function without a name is next. That is a value, and no declaration.
    fn at_closure(&self) -> bool {
        let at = self.i + usize::from(self.peek() == Some("async"));
        let token = |at: usize| self.tokens.get(at).map(String::as_str);
        token(at) == Some("fn") && token(at + 1) == Some("(")
    }
    fn synchronize_top_level(&mut self) {
        while self.peek().is_some()
            && (self.at_closure()
                || !matches!(self.peek(), Some("async" | "fn" | "function" | "struct" | "enum" | "const" | "export" | "external")))
        {
            self.take();
        }
    }
    fn block(&mut self) -> Result<Vec<Stmt>, Vec<Diagnostic>> {
        self.need("{")?;
        let mut body = vec![];
        let mut errors = vec![];
        while self.peek() != Some("}") && self.peek().is_some() {
            match self.stmt() {
                Ok(statement) => {
                    if !ends_with_block(&statement) {
                        self.semicolon();
                    }
                    body.push(statement);
                }
                Err(mut statement_errors) => {
                    errors.append(&mut statement_errors);
                    self.synchronize_statement();
                }
            }
        }
        if let Err(mut closing_errors) = self.need("}") {
            errors.append(&mut closing_errors);
        }
        if errors.is_empty() {
            Ok(body)
        } else {
            Err(errors)
        }
    }
    /// The body of an `if`, `else`, `while` or `for`: a block, or one statement
    /// such as `if (done) return;`.
    fn body(&mut self) -> Result<Vec<Stmt>, Vec<Diagnostic>> {
        if self.peek() == Some("{") {
            return self.block();
        }
        if self.peek() == Some("let") {
            return Err(vec![Diagnostic::at(LET_AS_BODY, self.location())]);
        }
        let statement = self.stmt()?;
        if !ends_with_block(&statement) {
            self.semicolon();
        }
        Ok(vec![statement])
    }
    fn stmt(&mut self) -> Result<Stmt, Vec<Diagnostic>> {
        match self.tokens.get(self.i).map(String::as_str) {
            Some("try") => {
                self.take();
                let body = self.block()?;
                self.need("catch")?;
                self.need("(")?;
                let binding = self.identifier("catch binding")?;
                self.need(")")?;
                let catch_body = self.block()?;
                Ok(Stmt::TryCatch {
                    body,
                    binding,
                    catch_body,
                })
            }
            Some("panic") => {
                let span = self.location();
                self.take();
                Ok(Stmt::Panic {
                    value: self.expr()?,
                    span,
                })
            }
            Some("stop") => {
                self.take();
                Ok(Stmt::Stop)
            }
            Some("skip") => {
                self.take();
                Ok(Stmt::Skip)
            }
            Some("while") => {
                self.take();
                let condition = self.condition()?;
                let body = self.body()?;
                Ok(Stmt::While { condition, body })
            }
            Some("for") => {
                self.take();
                self.need("(")?;
                let after = |offset: usize| self.tokens.get(self.i + offset).map(String::as_str);
                let iterates = after(1) == Some("in") || after(1) == Some(",") && after(3) == Some("in");
                if self.peek().is_some_and(is_identifier) && iterates {
                    let mut spans = vec![self.location()];
                    let mut names = vec![self.identifier("iteration binding")?];
                    if self.peek() == Some(",") {
                        self.take();
                        spans.push(self.location());
                        names.push(self.identifier("iteration binding")?);
                    }
                    self.need("in")?;
                    let iterable = self.expr()?;
                    self.need(")")?;
                    let body = self.body()?;
                    return Ok(Stmt::ForIn {
                        names,
                        spans,
                        iterable,
                        body,
                    });
                }
                let init = self.stmt()?;
                self.need(";")?;
                let condition = self.expr()?;
                self.need(";")?;
                let step = self.stmt()?;
                self.need(")")?;
                let body = self.body()?;
                Ok(Stmt::For {
                    init: Box::new(init),
                    condition,
                    step: Box::new(step),
                    body,
                })
            }
            Some("if") => {
                self.take();
                let condition = self.condition()?;
                let then_body = self.body()?;
                let else_body = if self.peek() == Some("else") {
                    self.take();
                    if self.peek() == Some("if") {
                        vec![self.stmt()?]
                    } else {
                        self.body()?
                    }
                } else {
                    vec![]
                };
                Ok(Stmt::If {
                    condition,
                    then_body,
                    else_body,
                })
            }
            Some("let") => {
                self.take();
                let mutable = if self.tokens.get(self.i).map(String::as_str) == Some("mut") {
                    self.take();
                    true
                } else {
                    false
                };
                let span = self.location();
                let name = self.identifier("binding name")?;
                let ty = if self.tokens.get(self.i).map(String::as_str) == Some(":") {
                    self.take();
                    Some(self.ty()?)
                } else {
                    None
                };
                self.need("=")?;
                Ok(Stmt::Let {
                    name,
                    mutable,
                    ty,
                    value: self.expr()?,
                    span,
                })
            }
            Some("return") => {
                self.take();
                if matches!(self.peek(), Some(";" | "}")) {
                    return Ok(Stmt::Return(Expr::Null));
                }
                Ok(Stmt::Return(self.expr()?))
            }
            Some(_) => {
                if self.tokens.get(self.i + 1).map(String::as_str) == Some("=") {
                    let span = self.location();
                    let name = self.identifier("assignment target")?;
                    self.need("=")?;
                    return Ok(Stmt::Assign {
                        name,
                        value: self.expr()?,
                        span,
                    });
                }
                let target_span = self.location();
                let target = self.expr()?;
                let operator = match self.peek() {
                    Some("=") => None,
                    Some(operator @ ("+=" | "-=" | "*=" | "/=")) => operator.chars().next(),
                    _ => return Ok(Stmt::Expr(target)),
                };
                let span = self.location();
                self.take();
                let mut value = self.expr()?;
                if let Some(operator) = operator {
                    if !same_every_time(&target) {
                        return Err(vec![Diagnostic::at(
                            "compound assignment would evaluate its target twice",
                            span,
                        )]);
                    }
                    value = Expr::Binary(
                        Box::new(target.clone()),
                        operator,
                        Box::new(value),
                        span,
                    );
                }
                match unlocated(&target) {
                    Expr::Name(name) => Ok(Stmt::Assign {
                        name: name.clone(),
                        value,
                        span: target_span,
                    }),
                    Expr::Index { base, index, .. } => Ok(Stmt::IndexAssign {
                        base: *base.clone(),
                        index: *index.clone(),
                        value,
                    }),
                    Expr::Field { .. } if place_root(&target).is_some() => {
                        Ok(Stmt::FieldAssign { target, value })
                    }
                    _ => Err(vec![Diagnostic::at(
                        "invalid assignment target",
                        self.previous_location(),
                    )]),
                }
            }
            None => Err(vec![Diagnostic {
                message: "unexpected end".into(),
                span: Some(self.location()),
            }]),
        }
    }
    fn expr(&mut self) -> Result<Expr, Vec<Diagnostic>> {
        let start = self.location().start;
        let expression = self.conditional()?;
        let end = self.previous_location().end;
        Ok(Expr::Located(
            Box::new(expression),
            Span::new(start, end.max(start)),
        ))
    }
    /// The condition of an `if` or a `while`, which is in parentheses.
    fn condition(&mut self) -> Result<Expr, Vec<Diagnostic>> {
        let start = self.i;
        let condition = self.expr()?;
        if !self.in_parentheses(start, self.i) {
            let span = Span::new(self.spans[start].start, self.previous_location().end);
            self.missing.push(Diagnostic::at(MISSING_PARENTHESES, span));
        }
        Ok(condition)
    }
    /// Whether one pair of parentheses surrounds all of these tokens.
    fn in_parentheses(&self, start: usize, end: usize) -> bool {
        let mut depth = 0usize;
        for index in start..end {
            match self.tokens[index].as_str() {
                "(" => depth += 1,
                ")" => depth = depth.saturating_sub(1),
                _ => {}
            }
            if depth == 0 {
                return index + 1 == end && index > start;
            }
        }
        false
    }

    /// The token after `<A, B>`, if that starts at `start`, and how many types it has. Only
    /// what a type can have counts, so that `a < b) { if (c > (d` isn't one. Neither is
    /// `a < b.x, c.x > (d`, though `<one.Item, two.Item>(` would look the same.
    fn after_types(&self, start: usize) -> Option<(&str, usize)> {
        if self.tokens.get(start).map(String::as_str) != Some("<") {
            return None;
        }
        let mut angles = 1usize;
        let mut parentheses = 0usize;
        let mut types = 1;
        let mut dots = false;
        for index in start + 1..self.tokens.len() {
            match self.tokens[index].as_str() {
                "<" => angles += 1,
                ">" => angles -= 1,
                "(" => parentheses += 1,
                ")" => parentheses = parentheses.checked_sub(1)?,
                "," => types += usize::from(angles == 1 && parentheses == 0),
                "->" => {}
                "." => dots = true,
                // `map` and `fn` are names in a type, but not identifiers.
                name if name.starts_with(|first: char| first.is_ascii_alphabetic() || first == '_') => {}
                _ => return None,
            }
            if angles == 0 {
                let next = self.tokens.get(index + 1)?;
                return (!dots || types == 1 || next != "(").then_some((next.as_str(), types));
            }
        }
        None
    }

    /// Whether `<User>(` starts at this token: one type, then the arguments of a call.
    /// Two or more could also be comparisons, as in `f(a.x < b, c > (d))`, unless nothing is
    /// in the parentheses.
    fn calls_with_type(&self, start: usize) -> bool {
        match self.after_types(start) {
            Some(("(", 1)) => true,
            Some(("(", _)) => {
                let tokens = self.tokens[start..].windows(3);
                let mut calls = tokens.filter(|next| next[0] == ">" && next[1] == "(");
                calls.next().is_some_and(|next| next[2] == ")")
            }
            _ => false,
        }
    }

    /// The types in `<A, B>`.
    fn type_arguments(&mut self) -> Result<Vec<Type>, Vec<Diagnostic>> {
        self.need("<")?;
        let mut types = vec![self.ty()?];
        while self.peek() == Some(",") {
            self.take();
            types.push(self.ty()?);
        }
        self.need(">")?;
        Ok(types)
    }

    fn is_spread(&self, at: usize) -> bool {
        [at, at + 1].iter().all(|at| self.tokens.get(*at).is_some_and(|token| token == "."))
    }
    /// Takes `..Default::default()` at the end of a struct literal, and says whether it was
    /// there. Fields that are left out get their defaults anyway; this shows the reader that
    /// there are some.
    fn rest_by_default(&mut self) -> Result<bool, Vec<Diagnostic>> {
        if !self.is_spread(self.i) {
            return Ok(false);
        }
        let start = self.location();
        self.take();
        self.take();
        for expected in ["Default", "::", "default", "(", ")"] {
            if self.peek() != Some(expected) {
                return Err(vec![Diagnostic::at("only `..Default::default()` can follow the fields of a struct", start)]);
            }
            self.take();
        }
        if self.peek() == Some(",") {
            self.take();
        }
        if self.peek() != Some("}") {
            return Err(vec![Diagnostic::at("`..Default::default()` has to be the last part of a struct", start)]);
        }
        Ok(true)
    }
    fn has_generic_suffix(&self) -> bool {
        matches!(self.after_types(self.i), Some(("(" | "{" | "::" | ".", _)))
    }
    /// `condition ? then : otherwise`. Both values are full expressions, so
    /// `a ? b : c ? d : e` reads as `a ? b : (c ? d : e)`.
    fn conditional(&mut self) -> Result<Expr, Vec<Diagnostic>> {
        let start = self.location().start;
        let condition = self.logical_or()?;
        if self.peek() != Some("?") {
            return Ok(condition);
        }
        let end = self.previous_location().end;
        let condition = Expr::Located(Box::new(condition), Span::new(start, end.max(start)));
        self.take();
        let then = self.expr()?;
        self.need(":")?;
        let otherwise = self.expr()?;
        Ok(Expr::Conditional {
            condition: Box::new(condition),
            then: Box::new(then),
            otherwise: Box::new(otherwise),
        })
    }
    fn logical_or(&mut self) -> Result<Expr, Vec<Diagnostic>> {
        let mut left = self.logical_and()?;
        while self.tokens.get(self.i).map(String::as_str) == Some("||") {
            self.take();
            left = Expr::Logical(Box::new(left), "||".into(), Box::new(self.logical_and()?));
        }
        Ok(left)
    }
    fn logical_and(&mut self) -> Result<Expr, Vec<Diagnostic>> {
        let mut left = self.comparison()?;
        while self.tokens.get(self.i).map(String::as_str) == Some("&&") {
            self.take();
            left = Expr::Logical(Box::new(left), "&&".into(), Box::new(self.comparison()?));
        }
        Ok(left)
    }
    fn comparison(&mut self) -> Result<Expr, Vec<Diagnostic>> {
        let left = self.arithmetic()?;
        if matches!(
            self.tokens.get(self.i).map(String::as_str),
            Some("<") | Some(">") | Some("<=") | Some(">=") | Some("==") | Some("!=")
        ) {
            let operator = self.take().unwrap();
            return Ok(Expr::Compare(
                Box::new(left),
                operator,
                Box::new(self.arithmetic()?),
            ));
        }
        Ok(left)
    }
    fn arithmetic(&mut self) -> Result<Expr, Vec<Diagnostic>> {
        let mut left = self.multiplicative()?;
        while matches!(
            self.tokens.get(self.i).map(String::as_str),
            Some("+") | Some("-")
        ) {
            let span = self.location();
            let op = self.take().unwrap().chars().next().unwrap();
            let right = self.multiplicative()?;
            left = Expr::Binary(Box::new(left), op, Box::new(right), span);
        }
        Ok(left)
    }
    fn multiplicative(&mut self) -> Result<Expr, Vec<Diagnostic>> {
        let atom = self.atom()?;
        let mut left = self.postfix(atom)?;
        while matches!(
            self.tokens.get(self.i).map(String::as_str),
            Some("*") | Some("/")
        ) {
            let span = self.location();
            let op = self.take().unwrap().chars().next().unwrap();
            let atom = self.atom()?;
            let right = self.postfix(atom)?;
            left = Expr::Binary(Box::new(left), op, Box::new(right), span);
        }
        Ok(left)
    }
    fn postfix(&mut self, mut left: Expr) -> Result<Expr, Vec<Diagnostic>> {
        while matches!(
            self.tokens.get(self.i).map(String::as_str),
            Some(".") | Some("[")
        ) {
            if self.peek() == Some(".") {
                self.take();
                let name = self.identifier("field name")?;
                let type_arguments = if self.calls_with_type(self.i) {
                    self.type_arguments()?
                } else {
                    Vec::new()
                };
                if self.peek() == Some("(") {
                    let span = self.location();
                    self.take();
                    let mut arguments = vec![left];
                    while self.peek() != Some(")") {
                        arguments.push(self.expr()?);
                        if self.peek() == Some(",") {
                            self.take();
                        } else {
                            break;
                        }
                    }
                    self.need(")")?;
                    left = Expr::Call {
                        name,
                        method: true,
                        type_arguments,
                        arguments,
                        span,
                    };
                } else {
                    left = Expr::Field {
                        base: Box::new(left),
                        name,
                    };
                }
            } else {
                let span = self.location();
                self.take();
                let index = self.expr()?;
                self.need("]")?;
                left = Expr::Index {
                    base: Box::new(left),
                    index: Box::new(index),
                    span,
                };
            }
        }
        Ok(left)
    }
    /// The operand of a unary `!` or `-`: indexing and field access bind
    /// tighter than either, so `!found[1]` negates the element, not the tuple.
    fn unary_operand(&mut self) -> Result<Expr, Vec<Diagnostic>> {
        let atom = self.atom()?;
        self.postfix(atom)
    }
    fn atom(&mut self) -> Result<Expr, Vec<Diagnostic>> {
        let mut s = self.take().ok_or_else(|| {
            vec![Diagnostic {
                message: "expected expression".into(),
                span: Some(self.location()),
            }]
        })?;
        let span = self.previous_location();
        if matches!(s.as_str(), ")" | "}" | "," | ";" | ":" | "=" | "else") {
            return Err(vec![Diagnostic::at("expected expression", span)]);
        }
        if s == "!" {
            return Ok(Expr::Not(Box::new(self.unary_operand()?)));
        }
        if s == AWAIT {
            if !self.waits {
                self.missing.push(Diagnostic::at(MISSING_ASYNC, span));
            }
            let task = self.unary_operand()?;
            return Ok(Expr::Call {
                name: s,
                method: false,
                type_arguments: Vec::new(),
                arguments: vec![task],
                span,
            });
        }
        let asynchronous = s == "async";
        if asynchronous {
            if self.peek() != Some("fn") {
                return Err(vec![Diagnostic::at(
                    "`async` belongs before `function` or `fn`: an `async` function that is called without `await` runs beside the rest",
                    span,
                )]);
            }
            s = self.take().expect("peeked");
        }
        if s == "fn" {
            self.need("(")?;
            let mut params = Vec::new();
            while self.peek() != Some(")") {
                let name = self.identifier("parameter name")?;
                self.need(":")?;
                let ty = self.ty()?;
                params.push(Parameter {
                    name,
                    mutable: false,
                    ty,
                });
                if self.peek() == Some(",") {
                    self.take();
                } else {
                    break;
                }
            }
            self.need(")")?;
            self.need("->")?;
            let result = self.ty()?;
            let outside = self.waits;
            self.waits |= asynchronous;
            let body = match self.peek() {
                Some("{") => {
                    let mut body = self.block()?;
                    if result == Type::Null {
                        body.push(Stmt::Return(Expr::Null));
                    }
                    Expr::Block(body)
                }
                Some("=>") => {
                    self.take();
                    self.expr()?
                }
                _ => {
                    return Err(vec![Diagnostic::at(
                        "expected `=>` and a value, or a body in braces",
                        self.location(),
                    )]);
                }
            };
            self.waits = outside;
            if asynchronous {
                return Ok(async_closure(params, result, body, span));
            }
            return Ok(Expr::Closure {
                params,
                result,
                body: Box::new(body),
                span,
            });
        }
        if s == "-" {
            let number = self
                .peek()
                .is_some_and(|next| next.starts_with(|c: char| c.is_ascii_digit()));
            if !number {
                return Ok(Expr::Neg(Box::new(self.unary_operand()?)));
            }
            let fraction = self.tokens.get(self.i + 1).map(String::as_str) == Some(".");
            if fraction {
                return Ok(match self.atom()? {
                    Expr::Float(value, ty, explicit) => Expr::Float(-value, ty, explicit),
                    operand => Expr::Neg(Box::new(self.postfix(operand)?)),
                });
            }
            // The smallest integers have no positive counterpart, so the sign belongs to
            // the literal.
            s.push_str(&self.take().expect("peeked"));
        }
        if s == "(" {
            let expression = self.expr()?;
            if self.peek() == Some(",") {
                let mut elements = vec![expression];
                while self.peek() == Some(",") {
                    self.take();
                    elements.push(self.expr()?);
                }
                self.need(")")?;
                return Ok(Expr::Tuple(elements));
            }
            self.need(")")?;
            return Ok(expression);
        }
        if s == "[" {
            let mut elements = vec![];
            while self.peek() != Some("]") {
                elements.push(self.expr()?);
                if self.peek() == Some(",") {
                    self.take();
                } else {
                    break;
                }
            }
            self.need("]")?;
            return Ok(Expr::List(elements, span));
        }
        if s == "match" {
            let subject = if self.peek() == Some("(") {
                self.take();
                let subject = self.expr()?;
                self.need(")")?;
                subject
            } else {
                self.expr()?
            };
            self.need("{")?;
            let mut arms = Vec::new();
            while self.peek() != Some("}") {
                let mut values = Vec::new();
                let (enum_name, variant, binding) = if self.peek() == Some("_") {
                    self.take();
                    (None, None, None)
                } else if self.peek().is_some_and(is_plain_value) {
                    loop {
                        let place = self.location();
                        let value = self.atom()?;
                        let plain = matches!(value, Expr::Int(..) | Expr::Float(..) | Expr::Bool(_) | Expr::String(_));
                        if !plain {
                            return Err(vec![Diagnostic::at(MATCH_CASE, place)]);
                        }
                        values.push(Expr::Located(Box::new(value), place));
                        if self.peek() != Some("|") {
                            break;
                        }
                        self.take();
                    }
                    (None, None, None)
                } else {
                    let mut enum_name = self.identifier("enum name")?;
                    let mut type_arguments = Vec::new();
                    if self.peek() == Some("<") {
                        self.take();
                        type_arguments.push(self.ty()?);
                        while self.peek() == Some(",") {
                            self.take();
                            type_arguments.push(self.ty()?);
                        }
                        self.need(">")?;
                    }
                    if self.peek() == Some("::") {
                        self.take();
                        if !type_arguments.is_empty() {
                            enum_name = applied(&enum_name, &type_arguments);
                        }
                        if self.peek() != Some("=>")
                            && self.tokens.get(self.i + 1).map(String::as_str) == Some("::")
                        {
                            let namespace_enum = self.identifier("enum name")?;
                            self.need("::")?;
                            enum_name = format!("{enum_name}__{namespace_enum}");
                        }
                        let variant = self.identifier("enum variant name")?;
                        let binding = self.variant_binding()?;
                        (Some(enum_name), Some(variant), binding)
                    } else {
                        if !type_arguments.is_empty() {
                            return Err(vec![Diagnostic::at(
                                "generic enum match patterns must name a variant with `::`",
                                self.previous_location(),
                            )]);
                        }
                        let binding = self.variant_binding()?;
                        (None, Some(enum_name), binding)
                    }
                };
                self.need("=>")?;
                let body = self.expr()?;
                arms.push(MatchArm {
                    enum_name,
                    variant,
                    binding,
                    values,
                    body: Box::new(body),
                });
            }
            self.need("}")?;
            return Ok(Expr::Match {
                subject: Box::new(subject),
                arms,
            });
        }
        if s == "{" {
            let mut pairs = vec![];
            while self.peek() != Some("}") {
                // Only a struct has defaults, and the keys of one are names.
                let is_struct = pairs.iter().all(|(key, _)| matches!(unlocated(key), Expr::Name(_)));
                if is_struct && self.rest_by_default()? {
                    break;
                }
                let key = self.expr()?;
                self.need(":")?;
                let value = self.expr()?;
                pairs.push((key, value));
                if self.peek() == Some(",") {
                    self.take();
                } else {
                    break;
                }
            }
            self.need("}")?;
            return Ok(Expr::Map(pairs, span));
        }
        if s == "true" {
            return Ok(Expr::Bool(true));
        }
        if s == "false" {
            return Ok(Expr::Bool(false));
        }
        if s == "null" {
            return Ok(Expr::Null);
        }
        if s.starts_with('"') && s.ends_with('"') && s.len() >= 2 {
            let value = &s[1..s.len() - 1];
            // Escapes are processed below, so byte offsets in `value` are
            // offsets in the source, one past the opening quote.
            let value_start = span.start + 1;
            let mut characters = value.char_indices().peekable();
            let mut text = String::new();
            let mut parts = Vec::new();
            let mut interpolated = false;
            while let Some((index, character)) = characters.next() {
                match character {
                    '\\' => {
                        let Some((_, escaped)) = characters.next() else {
                            return Err(vec![Diagnostic::at("incomplete string escape", span)]);
                        };
                        let Some(character) = escaped_character(escaped) else {
                            return Err(vec![Diagnostic::at("unsupported string escape", span)]);
                        };
                        text.push(character);
                    }
                    '{' if characters.peek().map(|(_, next)| *next) == Some('{') => {
                        characters.next();
                        text.push('{');
                    }
                    '{' => {
                        interpolated = true;
                        if !text.is_empty() {
                            parts.push(InterpolationPart::Text(std::mem::take(&mut text)));
                        }
                        let start = index + 1;
                        let mut depth = 0;
                        let mut end = None;
                        for (position, character) in characters.by_ref() {
                            match character {
                                '{' => depth += 1,
                                '}' if depth == 0 => {
                                    end = Some(position);
                                    break;
                                }
                                '}' => depth -= 1,
                                _ => {}
                            }
                        }
                        let Some(end) = end else {
                            return Err(vec![Diagnostic::at("unclosed interpolation", span)]);
                        };
                        let inner = &value[start..end];
                        let inner_span = Span::new(value_start + start, value_start + end);
                        if inner.trim().is_empty() {
                            return Err(vec![Diagnostic::at(
                                "interpolation expects an expression",
                                inner_span,
                            )]);
                        }
                        parts.push(InterpolationPart::Expr(
                            self.interpolated_expression(inner, value_start + start)?,
                        ));
                    }
                    '}' if characters.peek().map(|(_, next)| *next) == Some('}') => {
                        characters.next();
                        text.push('}');
                    }
                    character => text.push(character),
                }
            }
            if !interpolated {
                return Ok(Expr::String(text));
            }
            if !text.is_empty() {
                parts.push(InterpolationPart::Text(text));
            }
            return Ok(Expr::Interpolated(parts, span));
        }
        if s.starts_with('\'') {
            return character_literal(&s, span);
        }
        if matches!(s.as_str(), "i32" | "i64") && self.peek() != Some("(") {
            return Ok(Expr::Name(s));
        }
        if self.peek() == Some(".")
            && s.chars().all(|c| c.is_ascii_digit())
            && let Some(fraction) = self.tokens.get(self.i + 1)
            && let (digits, suffix) = float_suffix(fraction)
            && !digits.is_empty()
            && digits.chars().all(|c| c.is_ascii_digit())
        {
            let literal = format!("{s}.{digits}");
            self.take();
            self.take();
            return float_literal(&literal, suffix, span);
        }
        if let Some(literal) = number_literal(&s, span) {
            return literal;
        }
        if s.strip_prefix('-')
            .unwrap_or(&s)
            .chars()
            .next()
            .is_some_and(|character| character.is_ascii_digit())
        {
            return Err(vec![Diagnostic::at("invalid numeric literal", span)]);
        }
        if !is_identifier(&s) && !(s == "i32" && self.peek() == Some("(")) {
            return Err(vec![Diagnostic::at("invalid identifier", span)]);
        }
        let mut s = s;
        if self.has_generic_suffix() {
            let arguments = self.type_arguments()?;
            if self.peek() == Some("(") {
                return self.call(s, arguments);
            }
            s = applied(&s, &arguments);
        }
        if self.tokens.get(self.i).map(String::as_str) == Some(".")
            && self.tokens.get(self.i + 2).map(String::as_str) == Some("{")
            && self.tokens.get(self.i + 4).map(String::as_str) == Some(":")
        {
            self.take();
            let member = self.identifier("struct name")?;
            s = format!("{s}__{member}");
        }
        if self.tokens.get(self.i).map(String::as_str) == Some("::")
            && self.tokens.get(self.i + 2).map(String::as_str) == Some("::")
        {
            self.take();
            let enumeration = self.identifier("enum name")?;
            self.type_member(format!("{s}__{enumeration}"))
        } else if self.peek() == Some("::") {
            self.type_member(s)
        } else if self.has_generic_suffix() {
            self.take();
            let mut arguments = vec![self.ty()?];
            while self.peek() == Some(",") {
                self.take();
                arguments.push(self.ty()?);
            }
            self.need(">")?;
            let specialized = applied(&s, &arguments);
            if self.peek() == Some("::") {
                self.type_member(specialized)
            } else if self.peek() == Some("{") {
                self.take();
                let mut fields = vec![];
                while self.peek() != Some("}") {
                    if self.rest_by_default()? {
                        break;
                    }
                    let field = self.identifier("field name")?;
                    self.need(":")?;
                    let value = self.expr()?;
                    fields.push((field, value));
                    if self.peek() == Some(",") {
                        self.take();
                    }
                }
                self.need("}")?;
                Ok(Expr::StructLiteral {
                    name: specialized,
                    fields,
                })
            } else {
                Ok(Expr::Name(specialized))
            }
        } else if self.tokens.get(self.i).map(String::as_str) == Some("{")
            && (self.tokens.get(self.i + 2).map(String::as_str) == Some(":")
                // `Name {}` builds a struct from its defaults. Only a
                // capitalised name counts, since a condition such as
                // `if ready {}` is followed by an empty block.
                || (self.tokens.get(self.i + 1).map(String::as_str) == Some("}") || self.is_spread(self.i + 1))
                    && s.starts_with(|first: char| first.is_ascii_uppercase()))
        {
            self.take();
            let mut fields = vec![];
            while self.tokens.get(self.i).map(String::as_str) != Some("}") {
                if self.rest_by_default()? {
                    break;
                }
                let field = self.identifier("field name")?;
                self.need(":")?;
                let value = self.expr()?;
                fields.push((field, value));
                if self.tokens.get(self.i).map(String::as_str) == Some(",") {
                    self.take();
                }
            }
            self.need("}")?;
            Ok(Expr::StructLiteral { name: s, fields })
        } else if self.tokens.get(self.i).map(String::as_str) == Some(".")
            && (self.tokens.get(self.i + 2).map(String::as_str) == Some("(")
                || self.calls_with_type(self.i + 2))
        {
            self.take();
            let member = self.identifier("module member")?;
            let type_arguments = if self.peek() == Some("<") {
                self.type_arguments()?
            } else {
                Vec::new()
            };
            let mut call = self.call(member, type_arguments)?;
            if let Expr::Call { method, arguments, .. } = &mut call {
                *method = true;
                arguments.insert(0, Expr::Located(Box::new(Expr::Name(s)), span));
            }
            Ok(call)
        } else if s == "raw" && self.peek() == Some("(") {
            self.need("(")?;
            let value = self.take().unwrap_or_default();
            if !value.starts_with('"') || self.peek() != Some(")") {
                return Err(vec![Diagnostic::at(
                    "`raw` takes one text in quotes, and nothing else",
                    self.previous_location(),
                )]);
            }
            self.need(")")?;
            Ok(Expr::String(value[1..value.len() - 1].to_owned()))
        } else if s == "bytes" && self.peek() == Some("(") {
            let call = self.call(s, Vec::new())?;
            // A text without values in it becomes bytes here, and others when the program runs.
            if let Expr::Call { arguments, span, .. } = &call
                && let [argument] = arguments.as_slice()
                && let Expr::String(text) = unlocated(argument)
            {
                return Ok(Expr::Bytes(text.clone(), *span));
            }
            Ok(call)
        } else if self.tokens.get(self.i).map(String::as_str) == Some("(") {
            self.call(s, Vec::new())
        } else {
            Ok(Expr::Name(s))
        }
    }
    fn call(&mut self, name: String, type_arguments: Vec<Type>) -> Result<Expr, Vec<Diagnostic>> {
        let span = self.location();
        self.need("(")?;
        let mut arguments = vec![];
        while self.tokens.get(self.i).map(String::as_str) != Some(")") {
            arguments.push(self.expr()?);
            if self.tokens.get(self.i).map(String::as_str) == Some(",") {
                self.take();
            } else if self.tokens.get(self.i).map(String::as_str) != Some(")") {
                return Err(vec![Diagnostic {
                    message: "expected `,` or `)` after argument".into(),
                    span: Some(self.location()),
                }]);
            }
        }
        self.need(")")?;
        Ok(Expr::Call {
            name,
            method: false,
            type_arguments,
            arguments,
            span,
        })
    }
}

/// The type arguments in the name of a type.
fn genericize_name(name: &mut String, names: &std::collections::HashSet<String>) {
    change_arguments(name, |ty| genericize_type(ty, names));
}

fn genericize_type(ty: &mut Type, names: &std::collections::HashSet<String>) {
    match ty {
        Type::Named(name) if names.contains(name) => *ty = Type::Generic(name.clone()),
        Type::Named(name) => genericize_name(name, names),
        Type::List(inner) | Type::Task(inner) => genericize_type(inner, names),
        Type::Map(key, value) => {
            genericize_type(key, names);
            genericize_type(value, names);
        }
        Type::Tuple(items) => {
            for item in items {
                genericize_type(item, names);
            }
        }
        Type::Function(params, result) => {
            for item in params {
                genericize_type(item, names);
            }
            genericize_type(result, names);
        }
        _ => {}
    }
}

fn genericize_statements(statements: &mut [Stmt], names: &std::collections::HashSet<String>) {
    for statement in statements {
        match statement {
            Stmt::While { condition, body } => {
                genericize_expr(condition, names);
                genericize_statements(body, names);
            }
            Stmt::For {
                init,
                condition,
                step,
                body,
            } => {
                genericize_statements(std::slice::from_mut(init), names);
                genericize_expr(condition, names);
                genericize_statements(std::slice::from_mut(step), names);
                genericize_statements(body, names);
            }
            Stmt::ForIn { iterable, body, .. } => {
                genericize_expr(iterable, names);
                genericize_statements(body, names);
            }
            Stmt::If {
                condition,
                then_body,
                else_body,
            } => {
                genericize_expr(condition, names);
                genericize_statements(then_body, names);
                genericize_statements(else_body, names);
            }
            Stmt::Let { ty, value, .. } => {
                if let Some(ty) = ty {
                    genericize_type(ty, names);
                }
                genericize_expr(value, names);
            }
            Stmt::Assign { value, .. } => genericize_expr(value, names),
            Stmt::IndexAssign { base, index, value } => {
                genericize_expr(base, names);
                genericize_expr(index, names);
                genericize_expr(value, names);
            }
            Stmt::FieldAssign { target, value } => {
                genericize_expr(target, names);
                genericize_expr(value, names);
            }
            Stmt::Return(value) | Stmt::Expr(value) => genericize_expr(value, names),
            Stmt::Panic { value, .. } => genericize_expr(value, names),
            Stmt::TryCatch {
                body, catch_body, ..
            } => {
                genericize_statements(body, names);
                genericize_statements(catch_body, names);
            }
            Stmt::Stop | Stmt::Skip => {}
        }
    }
}

fn genericize_expr(expression: &mut Expr, names: &std::collections::HashSet<String>) {
    match expression {
        Expr::Located(inner, _) => genericize_expr(inner, names),
        Expr::Interpolated(parts, _) => {
            for part in parts {
                if let InterpolationPart::Expr(inner) = part {
                    genericize_expr(inner, names);
                }
            }
        }
        Expr::Closure {
            params,
            result,
            body,
            ..
        } => {
            for parameter in params {
                genericize_type(&mut parameter.ty, names);
            }
            genericize_type(result, names);
            genericize_expr(body, names);
        }
        Expr::Block(statements) => genericize_statements(statements, names),
        Expr::Call {
            type_arguments,
            arguments,
            ..
        } => {
            for ty in type_arguments {
                genericize_type(ty, names);
            }
            for argument in arguments {
                genericize_expr(argument, names);
            }
        }
        Expr::Tuple(arguments) | Expr::List(arguments, _) => {
            for argument in arguments {
                genericize_expr(argument, names);
            }
        }
        Expr::Map(items, _) => {
            for (key, value) in items {
                genericize_expr(key, names);
                genericize_expr(value, names);
            }
        }
        Expr::EnumVariant { enum_name, arguments, .. } => {
            genericize_name(enum_name, names);
            for argument in arguments {
                genericize_expr(argument, names);
            }
        }
        Expr::Match { subject, arms } => {
            genericize_expr(subject, names);
            for arm in arms {
                if let Some(enum_name) = &mut arm.enum_name {
                    genericize_name(enum_name, names);
                }
                genericize_expr(&mut arm.body, names);
            }
        }
        Expr::StructLiteral { name, fields } => {
            genericize_name(name, names);
            for (_, value) in fields {
                genericize_expr(value, names);
            }
        }
        Expr::Field { base, .. } => genericize_expr(base, names),
        Expr::Index { base, index, .. } => {
            genericize_expr(base, names);
            genericize_expr(index, names);
        }
        Expr::Conditional { condition, then, otherwise } => {
            genericize_expr(condition, names);
            genericize_expr(then, names);
            genericize_expr(otherwise, names);
        }
        Expr::Neg(value) | Expr::Not(value) => genericize_expr(value, names),
        Expr::Logical(left, _, right)
        | Expr::Compare(left, _, right)
        | Expr::Binary(left, _, right, _) => {
            genericize_expr(left, names);
            genericize_expr(right, names);
        }
        _ => {}
    }
}

/// The `f32` or `f64` that the digits of a number end with, if any, and the digits.
fn float_suffix(text: &str) -> (&str, Option<Type>) {
    for (name, ty) in [("f32", Type::F32), ("f64", Type::F64)] {
        if let Some(digits) = text.strip_suffix(name) {
            return (digits, Some(ty));
        }
    }
    (text, None)
}

fn float_literal(digits: &str, suffix: Option<Type>, span: Span) -> Result<Expr, Vec<Diagnostic>> {
    let value = digits.parse::<f64>().map_err(|_| vec![Diagnostic::at("invalid float literal", span)])?;
    if suffix == Some(Type::F32) && value.is_finite() && !(value as f32).is_finite() {
        return Err(vec![Diagnostic::at("f32 literal out of range", span)]);
    }
    let explicit = suffix.is_some();
    Ok(Expr::Float(value, suffix.unwrap_or(Type::F64), explicit))
}

/// A number written without a `.`: `7`, `-1`, `255u8`, `0xff`, `0b101i64` or `2f32`. None
/// if `text` does not start like a number.
fn number_literal(text: &str, span: Span) -> Option<Result<Expr, Vec<Diagnostic>>> {
    let (negative, unsigned) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text),
    };
    if !unsigned.starts_with(|c: char| c.is_ascii_digit()) {
        return None;
    }
    let invalid = || Some(Err(vec![Diagnostic::at("invalid numeric literal", span)]));
    let (radix, body) = match (unsigned.strip_prefix("0x"), unsigned.strip_prefix("0b")) {
        (Some(digits), _) => (16, digits),
        (_, Some(digits)) => (2, digits),
        _ => (10, unsigned),
    };
    if radix == 10
        && let (digits, Some(ty)) = float_suffix(body)
    {
        if digits.is_empty() || !digits.chars().all(|c| c.is_ascii_digit()) {
            return invalid();
        }
        let sign = if negative { "-" } else { "" };
        return Some(float_literal(&format!("{sign}{digits}"), Some(ty), span));
    }
    let integers = NUMBER_TYPES.iter().filter(|(_, ty)| ty.is_integer());
    let suffixed = integers.filter_map(|(name, ty)| Some((body.strip_suffix(name)?, ty.clone()))).next();
    let (digits, suffix) = match suffixed {
        Some((digits, ty)) => (digits, Some(ty)),
        None => (body, None),
    };
    if digits.is_empty() || !digits.chars().all(|c| c.is_digit(radix)) {
        return invalid();
    }
    let out_of_range = |ty: &Type| {
        let name = ty.scalar_name().unwrap_or("integer");
        Some(Err(vec![Diagnostic::at(format!("{name} integer literal out of range"), span)]))
    };
    let Ok(magnitude) = u128::from_str_radix(digits, radix) else {
        return out_of_range(suffix.as_ref().unwrap_or(&Type::U128));
    };
    // Above the largest `i128` only a `u128` is left, and it is kept as its bits.
    let (value, natural) = if negative {
        if magnitude > i128::MAX as u128 + 1 {
            return out_of_range(suffix.as_ref().unwrap_or(&Type::I128));
        }
        ((magnitude as i128).wrapping_neg(), Type::I128)
    } else if magnitude > i128::MAX as u128 {
        (magnitude as i128, Type::U128)
    } else {
        (magnitude as i128, Type::I128)
    };
    if let Some(ty) = suffix {
        if !literal_fits(value, &natural, &ty) {
            return out_of_range(&ty);
        }
        return Some(Ok(Expr::Int(value, ty, true)));
    }
    // Without a suffix it is the first of these that holds it, until the checker finds
    // that its place needs another integer type.
    let ty = [Type::I32, Type::I64, Type::I128, Type::U128]
        .into_iter()
        .find(|ty| literal_fits(value, &natural, ty))
        .expect("a u128 holds any magnitude");
    Some(Ok(Expr::Int(value, ty, false)))
}

/// A `char` such as `'a'`, `'\n'` or `'\u{1F525}'`.
fn character_literal(text: &str, span: Span) -> Result<Expr, Vec<Diagnostic>> {
    let wrong = |message: &str| Err(vec![Diagnostic::at(message, span)]);
    let Some(inside) = text.strip_prefix('\'').and_then(|rest| rest.strip_suffix('\'')).filter(|_| text.len() >= 2)
    else {
        return wrong("a char is not closed: write it as in `'a'`");
    };
    let mut characters = inside.chars();
    let character = match (characters.next(), characters.next()) {
        (None, _) => return wrong("a char holds one character, and this one is empty"),
        (Some('\\'), Some('u')) => {
            let digits = characters.as_str().strip_prefix('{').and_then(|rest| rest.strip_suffix('}'));
            let code = digits.and_then(|digits| u32::from_str_radix(digits, 16).ok());
            let Some(character) = code.and_then(char::from_u32) else {
                return wrong("a Unicode escape is written `'\\u{1F525}'`, with the number of a character");
            };
            return Ok(Expr::Int(character as i128, Type::Char, true));
        }
        (Some('\\'), Some('\'')) => '\'',
        (Some('\\'), Some(escaped)) => match escaped_character(escaped).filter(|_| !matches!(escaped, '{' | '}')) {
            Some(character) => character,
            None => return wrong("unsupported char escape"),
        },
        (Some('\\'), None) => return wrong("incomplete char escape"),
        (Some(character), following) => {
            if following.is_some() {
                return wrong("a char holds one character: use a string for more, as in `\"ab\"`");
            }
            return Ok(Expr::Int(character as i128, Type::Char, true));
        }
    };
    if characters.next().is_some() {
        return wrong("a char holds one character: use a string for more, as in `\"ab\"`");
    }
    Ok(Expr::Int(character as i128, Type::Char, true))
}

fn is_identifier(name: &str) -> bool {
    let mut characters = name.chars();
    matches!(characters.next(), Some(character) if character.is_ascii_alphabetic() || character == '_')
        && characters.all(|character| character.is_ascii_alphanumeric() || "_$~@".contains(character))
        && !matches!(
            name,
            "fn" | "async"
                | "await"
                | "struct"
                | "let"
                | "mut"
                | "return"
                | "if"
                | "else"
                | "while"
                | "true"
                | "false"
                | "i32"
                | "bool"
        )
}
