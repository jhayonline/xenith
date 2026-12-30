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
use super::generics;
use super::syntax::{Alias, Diagnostic, Enum, Expr, Program, Span, Stmt, Struct, Type, unlocated};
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

/// The type of `User::email`, which is built in.
pub const FIELD: &str = "Field";

/// What stands in a call for a type argument that has to be found from the other arguments.
/// `User::find_by_id(1)` only gives the first one of `find_by_id`.
pub fn to_infer() -> Type {
    Type::Generic("?".into())
}

/// The declarations of the files that are resolved already, and of the current one.
#[derive(Default)]
struct Known {
    structs: HashMap<String, Struct>,
    enums: HashMap<String, Enum>,
    aliases: HashMap<String, Alias>,
    /// How many type parameters each function has.
    functions: HashMap<String, usize>,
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
    let mut known = Known::default();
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
            .chain(program.enums.iter().map(|item| (&item.name, item.exported)))
            .chain(program.aliases.iter().map(|item| (&item.name, item.exported)));
        for (name, exported) in types {
            let mut identity = identity(name, exported, &taken);
            if index == main && identity == FIELD {
                // So that the built-in one can be used next to it.
                identity.push_str(MAIN);
            }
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
            known: &mut known,
            at: None,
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
        aliases: vec![],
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
        // The functions of a type can be used by operators, JSON and `{}` too.
        let of_type = uses.keys().filter(|other| {
            let member = plain(other).strip_prefix(plain(name)).and_then(|rest| rest.strip_prefix("::"));
            member.is_some() && same_module(other, name)
        });
        pending.extend(of_type);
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

fn same_module(left: &str, right: &str) -> bool {
    let module = |name: &str| {
        let identity = name.split_once('$').map(|(_, identity)| identity).unwrap_or_default();
        identity.trim_end_matches(['~', '$']).to_owned()
    };
    module(left) == module(right)
}

/// What the function `Type::name` can be called, for the type `ty`.
pub fn of_type(ty: &Type, name: &str) -> Vec<String> {
    let Type::Named(ty) = ty else { return Vec::new() };
    let base = generics::base(ty);
    let member = format!("{}::{name}", plain(base));
    let mut found = in_modules_of(&Type::Named(base.to_owned()), &member);
    if let Some(module) = module_of(base) {
        found.push(format!("{member}{}~$", module.trim_end_matches('$')));
    } else if let Some((_, identity)) = base.split_once('$') {
        found.push(format!("{member}${identity}"));
    }
    found
}

/// What the function `name` would be called in the modules that declare the type `ty`, or
/// the types it holds, as in `list<Route>`. In the main file it can have two names.
pub fn in_modules_of(ty: &Type, name: &str) -> Vec<String> {
    match ty {
        Type::Named(ty) => {
            let (base, arguments) = generics::parts(ty).unwrap_or((ty, Vec::new()));
            let mut found = match base.split_once('$') {
                Some((_, identity)) if identity != "main$" => {
                    vec![format!("{name}${}$", identity.trim_end_matches(['~', '$']))]
                }
                _ => vec![format!("{name}{MAIN}"), name.to_owned()],
            };
            found.extend(arguments.iter().flat_map(|argument| in_modules_of(argument, name)));
            found
        }
        Type::List(element) | Type::Task(element) => in_modules_of(element, name),
        Type::Map(key, value) => [in_modules_of(key, name), in_modules_of(value, name)].concat(),
        Type::Tuple(elements) => {
            elements.iter().flat_map(|element| in_modules_of(element, name)).collect()
        }
        _ => Vec::new(),
    }
}

thread_local! {
    /// `Struct::modules` of the program that is being checked.
    static FIELD_MODULES: std::cell::RefCell<HashMap<String, Vec<String>>> = std::cell::RefCell::default();
    /// The structs with constant fields, and those fields.
    static CONSTANT_FIELDS: std::cell::RefCell<HashMap<String, Vec<String>>> = std::cell::RefCell::default();
}

/// Keeps what the checker asks about the structs of `program` later.
pub fn remember_structs(program: &Program) {
    let structs = program.structs.iter().filter(|item| !item.modules.is_empty());
    let modules = structs.map(|item| (item.name.clone(), item.modules.clone())).collect();
    FIELD_MODULES.with(|known| *known.borrow_mut() = modules);
    let mut constant: HashMap<String, Vec<String>> = HashMap::new();
    for structure in &program.structs {
        for field in structure.fields.iter().filter(|field| field.constant) {
            constant.entry(structure.name.clone()).or_default().push(field.name.clone());
        }
    }
    CONSTANT_FIELDS.with(|known| *known.borrow_mut() = constant);
}

/// Whether the field is the same in every value of the struct.
pub fn is_constant_field(structure: &str, field: &str) -> bool {
    CONSTANT_FIELDS.with(|known| {
        let known = known.borrow();
        known.get(generics::base(structure)).is_some_and(|fields| fields.iter().any(|name| name == field))
    })
}

/// The error for giving a constant field a value.
pub fn constant_field(structure: &str, field: &str) -> String {
    format!("field `{field}` of `{structure}` is constant: its value is the one in the struct")
}

/// What the function `name` would be called in the modules whose aliases the fields of the
/// type use, as those of `struct User { id: PrimaryKey<i64> }` do.
pub fn in_modules_of_fields(ty: &Type, name: &str) -> Vec<String> {
    let mut types = Vec::new();
    generics::names_in(ty, &mut types);
    FIELD_MODULES.with(|known| {
        let known = known.borrow();
        let modules = types.iter().filter_map(|ty| known.get(generics::base(ty))).flatten();
        modules.map(|module| format!("{name}{module}")).collect()
    })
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

/// The name that `text` ends with.
fn last_word(text: &str) -> &str {
    let start = text
        .rfind(|character: char| !character.is_alphanumeric() && character != '_')
        .map_or(0, |at| at + text[at..].chars().next().map_or(1, char::len_utf8));
    &text[start..]
}

/// The part of an identity that says which module it is in, for one that others can use.
fn module_of(name: &str) -> Option<&str> {
    let identity = &name[name.find('$')?..];
    (identity != MAIN && !identity.ends_with("~$")).then_some(identity)
}

/// How deep aliases can go. Only one that uses itself goes deeper.
const DEEPEST: usize = 64;

impl Known {
    fn alias_of<'a>(&self, ty: &'a Type) -> Option<&'a str> {
        let Type::Named(name) = ty else { return None };
        Some(generics::base(name)).filter(|name| self.aliases.contains_key(*name))
    }

    /// Whether `ty` is an alias that makes a field constant, itself or through another one.
    fn is_constant(&self, ty: &Type) -> bool {
        let mut alias = self.alias_of(ty).map(|name| &self.aliases[name]);
        for _ in 0..DEEPEST {
            match alias {
                Some(found) if found.constant => return true,
                Some(found) => alias = self.alias_of(&found.target).map(|name| &self.aliases[name]),
                None => return false,
            }
        }
        false
    }

    fn expand(&self, ty: &mut Type, depth: usize) -> Result<(), String> {
        let inside = |ty: &mut Type| self.expand(ty, depth);
        match ty {
            Type::Named(name) => {
                let (base, mut arguments) = generics::parts(name).unwrap_or((name, Vec::new()));
                let Some(alias) = self.aliases.get(base) else {
                    if !arguments.is_empty() {
                        arguments.iter_mut().try_for_each(inside)?;
                        *name = generics::applied(base, &arguments);
                    }
                    return Ok(());
                };
                if depth > DEEPEST {
                    return Err(format!("the type `{}` is made of itself", display(base)));
                }
                if arguments.len() != alias.type_params.len() {
                    return Err(format!(
                        "`{}` has {} type parameters, but is given {}",
                        display(base),
                        alias.type_params.len(),
                        arguments.len()
                    ));
                }
                let arguments = alias.type_params.iter().cloned().zip(arguments).collect();
                let mut target = generics::substitute(&alias.target, &arguments);
                if let Some(wanted) = &alias.field {
                    self.expand(&mut target, depth + 1)?;
                    target = match self.alias_of(wanted) {
                        Some(alias) if matches!(target, Type::Generic(_)) => generics::field_of(&target, alias),
                        _ => self.field_declared_as(&target, wanted)?,
                    };
                }
                *ty = target;
                self.expand(ty, depth + 1)
            }
            Type::List(element) | Type::Task(element) => inside(element),
            Type::Map(key, value) => inside(key).and_then(|()| inside(value)),
            Type::Tuple(elements) => elements.iter_mut().try_for_each(inside),
            Type::Function(parameters, result) => {
                parameters.iter_mut().try_for_each(inside)?;
                inside(result)
            }
            _ => Ok(()),
        }
    }

    /// The type of the field that the struct `ty` declares as a `wanted`.
    fn field_declared_as(&self, ty: &Type, wanted: &Type) -> Result<Type, String> {
        let missing = || {
            let shown = |ty| display(&super::analyzer::display_type(ty));
            format!("`{}` has no field that is a `{}`", shown(ty), shown(wanted))
        };
        let Type::Named(name) = ty else { return Err(missing()) };
        let structure = self.structs.get(name).ok_or_else(missing)?;
        let wanted = self.alias_of(wanted).ok_or_else(missing)?;
        let field = structure.fields.iter().find(|field| self.alias_of(&field.ty) == Some(wanted));
        field.map(|field| field.ty.clone()).ok_or_else(missing)
    }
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
    known: &'a mut Known,
    /// Where the current expression is.
    at: Option<Span>,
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
        self.declare(program, own);
        if !self.diagnostics.is_empty() {
            return;
        }
        for structure in &mut program.structs {
            self.type_parameters.clone_from(&structure.type_params);
            let identity = &own.types[&structure.name];
            for (field, named) in structure.fields.iter_mut().zip(&self.known.structs[identity].fields.clone()) {
                field.ty = named.ty.clone();
                // `Option<BelongsTo<User>>` is declared as a `BelongsTo` too, one that can be empty.
                let inside = match &field.ty {
                    Type::Named(name) => generics::parts(name)
                        .filter(|(base, given)| *base == "Option" && given.len() == 1)
                        .and_then(|(_, mut given)| given.pop()),
                    _ => None,
                };
                // `PrimaryKey<BelongsTo<User>>` is both.
                let mut declared = inside.or_else(|| Some(field.ty.clone()));
                while let Some(ty) = declared.take()
                    && let Some(alias) = self.known.alias_of(&ty)
                {
                    structure.modules.extend(module_of(alias).map(str::to_owned));
                    if let Type::Named(name) = &ty {
                        declared = generics::parts(name).and_then(|(_, given)| given.into_iter().next());
                    }
                    field.aliases.push(ty);
                }
                field.constant = self.known.is_constant(&field.ty);
                if field.constant && field.default.is_none() {
                    let message = format!(
                        "field `{0}` of `{1}` is constant, so it needs a value here: `{0}: ... = value`",
                        field.name, structure.name
                    );
                    self.diagnostics.push(Diagnostic::at(message, field.span));
                }
                self.expand(&mut field.ty);
                if let Some(default) = &mut field.default {
                    self.expression(default);
                }
            }
            structure.modules.sort();
            structure.modules.dedup();
            self.known.structs.get_mut(identity).expect("it was declared").modules.clone_from(&structure.modules);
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

    /// Makes the declarations of this file known, with the names in their types resolved.
    /// They can be used before the place where they are declared.
    fn declare(&mut self, program: &Program, own: &Names) {
        for alias in &program.aliases {
            let mut alias = alias.clone();
            self.name_type(&mut alias.target);
            if let Some(field) = &mut alias.field {
                self.name_type(field);
            }
            let declared = |name: &String| *name == alias.name;
            if program.structs.iter().map(|item| &item.name).any(declared)
                || program.enums.iter().map(|item| &item.name).any(declared)
                || program.aliases.iter().map(|item| &item.name).filter(|name| declared(name)).count() > 1
            {
                self.diagnostics.push(Diagnostic::at(format!("duplicate type `{}`", alias.name), alias.span));
            }
            self.known.aliases.insert(own.types[&alias.name].clone(), alias);
        }
        for structure in &program.structs {
            let mut structure = structure.clone();
            structure.fields.iter_mut().for_each(|field| self.name_type(&mut field.ty));
            self.known.structs.insert(own.types[&structure.name].clone(), structure);
        }
        for alias in program.aliases.iter().filter(|alias| alias.type_params.is_empty()) {
            self.at = Some(alias.span);
            self.expand(&mut Type::Named(own.types[&alias.name].clone()));
        }
        self.at = None;
        for enumeration in &program.enums {
            self.known.enums.insert(own.types[&enumeration.name].clone(), enumeration.clone());
        }
        for function in &program.functions {
            if let Some((ty, _)) = function.name.split_once("::")
                && !own.types.contains_key(ty)
            {
                self.diagnostics.push(Diagnostic::at(
                    format!("`{}` has to be in the file that declares the type `{ty}`", function.name),
                    function.span,
                ));
            }
            self.known.functions.insert(own.values[&function.name].clone(), function.type_params.len());
        }
        self.uses.clear();
    }

    /// Puts the types that aliases stand for in their place.
    fn expand(&mut self, ty: &mut Type) {
        if let Err(message) = self.known.expand(ty, 0) {
            self.diagnostics.push(Diagnostic { message, span: self.at });
        }
        // An alias can stand for a type that this file doesn't name itself.
        let mut types = Vec::new();
        generics::names_in(ty, &mut types);
        self.uses.extend(types.iter().map(|name| generics::base(name).to_owned()));
    }

    fn ty(&mut self, ty: &mut Type) {
        self.name_type(ty);
        self.expand(ty);
    }

    /// The name of a type in an expression, which can be an alias of a struct or enum.
    fn type_in_expression(&mut self, name: &mut String) {
        self.type_name(name);
        let mut ty = Type::Named(name.clone());
        self.expand(&mut ty);
        if let Type::Named(expanded) = ty {
            *name = expanded;
        }
    }

    /// What `Name::member` is, where `Name` isn't an enum with that variant.
    fn type_member(&mut self, expression: &mut Expr) {
        let Expr::EnumVariant { enum_name, variant, arguments, called } = expression else { return };
        let is_parameter = self.type_parameters.contains(enum_name);
        let ty = if is_parameter { Type::Generic(enum_name.clone()) } else { Type::Named(enum_name.clone()) };
        let base = generics::base(enum_name);
        let has_variant = self.known.enums.get(base).is_some_and(|item| {
            item.variants.iter().any(|known| known.name == *variant)
        });
        let is_known = self.known.enums.contains_key(base) || self.known.structs.contains_key(base);
        if has_variant || !is_known && !is_parameter {
            return;
        }
        let shown = display(enum_name);
        if !*called {
            let Some(structure) = self.known.structs.get(base) else { return };
            let Some(field) = structure.fields.iter().find(|field| field.name == *variant) else {
                let message = format!("`{shown}` has no field `{variant}`");
                self.diagnostics.push(Diagnostic { message, span: self.at });
                return;
            };
            let given = generics::parts(enum_name).map(|(_, given)| given).unwrap_or_default();
            let given = structure.type_params.iter().cloned().zip(given).collect();
            let mut holds = generics::substitute(&field.ty, &given);
            self.expand(&mut holds);
            let name = Expr::String(variant.clone());
            *expression = Expr::StructLiteral {
                name: generics::applied(FIELD, &[ty, holds]),
                fields: vec![("name".into(), name)],
            };
            return;
        }
        let Some((name, type_arguments)) = self.function_of_type(&ty, variant) else {
            let message = format!(
                "`{shown}` has no function `{variant}`: declare `function {shown}::{variant}(...)` next to the type, or a `function {variant}<T>(...)`"
            );
            self.diagnostics.push(Diagnostic { message, span: self.at });
            return;
        };
        self.uses.insert(name.clone());
        *expression = Expr::Call {
            name,
            method: false,
            type_arguments,
            arguments: std::mem::take(arguments),
            span: self.at.unwrap_or(Span::new(0, 0)),
        };
    }

    /// The function that `ty::name(...)` calls, and its type arguments: one that belongs to
    /// the type, or a generic one, which gets the type as its first type argument.
    fn function_of_type(&self, ty: &Type, name: &str) -> Option<(String, Vec<Type>)> {
        let mut candidates = Vec::new();
        if let Type::Named(type_name) = ty {
            let (base, given) = generics::parts(type_name).unwrap_or((type_name, Vec::new()));
            let member = format!("{}::{name}", plain(base));
            let own = self.visible.types.get(plain(base)).is_some_and(|known| known == base);
            let private = self.visible.values.get(&member).filter(|_| own).cloned();
            let exported = in_modules_of(&Type::Named(base.into()), &member);
            if let Some(function) =
                private.into_iter().chain(exported).find(|name| self.known.functions.contains_key(name))
            {
                return Some((function, given));
            }
            candidates.extend(in_modules_of(&Type::Named(base.into()), name));
            let modules = self.known.structs.get(base).map(|item| item.modules.as_slice());
            candidates.extend(modules.unwrap_or_default().iter().map(|module| format!("{name}{module}")));
        }
        let visible = self.visible.values.get(name).cloned();
        visible.into_iter().chain(candidates).find_map(|function| {
            let parameters = *self.known.functions.get(&function)?;
            let mut arguments = vec![to_infer(); parameters];
            arguments.first_mut()?.clone_from(ty);
            Some((function, arguments))
        })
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

    fn name_type(&mut self, ty: &mut Type) {
        match ty {
            Type::Named(name) => self.type_name(name),
            Type::List(element) | Type::Task(element) => self.name_type(element),
            Type::Map(key, value) => {
                self.name_type(key);
                self.name_type(value);
            }
            Type::Tuple(elements) => elements.iter_mut().for_each(|element| self.name_type(element)),
            Type::Function(parameters, result) => {
                parameters.iter_mut().for_each(|parameter| self.name_type(parameter));
                self.name_type(result);
            }
            _ => {}
        }
    }

    /// `db.Row` is written `db__Row`.
    fn type_name(&mut self, name: &mut String) {
        if let Some(identity) = self.visible.types.get(name) {
            self.uses.insert(identity.clone());
            name.clone_from(identity);
            return;
        }
        if let Some((base, mut arguments)) = generics::parts(name) {
            let mut base = base.to_owned();
            self.type_name(&mut base);
            arguments.iter_mut().for_each(|ty| self.name_type(ty));
            *name = generics::applied(&base, &arguments);
            return;
        }
        let member = name.split_once("__").and_then(|(namespace, member)| {
            Some((namespace, *self.namespaces.get(namespace)?, member))
        });
        let Some((namespace, position, member)) = member else {
            self.taken.insert(name.clone());
            return;
        };
        match self.offered[position].types.get(member).cloned() {
            Some(identity) => {
                self.uses.insert(identity.clone());
                *name = identity;
            }
            None => self.diagnostics.push(problem(format!("`{namespace}` has no type `{member}`"))),
        }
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
            Stmt::ForIn { names, iterable, body, .. } => {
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
            Expr::Located(inner, span) => {
                let outside = self.at.replace(*span);
                self.expression(inner);
                self.at = outside;
            }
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
                self.type_in_expression(name);
                if let Some(structure) = self.known.structs.get(generics::base(name)) {
                    let constant = |name: &str| {
                        structure.fields.iter().any(|field| field.name == name && self.known.is_constant(&field.ty))
                    };
                    for (field, _) in fields.iter().filter(|(field, _)| constant(field)) {
                        let message = constant_field(&display(name), field);
                        self.diagnostics.push(Diagnostic { message, span: self.at });
                    }
                }
                fields.iter_mut().for_each(|(_, value)| self.expression(value));
            }
            Expr::EnumVariant { enum_name, arguments, .. } => {
                if !self.type_parameters.contains(enum_name) {
                    self.type_in_expression(enum_name);
                }
                arguments.iter_mut().for_each(|argument| self.expression(argument));
                self.type_member(expression);
            }
            Expr::Match { subject, arms } => {
                self.expression(subject);
                for arm in arms {
                    if let Some(name) = &mut arm.enum_name {
                        self.type_in_expression(name);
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
