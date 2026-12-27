//! What a name means. A file sees its own declarations and what it imports, and nothing
//! else. `link` puts the modules of a program together and gives each declaration a name
//! that no other has, so that the rest of the compiler can tell them apart by name alone:
//!
//! ```text
//! size$one~5f3a$     `size`, exported by one.xen
//! size$one~5f3a~$    the same, if one.xen doesn't export it
//! size               `size` in the main file, or something built in
//! ```
//!
//! No source file can contain a `$` outside text, except the ones that the compiler writes.

use super::check::{children_mut, is_builtin, visit_expr_post_mut, visit_statement_roots_mut};
use super::syntax::{Diagnostic, Expr, Program, Stmt, Type, unlocated};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// The identity of the declarations in the main file that can't keep their plain name,
/// because something else goes by it: a built-in, a variable, or a name in a module.
const MAIN: &str = "$main$";

/// One file, with the positions of the modules it imports. Those come before it.
pub struct Module {
    pub path: PathBuf,
    pub source: String,
    pub program: Program,
    pub imports: Vec<usize>,
}

impl Module {
    fn is_standard(&self) -> bool {
        self.path.starts_with("std::") || self.path.to_string_lossy().starts_with("std::")
    }
}

/// The names that a file can use, or that it offers to others, with the declarations they
/// stand for.
#[derive(Default, Clone)]
struct Names {
    /// Functions and constants.
    values: HashMap<String, String>,
    types: HashMap<String, String>,
}

/// Something that can't be resolved, and the module it is in.
pub struct Failure {
    pub module: usize,
    pub diagnostics: Vec<Diagnostic>,
}

