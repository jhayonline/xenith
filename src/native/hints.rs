//! The types the checker gives to names that are written without one, kept for an editor
//! to show beside them. Nothing here decides a type: it only remembers what `check` found.

use std::{
    cell::RefCell,
    collections::{BTreeMap, HashMap},
    path::Path,
    sync::Arc,
};

use super::generics;
use super::syntax::{Function, Span, Type};

/// A name that a function's body declares, and its type.
#[derive(Debug, Clone)]
struct Binding {
    /// Where the name starts, counted from where its function does, so that a function
    /// which moves in its file keeps what is known about it.
    offset: usize,
    length: usize,
    ty: Type,
}

/// A call in a function's body, and the names of the parameters that take its arguments.
#[derive(Debug, Clone)]
struct Call {
    /// Where its `(` is, counted like the offset of a `Binding`.
    offset: usize,
    parameters: Arc<[String]>,
    /// Whether it is written `value.name(...)`, where the value is the first argument.
    method: bool,
}

/// What is known about one checked function. A generic function has one of these for
/// each set of types it is used with.
#[derive(Debug, Clone)]
struct Body {
    /// The source of the file, as it was when the function was checked.
    source: Arc<str>,
    start: usize,
    /// What each type parameter stands for in this copy of the function.
    given: Vec<(String, Type)>,
    bindings: Vec<Binding>,
    calls: Vec<Call>,
}

/// The types of the names in a checked program, by file and function.
#[derive(Debug, Clone, Default)]
pub struct Hints {
    bodies: HashMap<(String, String), Body>,
}

/// The type to show for a name.
#[derive(Debug, Clone, PartialEq)]
pub enum Shown {
    Sure(Type),
    /// The function is generic and was checked with one set of types only, so the name
    /// has either the type it got there or the same with type parameters in it.
    Either(Type, Type),
}

/// What an editor can show in a file.
#[derive(Debug, Default)]
pub struct InFile {
    /// Each name that has a type to show, and the type.
    pub types: Vec<(Span, Shown)>,
    /// Where the `(` of each call is, with the names of the parameters that take what is
    /// written between the parentheses.
    pub calls: Vec<(usize, Vec<String>)>,
}

thread_local! {
    /// The parameters of each function of the program that is being checked.
    static PARAMETERS: RefCell<HashMap<String, Arc<[String]>>> = RefCell::default();
    /// The function whose body is being checked.
    static CURRENT: RefCell<Option<Owner>> = const { RefCell::new(None) };
    static CHECKED: RefCell<HashMap<(String, String), Body>> = RefCell::default();
    /// Functions whose check was reused from an earlier one, and where they start now.
    static KEPT: RefCell<Vec<(String, String, usize, Arc<str>)>> = RefCell::default();
    /// What the type parameters stand for in each copy of a generic function, by its name.
    static GIVEN: RefCell<HashMap<String, Vec<(String, Type)>>> = RefCell::default();
}

/// A type as it is written in source.
pub fn written(ty: &Type) -> String {
    super::names::display(&super::analyzer::display_type(ty))
}

/// Forget what an earlier check on this thread found.
pub fn clear() {
    CHECKED.with(|checked| checked.borrow_mut().clear());
    KEPT.with(|kept| kept.borrow_mut().clear());
    GIVEN.with(|given| given.borrow_mut().clear());
    PARAMETERS.with(|parameters| parameters.borrow_mut().clear());
    CURRENT.with(|current| current.borrow_mut().take());
}

/// The functions that the bodies about to be checked can call.
pub(super) fn functions(functions: &[Function]) {
    PARAMETERS.with(|parameters| {
        *parameters.borrow_mut() = functions
            .iter()
            .map(|function| (function.name.clone(), function.params.iter().map(|parameter| parameter.name.clone()).collect()))
            .collect();
    });
}

/// The body of `function` is checked from here on.
pub(super) fn enter(function: &Function) {
    CURRENT.with(|current| *current.borrow_mut() = Some(Owner::of(function)));
}

/// The function that something is written in.
struct Owner {
    file: String,
    name: String,
    start: usize,
    source: Arc<str>,
}

impl Owner {
    fn of(function: &Function) -> Self {
        Self {
            file: function.file.clone(),
            name: function.name.clone(),
            start: function.span.start,
            source: function.source.clone(),
        }
    }
}

