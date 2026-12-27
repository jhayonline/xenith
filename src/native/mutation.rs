//! `mut` parameters. A function may change them, and the caller's variables change too:
//!
//! ```text
//! function move(mut body: Body, seconds: float) -> null { body.x += body.speed * seconds }
//! move(player, 0.5)
//! ```
//!
//! The function works on its own copy and hands it back when it returns. Code generation
//! never sees any of this: `write_back` turns the call above into
//! `player = move(player, 0.5)`, with a tuple when there is more than one value to return.

use super::check::{FunctionSignature, TypedProgram, children_mut, visit_exprs_post_mut};
use super::syntax::{
    Diagnostic, Expr, Function, Program, Span, Stmt, Type, expression_span, place_root,
    same_every_time, unlocated,
};
use std::collections::{HashMap, HashSet};

/// What callers need to know about a function with `mut` parameters.
#[derive(Clone)]
struct Mutating {
    parameters: Vec<bool>,
    returns_value: bool,
}

impl Mutating {
    fn count(&self) -> usize {
        self.parameters.iter().filter(|mutable| **mutable).count()
    }

    fn is_tuple(&self) -> bool {
        self.count() + usize::from(self.returns_value) > 1
    }
}

struct Functions {
    all: HashSet<String>,
    mutating: HashMap<String, Mutating>,
}

impl Functions {
    fn new(functions: &[Function]) -> Self {
        let mutating = functions
            .iter()
            .filter(|function| function.params.iter().any(|parameter| parameter.mutable))
            .map(|function| {
                let mutating = Mutating {
                    parameters: function.params.iter().map(|p| p.mutable).collect(),
                    returns_value: function.result != Type::Null,
                };
                (function.name.clone(), mutating)
            })
            .collect();
        Self {
            all: functions.iter().map(|function| function.name.clone()).collect(),
            mutating,
        }
    }

    /// The function with `mut` parameters that a call reaches, and the receiver when it
    /// is written as `receiver.function()`.
    fn called<'a>(&self, name: &'a str) -> Option<(&'a str, Option<&'a str>, &Mutating)> {
        if self.all.contains(name) {
            return Some((name, None, self.mutating.get(name)?));
        }
        let (receiver, method) = name.split_once("__")?;
        Some((method, Some(receiver), self.mutating.get(method)?))
    }

    fn call(&self, expression: &Expr) -> Option<Call> {
        let Expr::Call { name, arguments, span, .. } = unlocated(expression) else {
            return None;
        };
        let (name, receiver, mutating) = self.called(name)?;
        Some(Call {
            name: name.to_owned(),
            arguments: receiver
                .map(|receiver| Expr::Name(receiver.to_owned()))
                .into_iter()
                .chain(arguments.iter().cloned())
                .collect(),
            span: *span,
            mutating: mutating.clone(),
        })
    }
}

/// A call to a function with `mut` parameters.
struct Call {
    name: String,
    arguments: Vec<Expr>,
    span: Span,
    mutating: Mutating,
}

impl Call {
    fn changed(&self) -> Vec<Expr> {
        self.arguments
            .iter()
            .zip(&self.mutating.parameters)
            .filter(|(_, mutable)| **mutable)
            .map(|(argument, _)| argument.clone())
            .collect()
    }
}

/// Reports calls that can't write their results back. Expects a program whose types are
/// right, and the addresses of the indexes into tuples. Each problem comes with the file
/// it is in. Changes nothing.
pub fn check(program: &mut Program, tuple_indexes: &HashSet<usize>) -> Vec<(Diagnostic, String)> {
    let functions = Functions::new(&program.functions);
    if functions.mutating.is_empty() {
        return Vec::new();
    }
    let mut problems = Vec::new();
    for function in &mut program.functions {
        let mut checker = Checker {
            functions: &functions,
            tuple_indexes,
            errors: Vec::new(),
        };
        let names = function
            .params
            .iter()
            .map(|parameter| (parameter.name.clone(), parameter.mutable))
            .collect();
        checker.block(&mut function.body, names);
        problems.extend(
            checker
                .errors
                .into_iter()
                .map(|error| (error, function.file.clone())),
        );
    }
    problems
}

struct Checker<'a> {
    functions: &'a Functions,
    tuple_indexes: &'a HashSet<usize>,
    errors: Vec<Diagnostic>,
}