/// The program that the modules make up. The main file comes last.
pub fn link(mut modules: Vec<Module>) -> Result<Program, Failure> {
    let main = modules.len() - 1;
    let mut offered: Vec<Names> = Vec::new();
    let mut taken = HashSet::new();
    let mut uses = HashMap::new();
    for module in &mut modules {
        for function in &mut module.program.functions {
            taken.extend(function.params.iter().map(|parameter| parameter.name.clone()));
            bound_names(&mut function.body, &mut taken);
        }
    }

    for index in 0..modules.len() {
        let identity = |name: &str, exported: bool, taken: &HashSet<String>| {
            if index != main {
                return format!("{name}{}", module_identity(&modules[index].path, exported));
            }
            if name != "main" && (taken.contains(name) || is_builtin(name)) {
                return format!("{name}{MAIN}");
            }
            name.to_owned()
        };
        let program = &modules[index].program;
        let mut own = Names::default();
        let mut offers = Names::default();
        let values = program
            .functions
            .iter()
            .map(|item| (&item.name, item.exported))
            .chain(program.constants.iter().map(|item| (&item.name, item.exported)));
        for (name, exported) in values {
            let identity = identity(name, exported, &taken);
            if exported {
                offers.values.insert(name.clone(), identity.clone());
            }
            own.values.insert(name.clone(), identity);
        }
        let types = program
            .structs
            .iter()
            .map(|item| (&item.name, item.exported))
            .chain(program.enums.iter().map(|item| (&item.name, item.exported)));
        for (name, exported) in types {
            let identity = identity(name, exported, &taken);
            if exported {
                offers.types.insert(name.clone(), identity.clone());
            }
            own.types.insert(name.clone(), identity);
        }

        let mut diagnostics = Vec::new();
        let mut visible = own.clone();
        let mut namespaces = HashMap::new();
        let mut imported = HashSet::new();
        for (import, &from) in program.imports.iter().zip(&modules[index].imports) {
            if let Some(namespace) = &import.namespace {
                if namespaces.insert(namespace.clone(), from).is_some() {
                    diagnostics.push(problem(format!("duplicate import namespace `{namespace}`")));
                }
                continue;
            }
            for name in &import.names {
                if !imported.insert(&name.local) {
                    diagnostics.push(problem(format!("ambiguous imported name `{}`", name.local)));
                    continue;
                }
                let value = offered[from].values.get(&name.original);
                let ty = offered[from].types.get(&name.original);
                if value.is_none() && ty.is_none() {
                    diagnostics.push(problem(format!(
                        "module `{}` does not export `{}`",
                        import.path, name.original
                    )));
                }
                if value.is_some() && own.values.contains_key(&name.local)
                    || ty.is_some() && own.types.contains_key(&name.local)
                {
                    diagnostics.push(problem(format!(
                        "`{0}` is imported from `{1}`, and this file declares a `{0}` too: import it under another name, as in `{2} as other_{0}`",
                        name.local, import.path, name.original
                    )));
                }
                // What a file imports by name, others can import from it.
                if let Some(value) = value {
                    visible.values.insert(name.local.clone(), value.clone());
                    offers.values.entry(name.local.clone()).or_insert(value.clone());
                }
                if let Some(ty) = ty {
                    visible.types.insert(name.local.clone(), ty.clone());
                    offers.types.entry(name.local.clone()).or_insert(ty.clone());
                }
            }
        }

        let mut resolver = Resolver {
            visible: &visible,
            namespaces: &namespaces,
            offered: &offered,
            locals: Vec::new(),
            type_parameters: Vec::new(),
            taken: &mut taken,
            uses: HashSet::new(),
            diagnostics,
        };
        resolver.program(&mut modules[index].program, &own, &mut uses);
        if !resolver.diagnostics.is_empty() {
            return Err(Failure {
                module: index,
                diagnostics: resolver.diagnostics,
            });
        }
        offered.push(offers);
    }

    let needed = needed(&modules, &uses);
    let mut modules = modules.into_iter().rev();
    let main = modules.next().expect("a program has a main file").program;
    let mut linked = Program {
        file: main.file,
        source: main.source,
        imports: vec![],
        structs: vec![],
        enums: vec![],
        functions: vec![],
        constants: vec![],
        linked: true,
    };
    // A constant may use those before it, so modules come before the files that import them.
    for module in modules.rev() {
        let keep = |name: &str| !module.is_standard() || needed.contains(name);
        let program = &module.program;
        linked.structs.extend(program.structs.iter().filter(|item| keep(&item.name)).cloned());
        linked.enums.extend(program.enums.iter().filter(|item| keep(&item.name)).cloned());
        linked.functions.extend(program.functions.iter().filter(|item| keep(&item.name)).cloned());
        linked.constants.extend(program.constants.iter().filter(|item| keep(&item.name)).cloned());
    }
    linked.structs.extend(main.structs);
    linked.enums.extend(main.enums);
    linked.functions.extend(main.functions);
    linked.constants.extend(main.constants);
    Ok(linked)
}

/// A program that is one file, linked with nothing.
pub fn link_alone(program: &Program) -> Result<Program, Vec<Diagnostic>> {
    let mut program = program.clone();
    program.imports.clear();
    let module = Module {
        path: PathBuf::from(&program.file),
        source: String::new(),
        program,
        imports: vec![],
    };
    link(vec![module]).map_err(|failure| failure.diagnostics)
}

fn problem(message: String) -> Diagnostic {
    Diagnostic {
        message,
        span: None,
    }
}

fn module_identity(path: &Path, exported: bool) -> String {
    use std::hash::{Hash, Hasher};
    let private = if exported { "" } else { "~" };
    let text = path.to_string_lossy();
    if let Some(name) = text.strip_prefix("std::") {
        return format!("$std~{name}{private}$");
    }
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    path.hash(&mut hasher);
    let stem: String = path
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .chars()
        .map(|character| if character.is_ascii_alphanumeric() { character } else { '@' })
        .collect();
    format!("${stem}~{:x}{private}$", hasher.finish())
}