/// `name` is a copy of a generic function for these types.
pub(super) fn specialized(name: &str, given: Vec<(String, Type)>) {
    GIVEN.with(|all| all.borrow_mut().insert(name.to_owned(), given));
}

fn key(function: &Function) -> (String, String) {
    (function.file.clone(), function.name.clone())
}

/// Adds to what is known about `function`, for something written at `span` in it.
fn add(function: &Owner, span: Span, add: impl FnOnce(&mut Body, usize)) {
    let Some(offset) = span.start.checked_sub(function.start) else {
        return;
    };
    // The compiler wrote it, not the programmer.
    if span.end <= span.start {
        return;
    }
    CHECKED.with(|checked| {
        let mut checked = checked.borrow_mut();
        let body = checked.entry((function.file.clone(), function.name.clone())).or_insert_with(|| Body {
            source: function.source.clone(),
            start: function.start,
            given: GIVEN.with(|given| given.borrow().get(&function.name).cloned().unwrap_or_default()),
            bindings: Vec::new(),
            calls: Vec::new(),
        });
        add(body, offset);
    });
}

/// The checker found `ty` for the name written at `span` in `function`.
pub(super) fn remember(function: &Function, span: Span, ty: &Type) {
    let length = span.end.saturating_sub(span.start);
    add(&Owner::of(function), span, |body, offset| body.bindings.push(Binding { offset, length, ty: ty.clone() }));
}

/// The call whose `(` is at `span` is one of the function `name`.
pub(super) fn call(span: Span, name: &str, method: bool) {
    let Some(parameters) = PARAMETERS.with(|parameters| parameters.borrow().get(name).cloned()) else {
        return;
    };
    CURRENT.with(|current| {
        if let Some(function) = &*current.borrow() {
            add(function, span, |body, offset| body.calls.push(Call { offset, parameters, method }));
        }
    });
}

/// `function` is as it was in the last check, so what was found then still holds.
pub(super) fn keep(function: &Function) {
    KEPT.with(|kept| {
        let (file, name) = key(function);
        kept.borrow_mut().push((file, name, function.span.start, function.source.clone()));
    });
}

/// What the last check on this thread found, with what `previous` knows about the
/// functions that were not checked again.
pub fn take(previous: Option<&Hints>) -> Hints {
    let mut bodies = CHECKED.with(|checked| std::mem::take(&mut *checked.borrow_mut()));
    for (file, name, start, source) in KEPT.with(|kept| std::mem::take(&mut *kept.borrow_mut())) {
        let key = (file, name);
        let Some(body) = previous.and_then(|previous| previous.bodies.get(&key)) else {
            continue;
        };
        bodies.entry(key).or_insert_with(|| Body { source, start, ..body.clone() });
    }
    GIVEN.with(|given| given.borrow_mut().clear());
    Hints { bodies }
}

impl Hints {
    /// Whether the check stopped before it came to any function's body.
    pub fn is_empty(&self) -> bool {
        self.bodies.is_empty()
    }

    /// These, and what `others` know about the functions that are not among them.
    pub fn with(mut self, others: Hints) -> Hints {
        for (key, body) in others.bodies {
            self.bodies.entry(key).or_insert(body);
        }
        self
    }

    /// What there is to show in the file that `is_file` says yes to, placed in `current`,
    /// the file's text now. What stands in text that has changed since the check is left out.
    pub fn in_file(&self, is_file: impl Fn(&Path) -> bool, current: &str) -> InFile {
        let mut types: BTreeMap<(usize, usize), Vec<(&[(String, Type)], &Type)>> = BTreeMap::new();
        let mut calls: BTreeMap<usize, Option<&[String]>> = BTreeMap::new();
        let mut moved: Vec<(&Arc<str>, Moved)> = Vec::new();
        let mut files: HashMap<&str, bool> = HashMap::new();
        for ((path, _), body) in &self.bodies {
            if !*files.entry(path).or_insert_with(|| is_file(Path::new(path))) {
                continue;
            }
            let known = moved.iter().position(|(source, _)| Arc::ptr_eq(source, &body.source));
            let index = known.unwrap_or_else(|| {
                moved.push((&body.source, Moved::between(&body.source, current)));
                moved.len() - 1
            });
            let place = |offset: usize, length: usize| moved[index].1.place(body.start + offset, length);
            for binding in &body.bindings {
                if let Some(start) = place(binding.offset, binding.length) {
                    types.entry((start, start + binding.length)).or_default().push((&body.given, &binding.ty));
                }
            }
            for call in &body.calls {
                let Some(start) = place(call.offset, 1) else {
                    continue;
                };
                let parameters = &call.parameters[usize::from(call.method).min(call.parameters.len())..];
                // The copies of a generic function may call different functions here.
                calls
                    .entry(start)
                    .and_modify(|known| *known = known.filter(|known| *known == parameters))
                    .or_insert(Some(parameters));
            }
        }
        InFile {
            types: types
                .into_iter()
                .filter_map(|((start, end), types)| Some((Span::new(start, end), shown(&types)?)))
                .collect(),
            calls: calls.into_iter().filter_map(|(start, names)| Some((start, names?.to_vec()))).collect(),
        }
    }
}