/// Whether each visible variable can change.
type Names = HashMap<String, bool>;

impl Checker<'_> {
    fn block(&mut self, statements: &mut [Stmt], mut names: Names) {
        for statement in statements {
            match statement {
                Stmt::Stop | Stmt::Skip => {}
                Stmt::Let { name, mutable, value, .. } => {
                    self.statement_value(value, &names);
                    names.insert(name.clone(), *mutable);
                }
                Stmt::Assign { value, .. } | Stmt::Return(value) | Stmt::Expr(value) => {
                    self.statement_value(value, &names);
                }
                Stmt::IndexAssign { base, index, value } => {
                    self.nested(base, &names);
                    self.nested(index, &names);
                    self.statement_value(value, &names);
                }
                Stmt::FieldAssign { target, value } => {
                    self.nested(target, &names);
                    self.statement_value(value, &names);
                }
                Stmt::Panic { value, .. } => self.nested(value, &names),
                Stmt::While { condition, body } => {
                    self.nested(condition, &names);
                    self.block(body, names.clone());
                }
                Stmt::If { condition, then_body, else_body } => {
                    self.nested(condition, &names);
                    self.block(then_body, names.clone());
                    self.block(else_body, names.clone());
                }
                Stmt::For { init, condition, step, body } => {
                    let mut inside = names.clone();
                    if let Stmt::Let { name, mutable, value, .. } = &mut **init {
                        self.nested(value, &names);
                        inside.insert(name.clone(), *mutable);
                    }
                    self.nested(condition, &inside);
                    if let Stmt::Assign { value, .. } = &mut **step {
                        self.nested(value, &inside);
                    }
                    self.block(body, inside);
                }
                Stmt::ForIn { names: bindings, iterable, body } => {
                    self.nested(iterable, &names);
                    let mut inside = names.clone();
                    inside.extend(bindings.iter().map(|name| (name.clone(), false)));
                    self.block(body, inside);
                }
                Stmt::TryCatch { body, binding, catch_body } => {
                    self.block(body, names.clone());
                    let mut inside = names.clone();
                    inside.insert(binding.clone(), false);
                    self.block(catch_body, inside);
                }
            }
        }
    }

    /// The whole value of a statement, the one place where such a call is allowed.
    fn statement_value(&mut self, expression: &mut Expr, names: &Names) {
        let Some(call) = self.functions.call(expression) else {
            return self.nested(expression, names);
        };
        // Looks at the arguments themselves, since copies have other addresses.
        let Expr::Call { arguments, .. } = unlocated_mut(expression) else {
            unreachable!("a call")
        };
        let without_receiver = call.arguments.len() - arguments.len();
        let parameters = &call.mutating.parameters[without_receiver..];
        for (argument, mutable) in arguments.iter_mut().zip(parameters) {
            self.nested(argument, names);
            if *mutable && self.in_tuple(argument) {
                self.error(TUPLE.into(), expression_span(argument).or(Some(call.span)));
            }
        }
        let changed = call.changed();
        for argument in &changed {
            let span = expression_span(argument).or(Some(call.span));
            match place_root(argument) {
                Some(root) if is_place(argument) => {
                    if !names.get(root).copied().unwrap_or(false) {
                        self.error(format!("immutable binding `{root}`"), span);
                    }
                }
                _ => self.error(
                    format!("`{}` changes this argument, so it must be a variable", call.name),
                    span,
                ),
            }
        }
        for (index, argument) in changed.iter().enumerate() {
            if changed[..index].iter().any(|other| overlap(other, argument)) {
                let root = place_root(argument).unwrap_or_default();
                let message = format!("`{}` would change `{root}` twice in one call", call.name);
                self.error(message, Some(call.span));
            }
        }
    }

    fn nested(&mut self, mut expression: &mut Expr, names: &Names) {
        let span = expression_span(expression);
        expression = unlocated_mut(expression);
        if let Some(call) = self.functions.call(expression) {
            let message = format!(
                "`{}` changes its arguments, so call it in a statement of its own",
                call.name
            );
            self.error(message, Some(call.span));
        }
        if let Expr::Name(name) = &*expression {
            if !names.contains_key(name) && self.functions.mutating.contains_key(name) {
                let message =
                    format!("`{name}` changes its arguments, so it can't be used as a value");
                self.error(message, span);
                return;
            }
        }
        if let Expr::Closure { params, body, .. } = expression
            && let Expr::Block(statements) = &mut **body
        {
            let mut inside = names.clone();
            inside.extend(params.iter().map(|parameter| (parameter.name.clone(), false)));
            return self.block(statements, inside);
        }
        for child in children_mut(expression) {
            self.nested(child, names);
        }
    }

    fn in_tuple(&self, place: &Expr) -> bool {
        let place = unlocated(place);
        self.tuple_indexes.contains(&(place as *const Expr as usize))
            || match place {
                Expr::Field { base, .. } | Expr::Index { base, .. } => self.in_tuple(base),
                _ => false,
            }
    }

    fn error(&mut self, message: String, span: Option<Span>) {
        self.errors.push(Diagnostic { message, span });
    }
}