/// The declarations of standard modules that the rest of the program uses, directly or not.
fn needed(modules: &[Module], uses: &HashMap<String, HashSet<String>>) -> HashSet<String> {
    let mut by_name: HashMap<&str, Vec<&String>> = HashMap::new();
    for name in uses.keys() {
        by_name.entry(plain(name)).or_default().push(name);
    }
    let mut pending: Vec<&String> = Vec::new();
    for module in modules.iter().filter(|module| !module.is_standard()) {
        let program = &module.program;
        pending.extend(program.structs.iter().map(|item| &item.name));
        pending.extend(program.enums.iter().map(|item| &item.name));
        pending.extend(program.functions.iter().map(|item| &item.name));
        pending.extend(program.constants.iter().map(|item| &item.name));
    }
    let mut needed = HashSet::new();
    while let Some(name) = pending.pop() {
        if !needed.insert(name.clone()) {
            continue;
        }
        for used in uses.get(name).into_iter().flatten() {
            match used.strip_prefix('.') {
                // Which function a method is depends on types, so any of that name may be.
                Some(method) => pending.extend(by_name.get(method).into_iter().flatten()),
                None => pending.push(used),
            }
        }
    }
    needed
}

/// The name that a declaration has in its file.
pub fn plain(name: &str) -> &str {
    name.split('$').next().unwrap_or(name)
}

/// What the function `name` would be called in the modules that declare the type `ty`, or
/// the types it holds, as in `list<Route>`. In the main file it can have two names.
pub fn in_modules_of(ty: &Type, name: &str) -> Vec<String> {
    match ty {
        Type::Named(ty) => ty
            .split("__")
            .flat_map(|part| match part.split_once('$') {
                Some((_, identity)) if identity != "main$" => {
                    vec![format!("{name}${}$", identity.trim_end_matches(['~', '$']))]
                }
                _ => vec![format!("{name}{MAIN}"), name.to_owned()],
            })
            .collect(),
        Type::List(element) | Type::Task(element) => in_modules_of(element, name),
        Type::Map(key, value) => [in_modules_of(key, name), in_modules_of(value, name)].concat(),
        Type::Tuple(elements) => {
            elements.iter().flat_map(|element| in_modules_of(element, name)).collect()
        }
        _ => Vec::new(),
    }
}

/// `text` with names as they are written in source. If that makes two of them the same,
/// those of modules are followed by the module: `Item (one)`.
pub fn display(text: &str) -> String {
    display_among(text, text)
}

/// `display`, where names have to be different from the others in `all`.
pub fn display_among(text: &str, all: &str) -> String {
    if !text.contains('$') {
        return text.to_owned();
    }
    let (others, _) = identities(all);
    let mut shown = String::new();
    let (pieces, rest) = identities(text);
    for (piece, identity) in &pieces {
        shown.push_str(piece);
        let name = last_word(piece);
        let module = |identity: &str| identity.trim_end_matches('~').to_owned();
        let shared = others
            .iter()
            .any(|(piece, other)| last_word(piece) == name && module(other) != module(identity));
        let plain = all.match_indices(name).any(|(start, _)| {
            let word = |character: char| character.is_alphanumeric() || character == '_';
            !all[..start].ends_with(word) && !all[start + name.len()..].starts_with(|c| word(c) || c == '$')
        });
        if shared || plain {
            let mut parts = identity.split('~');
            let module = match (parts.next().unwrap_or_default(), parts.next()) {
                ("std", Some(name)) => format!("std::{name}"),
                (module, _) => module.replace('@', "_"),
            };
            shown.push_str(&format!(" ({module})"));
        }
    }
    shown + rest
}

/// The identities in `text`, each with what comes before it, and what is left at the end.
fn identities(text: &str) -> (Vec<(&str, &str)>, &str) {
    let mut found = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find('$') {
        let after = &rest[start + 1..];
        let end = after.find('$').filter(|end| {
            let identity = &after[..*end];
            identity == "main" || identity.contains('~') && !identity.contains(char::is_whitespace)
        });
        let Some(end) = end else {
            break;
        };
        found.push((&rest[..start], &after[..end]));
        rest = &after[end + 1..];
    }
    (found, rest)
}