/// How a text differs from the one it was: the same up to `prefix`, and the same in its
/// last `suffix` bytes.
struct Moved {
    prefix: usize,
    suffix: usize,
    before: usize,
    after: usize,
}

impl Moved {
    fn between(before: &str, after: &str) -> Self {
        let (old, new) = (before.as_bytes(), after.as_bytes());
        let prefix = old.iter().zip(new).take_while(|(old, new)| old == new).count();
        let rest = old.len().min(new.len()) - prefix;
        let suffix = old.iter().rev().zip(new.iter().rev()).take(rest).take_while(|(old, new)| old == new).count();
        Self { prefix, suffix, before: old.len(), after: new.len() }
    }

    /// Where the `length` bytes that started at `start` are now, if they are unchanged.
    fn place(&self, start: usize, length: usize) -> Option<usize> {
        if start + length <= self.prefix {
            return Some(start);
        }
        if start >= self.before - self.suffix {
            return Some(start + self.after - self.before);
        }
        None
    }
}

/// The one type to show for a name, from what each copy of its function found.
fn shown(found: &[(&[(String, Type)], &Type)]) -> Option<Shown> {
    // The copy that was checked as the function is written knows best.
    let written = |given: &[(String, Type)]| {
        !given.is_empty() && given.iter().all(|(parameter, ty)| *ty == Type::Named(parameter.clone()))
    };
    if let Some((given, ty)) = found.iter().find(|(given, _)| written(given)) {
        return Some(Shown::Sure(generalized(ty, given)));
    }
    let (_, first) = found.first()?;
    let same = found.iter().all(|(_, ty)| ty == first);
    if found.iter().any(|(given, _)| given.is_empty()) {
        return same.then(|| Shown::Sure((*first).clone()));
    }
    let general: Vec<Type> = found.iter().map(|(given, ty)| generalized(ty, given)).collect();
    if !same {
        // It follows the type parameters, if every copy says so in the same way.
        return general.iter().all(|ty| *ty == general[0]).then(|| Shown::Sure(general[0].clone()));
    }
    let copies = found.iter().any(|(given, _)| *given != found[0].0);
    if copies || general[0] == **first {
        return Some(Shown::Sure((*first).clone()));
    }
    Some(Shown::Either((*first).clone(), general[0].clone()))
}