const TUPLE: &str = "tuple elements cannot be changed";

fn unlocated_mut(expression: &mut Expr) -> &mut Expr {
    match expression {
        Expr::Located(inner, _) => unlocated_mut(inner),
        expression => expression,
    }
}

/// Whether the expression can be assigned to. Its indexes are evaluated twice: to read
/// the argument and to write it back.
fn is_place(expression: &Expr) -> bool {
    match unlocated(expression) {
        Expr::Name(_) => true,
        Expr::Field { base, .. } => is_place(base),
        Expr::Index { base, index, .. } => is_place(base) && same_every_time(index),
        _ => false,
    }
}

/// Whether two places are surely the same, or one is inside the other.
fn overlap(left: &Expr, right: &Expr) -> bool {
    let (left, right) = (steps(left), steps(right));
    left.iter().zip(&right).all(|(left, right)| left.is_some() && left == right)
}

fn steps(place: &Expr) -> Vec<Option<String>> {
    match unlocated(place) {
        Expr::Name(name) => vec![Some(name.clone())],
        Expr::Field { base, name } => {
            let mut steps = steps(base);
            steps.push(Some(format!(".{name}")));
            steps
        }
        Expr::Index { base, index, .. } => {
            let mut steps = steps(base);
            steps.push(match unlocated(index) {
                Expr::Name(name) => Some(format!("[{name}]")),
                Expr::Int(value, ..) => Some(format!("[{value}]")),
                _ => None,
            });
            steps
        }
        _ => vec![None],
    }
}

/// Rewrites `mut` parameters as return values. Variables must have unique names.
pub fn write_back(program: &mut TypedProgram) {
    let functions = Functions::new(&program.0.functions);
    if functions.mutating.is_empty() {
        return;
    }
    for function in &mut program.0.functions {
        let changed: Vec<Parameter> = function
            .params
            .iter()
            .filter(|parameter| parameter.mutable)
            .map(|parameter| (parameter.name.clone(), parameter.ty.clone()))
            .collect();
        // What a closure returns isn't what the function around it does.
        let mut writer = Writer {
            functions: &functions,
            returned: Vec::new(),
            returns_value: true,
            temporaries: 0,
        };
        visit_exprs_post_mut(&mut function.body, &mut |expression| {
            if let Expr::Block(statements) = expression {
                *statements = writer.block(std::mem::take(statements));
            }
        });
        writer.returned = changed.iter().map(|(name, _)| name.clone()).collect();
        writer.returns_value = function.result != Type::Null;
        function.body = writer.block(std::mem::take(&mut function.body));
        if changed.is_empty() {
            continue;
        }
        let mut results: Vec<Type> = Vec::new();
        if function.result != Type::Null {
            results.push(function.result.clone());
        }
        results.extend(changed.into_iter().map(|(_, ty)| ty));
        function.result = if results.len() == 1 {
            results.remove(0)
        } else {
            Type::Tuple(results)
        };
        program.1.insert(
            function.name.clone(),
            FunctionSignature {
                parameters: function.params.iter().map(|p| p.ty.clone()).collect(),
                result: function.result.clone(),
            },
        );
    }
}

type Parameter = (String, Type);

struct Writer<'a> {
    functions: &'a Functions,
    /// The `mut` parameters of the function being rewritten.
    returned: Vec<String>,
    returns_value: bool,
    temporaries: usize,
}