/// The name that `text` ends with. The parts of `Outcome__i64__JsonError` are names too.
fn last_word(text: &str) -> &str {
    let start = text
        .rfind(|character: char| !character.is_alphanumeric() && character != '_')
        .map_or(0, |at| at + text[at..].chars().next().map_or(1, char::len_utf8));
    let word = &text[start..];
    word.rfind("__").map_or(word, |at| &word[at + 2..])
}

/// Replaces the names in one file by those of the declarations they stand for.
struct Resolver<'a> {
    visible: &'a Names,
    /// The names after `* as`, with the positions of the modules.
    namespaces: &'a HashMap<String, usize>,
    offered: &'a [Names],
    /// The variables that can be seen, innermost last.
    locals: Vec<String>,
    type_parameters: Vec<String>,
    /// Names that stay as they are, so that nothing in the main file may have them.
    taken: &'a mut HashSet<String>,
    /// What the current declaration uses. Methods start with a `.`.
    uses: HashSet<String>,
    diagnostics: Vec<Diagnostic>,
}

impl Resolver<'_> {
    fn program(
        &mut self,
        program: &mut Program,
        own: &Names,
        uses: &mut HashMap<String, HashSet<String>>,
    ) {
        let mut finish = |resolver: &mut Self, name: &mut String, names: &HashMap<String, String>| {
            name.clone_from(&names[name.as_str()]);
            uses.entry(name.clone()).or_default().extend(std::mem::take(&mut resolver.uses));
        };
        for structure in &mut program.structs {
            self.type_parameters.clone_from(&structure.type_params);
            for field in &mut structure.fields {
                self.ty(&mut field.ty);
                if let Some(default) = &mut field.default {
                    self.expression(default);
                }
            }
            finish(self, &mut structure.name, &own.types);
        }
        for enumeration in &mut program.enums {
            self.type_parameters.clone_from(&enumeration.type_params);
            for payload in enumeration.variants.iter_mut().flat_map(|variant| &mut variant.payload) {
                self.ty(payload);
            }
            finish(self, &mut enumeration.name, &own.types);
        }
        self.type_parameters.clear();
        for constant in &mut program.constants {
            self.ty(&mut constant.ty);
            self.expression(&mut constant.value);
            finish(self, &mut constant.name, &own.values);
        }
        for function in &mut program.functions {
            self.type_parameters.clone_from(&function.type_params);
            for parameter in &mut function.params {
                self.ty(&mut parameter.ty);
                self.locals.push(parameter.name.clone());
            }
            self.ty(&mut function.result);
            self.block(&mut function.body);
            self.locals.clear();
            finish(self, &mut function.name, &own.values);
        }
    }

    fn is_local(&self, name: &str) -> bool {
        self.locals.iter().any(|local| local == name)
    }

    /// The position of the module that an expression names, as `db` in `db.open()` does.
    fn namespace(&self, expression: &Expr) -> Option<(String, usize)> {
        match unlocated(expression) {
            Expr::Name(name) if !self.is_local(name) => {
                Some((name.clone(), *self.namespaces.get(name)?))
            }
            _ => None,
        }
    }

    fn value(&mut self, name: &mut String) {
        if self.is_local(name) {
            return;
        }
        match self.visible.values.get(name) {
            Some(identity) => {
                self.uses.insert(identity.clone());
                name.clone_from(identity);
            }
            None => {
                self.taken.insert(name.clone());
            }
        }
    }

    /// A function that is called. A variable of the same name hides it only if it can be
    /// called too, which the checker finds out.
    fn callee(&mut self, name: &mut String) {
        match self.visible.values.get(name) {
            Some(identity) => {
                self.uses.insert(identity.clone());
                name.clone_from(identity);
            }
            None => self.value(name),
        }
    }

    /// A function or constant of the module at `position`.
    fn member(&mut self, namespace: &str, position: usize, name: &str, kind: &str) -> String {
        match self.offered[position].values.get(name) {
            Some(identity) => {
                self.uses.insert(identity.clone());
                identity.clone()
            }
            None => {
                self.diagnostics.push(problem(format!("`{namespace}` has no {kind} `{name}`")));
                name.to_owned()
            }
        }
    }

    fn ty(&mut self, ty: &mut Type) {
        match ty {
            Type::Named(name) => self.type_name(name),
            Type::List(element) | Type::Task(element) => self.ty(element),
            Type::Map(key, value) => {
                self.ty(key);
                self.ty(value);
            }
            Type::Tuple(elements) => elements.iter_mut().for_each(|element| self.ty(element)),
            Type::Function(parameters, result) => {
                parameters.iter_mut().for_each(|parameter| self.ty(parameter));
                self.ty(result);
            }
            _ => {}
        }
    }

    /// `Outcome<i64, JsonError>` is written `Outcome__i64__JsonError`, and `db.Row` is
    /// `db__Row`.
    fn type_name(&mut self, name: &mut String) {
        if let Some(identity) = self.visible.types.get(name) {
            self.uses.insert(identity.clone());
            name.clone_from(identity);
            return;
        }
        let parts: Vec<&str> = name.split("__").collect();
        let mut resolved = Vec::new();
        let mut index = 0;
        while index < parts.len() {
            let mut part = parts[index];
            index += 1;
            let mut prefix = String::new();
            while let Some(element) = part.strip_prefix("list_") {
                prefix.push_str("list_");
                part = element;
            }
            let mut found = self.visible.types.get(part).cloned();
            if let (None, Some(&position), Some(&member)) =
                (&found, self.namespaces.get(part), parts.get(index))
            {
                index += 1;
                found = self.offered[position].types.get(member).cloned();
                if found.is_none() {
                    self.diagnostics.push(problem(format!("`{part}` has no type `{member}`")));
                }
            }
            match found {
                Some(identity) => {
                    resolved.push(format!("{prefix}{identity}"));
                    self.uses.insert(identity);
                }
                None => {
                    if !self.type_parameters.iter().any(|parameter| parameter == part) {
                        self.taken.insert(part.to_owned());
                    }
                    resolved.push(format!("{prefix}{part}"));
                }
            }
        }
        *name = resolved.join("__");
    }

    fn block(&mut self, statements: &mut [Stmt]) {
        let outside = self.locals.len();
        for statement in statements {
            self.statement(statement);
        }
        self.locals.truncate(outside);
    }

    fn statement(&mut self, statement: &mut Stmt) {
        match statement {
            Stmt::Stop | Stmt::Skip => {}
            Stmt::Let { name, ty, value, .. } => {
                if let Some(ty) = ty {
                    self.ty(ty);
                }
                self.expression(value);
                self.locals.push(name.clone());
            }
            Stmt::Assign { name, value, .. } => {
                self.value(name);
                self.expression(value);
            }
            Stmt::IndexAssign { base, index, value } => {
                self.expression(base);
                self.expression(index);
                self.expression(value);
            }
            Stmt::FieldAssign { target, value } => {
                self.expression(target);
                self.expression(value);
            }
            Stmt::Return(value) | Stmt::Expr(value) | Stmt::Panic { value, .. } => {
                self.expression(value);
            }
            Stmt::While { condition, body } => {
                self.expression(condition);
                self.block(body);
            }
            Stmt::If { condition, then_body, else_body } => {
                self.expression(condition);
                self.block(then_body);
                self.block(else_body);
            }
            Stmt::For { init, condition, step, body } => {
                let outside = self.locals.len();
                self.statement(init);
                self.expression(condition);
                self.block(body);
                self.statement(step);
                self.locals.truncate(outside);
            }
            Stmt::ForIn { names, iterable, body } => {
                self.expression(iterable);
                let outside = self.locals.len();
                self.locals.extend(names.iter().cloned());
                self.block(body);
                self.locals.truncate(outside);
            }
            Stmt::TryCatch { body, binding, catch_body } => {
                self.block(body);
                self.locals.push(binding.clone());
                self.block(catch_body);
                self.locals.pop();
            }
        }
    }

    fn expression(&mut self, expression: &mut Expr) {
        match expression {
            Expr::Name(name) => self.value(name),
            Expr::Field { base, name } => {
                let Some((namespace, position)) = self.namespace(base) else {
                    return self.expression(base);
                };
                let name = self.member(&namespace, position, name, "function or constant");
                *expression = Expr::Name(name);
            }
            Expr::Call { name, method, type_arguments, arguments, .. } => {
                let namespace = arguments
                    .first()
                    .filter(|_| *method)
                    .and_then(|receiver| self.namespace(receiver));
                if let Some((namespace, position)) = namespace {
                    arguments.remove(0);
                    *method = false;
                    *name = self.member(&namespace, position, name, "function");
                } else {
                    if *method {
                        self.uses.insert(format!(".{name}"));
                    }
                    self.callee(name);
                }
                type_arguments.iter_mut().for_each(|ty| self.ty(ty));
                arguments.iter_mut().for_each(|argument| self.expression(argument));
            }
            Expr::StructLiteral { name, fields } => {
                self.type_name(name);
                fields.iter_mut().for_each(|(_, value)| self.expression(value));
            }
            Expr::EnumVariant { enum_name, arguments, .. } => {
                self.type_name(enum_name);
                arguments.iter_mut().for_each(|argument| self.expression(argument));
            }
            Expr::Match { subject, arms } => {
                self.expression(subject);
                for arm in arms {
                    if let Some(name) = &mut arm.enum_name {
                        self.type_name(name);
                    }
                    let outside = self.locals.len();
                    self.locals.extend(arm.binding.clone());
                    self.expression(&mut arm.body);
                    self.locals.truncate(outside);
                }
            }
            Expr::Closure { params, result, body, .. } => {
                let outside = self.locals.len();
                for parameter in params {
                    self.ty(&mut parameter.ty);
                    self.locals.push(parameter.name.clone());
                }
                self.ty(result);
                self.expression(body);
                self.locals.truncate(outside);
            }
            Expr::Block(statements) => self.block(statements),
            _ => children_mut(expression).into_iter().for_each(|child| self.expression(child)),
        }
    }
}