/// `ty` with the type parameters written back where their types are.
fn generalized(ty: &Type, given: &[(String, Type)]) -> Type {
    if let Some((parameter, _)) = given.iter().find(|(_, actual)| actual == ty) {
        return Type::Generic(parameter.clone());
    }
    let all = |types: &[Type]| types.iter().map(|ty| generalized(ty, given)).collect::<Vec<_>>();
    let one = |ty: &Type| Box::new(generalized(ty, given));
    match ty {
        Type::List(element) => Type::List(one(element)),
        Type::Task(result) => Type::Task(one(result)),
        Type::Map(key, value) => Type::Map(one(key), one(value)),
        Type::Tuple(elements) => Type::Tuple(all(elements)),
        Type::Function(parameters, result) => Type::Function(all(parameters), one(result)),
        Type::Named(name) => match generics::parts(name) {
            Some((base, arguments)) => Type::Named(generics::applied(base, &all(&arguments))),
            None => ty.clone(),
        },
        _ => ty.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn given(ty: Type) -> Vec<(String, Type)> {
        vec![("T".to_owned(), ty)]
    }

    /// What an editor shows in `source`, as text: `name: type` and `function(parameters)`.
    fn found(source: &str) -> Vec<String> {
        let program = crate::native::syntax::parse(Path::new("main.xen"), source).unwrap();
        let _ = crate::native::check::check(&program);
        let of_program = take(None);
        crate::native::check::check_generic_bodies(&program);
        let all = of_program.with(take(None)).in_file(|_| true, source);
        let types = all.types.into_iter().map(|(span, shown)| {
            let Shown::Sure(ty) = shown else { panic!("{shown:?}") };
            format!("{}: {}", &source[span.start..span.end], written(&ty))
        });
        let calls = all.calls.into_iter().map(|(open, parameters)| {
            let name = source[..open].rsplit(|c: char| !c.is_alphanumeric() && c != '_').next().unwrap();
            format!("{name}({})", parameters.join(", "))
        });
        types.chain(calls).collect()
    }

    #[test]
    fn the_checker_says_what_each_name_is() {
        let source = r#"
struct Point {
    x: i32,
    y: i32
}

function Point::moved(point: Point, by: i32, times: i32) -> Point {
    return Point { x: point.x + by * times, y: point.y };
}

function main() -> i32 {
    let big = 5000000000;
    let small: i32 = 1;
    let ages = { "ada": 36 };
    let far = Point { x: 1, y: 2 }.moved(3, 4);

    for (name, age in ages) echo("{name} {age} {big} {small} {far.x}");

    return 0;
}
"#;

        assert_eq!(
            found(source),
            [
                "big: i64",
                "ages: map<string, i32>",
                "far: Point",
                "name: string",
                "age: i32",
                "moved(by, times)",
            ]
        );
    }

    #[test]
    fn a_generic_function_is_read_as_it_is_written() {
        let source = r#"
function first<T>(items: list<T>) -> T {
    let count = len(items);
    let item = items[0];

    return count > 0 ? item : item;
}

function never_called<K, V>(pairs: map<K, V>) -> list<K> {
    let mut keys: list<K> = [];
    for (key, value in pairs) keys = append(keys, key);

    return keys;
}

function main() -> i32 {
    let one = first([1, 2]);

    return one;
}
"#;

        assert_eq!(found(source), ["count: i32", "item: T", "key: K", "value: V", "one: i32", "first(items)"]);
    }

    #[test]
    fn a_program_that_is_wrong_still_has_its_types() {
        let source = "function main() -> i32 {\n    let text = \"a\" + \"b\";\n    let wrong = missing;\n\n    return wrong;\n}\n";

        assert_eq!(found(source), ["text: string"]);
    }

    #[test]
    fn a_name_keeps_its_place_when_text_around_it_changes() {
        let moved = Moved::between("let a = 1;\nlet b = 2;", "let a = 1;\n\nlet b = 2;");

        assert_eq!(moved.place(4, 1), Some(4));
        assert_eq!(moved.place(15, 1), Some(16));

        let changed = Moved::between("let a = 1;", "let ab = 1;");

        assert_eq!(changed.place(4, 1), Some(4));
        assert_eq!(Moved::between("let a = 1;", "let b = 1;").place(4, 1), None);
    }

    #[test]
    fn a_name_in_a_generic_function_follows_its_type_parameters() {
        let (numbers, texts) = (given(Type::I32), given(Type::String));
        let list = |ty: Type| Type::List(Box::new(ty));

        // The same in every copy: it does not follow `T`.
        let found = [(&numbers[..], &Type::Bool), (&texts[..], &Type::Bool)];
        assert_eq!(shown(&found), Some(Shown::Sure(Type::Bool)));

        let (first, second) = (list(Type::I32), list(Type::String));
        let found = [(&numbers[..], &first), (&texts[..], &second)];
        assert_eq!(shown(&found), Some(Shown::Sure(list(Type::Generic("T".into())))));

        // One copy only, where `T` is `i32`: an `i32` may be a `T` or not.
        let found = [(&numbers[..], &Type::I32)];
        assert_eq!(shown(&found), Some(Shown::Either(Type::I32, Type::Generic("T".into()))));
        assert_eq!(shown(&[(&numbers[..], &Type::Bool)]), Some(Shown::Sure(Type::Bool)));

        // The copy checked as the function is written says which.
        let written = given(Type::Named("T".into()));
        let found = [(&numbers[..], &Type::I32), (&written[..], &Type::I32)];
        assert_eq!(shown(&found), Some(Shown::Sure(Type::I32)));

        let parameter = Type::Named("T".into());
        let found = [(&numbers[..], &Type::I32), (&written[..], &parameter)];
        assert_eq!(shown(&found), Some(Shown::Sure(Type::Generic("T".into()))));
    }
}