impl Writer<'_> {
    fn block(&mut self, statements: Vec<Stmt>) -> Vec<Stmt> {
        let mut out = Vec::with_capacity(statements.len());
        for statement in statements {
            self.statement(statement, &mut out);
        }
        out
    }

    fn statement(&mut self, statement: Stmt, out: &mut Vec<Stmt>) {
        let statement = match statement {
            Stmt::Let { name, mutable, ty, value } => {
                let value = self.call(value, out);
                Stmt::Let { name, mutable, ty, value }
            }
            Stmt::Assign { name, value, span } => {
                let value = self.call(value, out);
                Stmt::Assign { name, value, span }
            }
            Stmt::IndexAssign { base, index, value } => {
                let value = self.call(value, out);
                Stmt::IndexAssign { base, index, value }
            }
            Stmt::FieldAssign { target, value } => {
                let value = self.call(value, out);
                Stmt::FieldAssign { target, value }
            }
            Stmt::Expr(value) if self.functions.call(&value).is_some() => {
                self.call(value, out);
                return;
            }
            Stmt::Return(value) => {
                let value = self.call(value, out);
                self.returning(value, out)
            }
            Stmt::While { condition, body } => Stmt::While {
                condition,
                body: self.block(body),
            },
            Stmt::If { condition, then_body, else_body } => Stmt::If {
                condition,
                then_body: self.block(then_body),
                else_body: self.block(else_body),
            },
            Stmt::For { init, condition, step, body } => Stmt::For {
                init,
                condition,
                step,
                body: self.block(body),
            },
            Stmt::ForIn { names, iterable, body } => Stmt::ForIn {
                names,
                iterable,
                body: self.block(body),
            },
            Stmt::TryCatch { body, binding, catch_body } => Stmt::TryCatch {
                body: self.block(body),
                binding,
                catch_body: self.block(catch_body),
            },
            other => other,
        };
        out.push(statement);
    }

    /// Makes a call with `mut` parameters and writes their new values back. Returns what
    /// is left of the expression: the value the function returned.
    fn call(&mut self, expression: Expr, out: &mut Vec<Stmt>) -> Expr {
        let Some(call) = self.functions.call(&expression) else {
            return expression;
        };
        let changed = call.changed();
        let result = Expr::Call {
            name: call.name,
            type_arguments: Vec::new(),
            arguments: call.arguments,
            span: call.span,
        };
        if !call.mutating.is_tuple() {
            out.extend(changed.into_iter().map(|place| assign(place, result.clone())));
            return Expr::Null;
        }
        self.temporaries += 1;
        // `@` can't be part of a name in source code.
        let temporary = format!("@{}", self.temporaries);
        out.push(Stmt::Let {
            name: temporary.clone(),
            mutable: false,
            ty: None,
            value: result,
        });
        let element = |index: usize| Expr::Index {
            base: Box::new(Expr::Name(temporary.clone())),
            index: Box::new(Expr::Int(index as i64, Type::I32, false)),
            span: call.span,
        };
        let first = usize::from(call.mutating.returns_value);
        for (index, place) in changed.into_iter().enumerate() {
            out.push(assign(place, element(first + index)));
        }
        if call.mutating.returns_value {
            element(0)
        } else {
            Expr::Null
        }
    }

    fn returning(&self, value: Expr, out: &mut Vec<Stmt>) -> Stmt {
        if self.returned.is_empty() {
            return Stmt::Return(value);
        }
        let mut results = Vec::new();
        if self.returns_value {
            results.push(value);
        } else if !matches!(unlocated(&value), Expr::Null) {
            out.push(Stmt::Expr(value));
        }
        results.extend(self.returned.iter().cloned().map(Expr::Name));
        Stmt::Return(if results.len() == 1 {
            results.remove(0)
        } else {
            Expr::Tuple(results)
        })
    }
}

fn assign(place: Expr, value: Expr) -> Stmt {
    assign_at(place, value, Span::new(0, 0))
}

fn assign_at(place: Expr, value: Expr, span: Span) -> Stmt {
    match place {
        Expr::Located(place, span) => assign_at(*place, value, span),
        Expr::Name(name) => Stmt::Assign { name, value, span },
        Expr::Index { base, index, .. } => Stmt::IndexAssign {
            base: *base,
            index: *index,
            value,
        },
        target => Stmt::FieldAssign { target, value },
    }
}