/// Every name a function body binds: locals, loop variables, catch
/// bindings, closure parameters and match bindings.
pub(crate) fn bound_names(statements: &mut [Stmt], names: &mut HashSet<String>) {
    for statement in statements.iter_mut() {
        match statement {
            Stmt::Let { name, .. } => {
                names.insert(name.clone());
            }
            Stmt::ForIn { names: bound, body, .. } => {
                names.extend(bound.iter().cloned());
                bound_names(body, names);
            }
            Stmt::While { body, .. } => bound_names(body, names),
            Stmt::For { init, step, body, .. } => {
                bound_names(std::slice::from_mut(init.as_mut()), names);
                bound_names(std::slice::from_mut(step.as_mut()), names);
                bound_names(body, names);
            }
            Stmt::If { then_body, else_body, .. } => {
                bound_names(then_body, names);
                bound_names(else_body, names);
            }
            Stmt::TryCatch { body, binding, catch_body } => {
                names.insert(binding.clone());
                bound_names(body, names);
                bound_names(catch_body, names);
            }
            _ => {}
        }
    }
    visit_statement_roots_mut(statements, &mut |root| {
        visit_expr_post_mut(root, &mut |expression| match expression {
            Expr::Closure { params, .. } => names.extend(params.iter().map(|param| param.name.clone())),
            Expr::Block(statements) => bound_names(statements, names),
            Expr::Match { arms, .. } => names.extend(arms.iter().filter_map(|arm| arm.binding.clone())),
            _ => {}
        });
    });
}
