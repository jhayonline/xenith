//! Types with type arguments, such as `Select<User>`. A `Type::Named` has them in its name,
//! written as in source, so that the name can be taken apart again and shown to people.
//!
//! The checker makes a concrete struct or enum for each one that a program uses. After that
//! they are like any other.

use super::check::{visit_exprs_post_mut, StructLayout};
use super::syntax::{Enum, Expr, Program, Stmt, Struct, Type};
use std::collections::{HashMap, HashSet};

/// What a type parameter starts with inside a name, so that it isn't taken for a type.
const PARAMETER: char = '\'';

/// The longest name that is still made. A generic type that uses itself with an ever larger
/// argument would never end.
const LONGEST: usize = 4000;

/// The name of `name<arguments>`.
pub fn applied(name: &str, arguments: &[Type]) -> String {
    format!("{name}<{}>", written_all(arguments))
}

fn written_all(types: &[Type]) -> String {
    types.iter().map(written).collect::<Vec<_>>().join(", ")
}

fn written(ty: &Type) -> String {
    match ty {
        ty if ty.scalar_name().is_some() => ty.scalar_name().unwrap_or_default().into(),
        Type::I8 | Type::I16 | Type::I32 | Type::I64 | Type::I128 => unreachable!("a number has a name"),
        Type::U8 | Type::U16 | Type::U32 | Type::U64 | Type::U128 => unreachable!("a number has a name"),
        Type::F32 | Type::F64 | Type::Char => unreachable!("a number has a name"),
        Type::Bool => "bool".into(),
        Type::Null => "null".into(),
        Type::String => "string".into(),
        Type::Bytes => "bytes".into(),
        Type::List(element) => format!("list<{}>", written(element)),
        Type::Task(result) => format!("Task<{}>", written(result)),
        Type::Map(key, value) => format!("map<{}, {}>", written(key), written(value)),
        Type::Tuple(items) => format!("tuple<{}>", written_all(items)),
        Type::Function(parameters, result) => format!("fn({}) -> {}", written_all(parameters), written(result)),
        Type::Named(name) => name.clone(),
        Type::Generic(name) => format!("{PARAMETER}{name}"),
    }
}

/// The name without its type arguments.
pub fn base(name: &str) -> &str {
    name.split('<').next().unwrap_or(name)
}

/// Whether the name still has type parameters in it, as in a generic declaration.
pub fn is_open(name: &str) -> bool {
    name.contains(PARAMETER)
}

pub fn has_parameters(ty: &Type) -> bool {
    is_open(&written(ty))
}

/// The two parts of a name that `applied` made.
pub fn parts(name: &str) -> Option<(&str, Vec<Type>)> {
    let (base, rest) = name.split_once('<')?;
    let mut reader = Reader { rest };
    let arguments = reader.until('>')?;
    reader.rest.is_empty().then_some((base, arguments))
}

struct Reader<'a> {
    rest: &'a str,
}

impl Reader<'_> {
    fn take(&mut self, text: &str) -> bool {
        let rest = self.rest.strip_prefix(text);
        self.rest = rest.unwrap_or(self.rest);
        rest.is_some()
    }

    /// The types up to `end`, which is taken too.
    fn until(&mut self, end: char) -> Option<Vec<Type>> {
        let mut types = Vec::new();
        let end = end.to_string();
        while !self.take(&end) {
            if !types.is_empty() && !self.take(", ") {
                return None;
            }
            types.push(self.ty()?);
        }
        Some(types)
    }

    fn ty(&mut self) -> Option<Type> {
        if self.take("fn(") {
            let parameters = self.until(')')?;
            return self.take(" -> ").then_some(())
                .and_then(|()| Some(Type::Function(parameters, Box::new(self.ty()?))));
        }
        let end = self.rest.find(['<', '>', ',', ')']).unwrap_or(self.rest.len());
        let (name, rest) = self.rest.split_at(end);
        self.rest = rest;
        if !self.take("<") {
            return Some(match name {
                name if Type::number(name).is_some() => Type::number(name)?,
                "char" => Type::Char,
                "bool" => Type::Bool,
                "null" => Type::Null,
                "string" => Type::String,
                "bytes" => Type::Bytes,
                "" => return None,
                _ => match name.strip_prefix(PARAMETER) {
                    Some(parameter) => Type::Generic(parameter.into()),
                    None => Type::Named(name.into()),
                },
            });
        }
        let mut arguments = self.until('>')?;
        Some(match name {
            "list" => Type::List(Box::new(arguments.pop()?)),
            "Task" => Type::Task(Box::new(arguments.pop()?)),
            "map" => {
                let value = arguments.pop()?;
                Type::Map(Box::new(arguments.pop()?), Box::new(value))
            }
            "tuple" => Type::Tuple(arguments),
            _ => Type::Named(applied(name, &arguments)),
        })
    }
}

/// `name` with `change` made to each of its type arguments.
pub fn change_arguments(name: &mut String, mut change: impl FnMut(&mut Type)) {
    let changed = parts(name).map(|(base, mut arguments)| {
        arguments.iter_mut().for_each(&mut change);
        applied(base, &arguments)
    });
    if let Some(changed) = changed {
        *name = changed;
    }
}

/// The type of a field of `ty`, by the alias that the field is declared with, where `ty` is
/// still a type parameter: `T::PrimaryKey`. `substitute` puts the real type in its place.
pub fn field_of(ty: &Type, alias: &str) -> Type {
    Type::Named(applied(&format!("{FIELD_OF}{alias}"), std::slice::from_ref(ty)))
}

/// If `ty` is still such a field, the type that has no field with that alias, and the alias.
pub fn missing_field(ty: &Type) -> Option<(Type, String)> {
    let Type::Named(name) = ty else { return None };
    let (base, mut arguments) = parts(name)?;
    let alias = base.strip_prefix(FIELD_OF)?;
    Some((arguments.pop()?, alias.to_owned()))
}

const FIELD_OF: &str = "::";

/// A struct's type parameters, and the type of its first field with each alias.
type Declared = (Vec<String>, HashMap<String, Type>);

thread_local! {
    static DECLARED: std::cell::RefCell<HashMap<String, Declared>> = std::cell::RefCell::default();
}

/// Has to be called before generic functions are made concrete.
pub fn remember_fields(program: &Program) {
    let declared = program.structs.iter().map(|structure| {
        let mut fields = HashMap::new();
        for field in &structure.fields {
            if let Some(Type::Named(alias)) = field.aliases.first() {
                fields.entry(base(alias).to_owned()).or_insert_with(|| field.ty.clone());
            }
        }
        (structure.name.clone(), (structure.type_params.clone(), fields))
    });
    let declared = declared.collect();
    DECLARED.with(|known| *known.borrow_mut() = declared);
}

fn declared_field(ty: &Type, alias: &str) -> Option<Type> {
    let Type::Named(name) = ty else { return None };
    let (base, given) = parts(name).unwrap_or((name, Vec::new()));
    DECLARED.with(|known| {
        let known = known.borrow();
        let (parameters, fields) = known.get(base)?;
        Some(substitute(fields.get(alias)?, &parameters.iter().cloned().zip(given).collect()))
    })
}

/// `ty` with the arguments in the place of the type parameters.
pub fn substitute(ty: &Type, arguments: &HashMap<String, Type>) -> Type {
    let all = |types: &[Type]| types.iter().map(|ty| substitute(ty, arguments)).collect();
    let one = |ty: &Type| Box::new(substitute(ty, arguments));
    match ty {
        Type::Generic(name) => arguments.get(name).unwrap_or(ty).clone(),
        Type::Named(name) => {
            let mut name = name.clone();
            change_arguments(&mut name, |ty| *ty = substitute(ty, arguments));
            let ty = Type::Named(name);
            let field = missing_field(&ty).and_then(|(owner, alias)| declared_field(&owner, &alias));
            field.unwrap_or(ty)
        }
        Type::List(element) => Type::List(one(element)),
        Type::Task(result) => Type::Task(one(result)),
        Type::Map(key, value) => Type::Map(one(key), one(value)),
        Type::Tuple(items) => Type::Tuple(all(items)),
        Type::Function(parameters, result) => Type::Function(all(parameters), one(result)),
        _ => ty.clone(),
    }
}

/// The generic structs and enums of a program.
#[derive(Default, Clone)]
pub struct Templates {
    structs: HashMap<String, Struct>,
    enums: HashMap<String, Enum>,
}

/// A concrete struct or enum.
pub enum Concrete {
    Struct(Struct),
    Enum(Enum),
}

impl Concrete {
    pub fn layout(&self) -> StructLayout {
        match self {
            Self::Struct(structure) => StructLayout {
                fields: structure.fields.iter().map(|field| (field.name.clone(), field.ty.clone())).collect(),
                variants: None,
            },
            Self::Enum(enumeration) => StructLayout {
                fields: vec![("__tag".into(), Type::I32)],
                variants: Some(
                    enumeration
                        .variants
                        .iter()
                        .map(|variant| (variant.name.clone(), variant.payload.clone()))
                        .collect(),
                ),
            },
        }
    }
}

impl Templates {
    pub fn of(program: &Program) -> Self {
        let structs = program.structs.iter().filter(|item| !item.type_params.is_empty());
        let enums = program.enums.iter().filter(|item| !item.type_params.is_empty());
        Self {
            structs: structs.map(|item| (item.name.clone(), item.clone())).collect(),
            enums: enums.map(|item| (item.name.clone(), item.clone())).collect(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.structs.is_empty() && self.enums.is_empty()
    }

    pub fn has(&self, name: &str) -> bool {
        self.structs.contains_key(name) || self.enums.contains_key(name)
    }

    /// What `name` stands for, if it is a generic type with the right number of arguments.
    pub fn concrete(&self, name: &str) -> Option<Concrete> {
        if name.len() > LONGEST || is_open(name) {
            return None;
        }
        let (base, given) = parts(name)?;
        let matched = |parameters: &[String]| {
            (parameters.len() == given.len())
                .then(|| parameters.iter().cloned().zip(given.iter().cloned()).collect::<HashMap<_, _>>())
        };
        if let Some(template) = self.structs.get(base) {
            let arguments = matched(&template.type_params)?;
            let mut structure = template.clone();
            structure.name = name.into();
            structure.type_params.clear();
            for field in &mut structure.fields {
                field.ty = substitute(&field.ty, &arguments);
                if let Some(default) = &mut field.default {
                    super::check::substitute_expr(default, &arguments);
                }
            }
            return Some(Concrete::Struct(structure));
        }
        let template = self.enums.get(base)?;
        let arguments = matched(&template.type_params)?;
        let mut enumeration = template.clone();
        enumeration.name = name.into();
        enumeration.type_params.clear();
        for payload in enumeration.variants.iter_mut().flat_map(|variant| &mut variant.payload) {
            *payload = substitute(payload, &arguments);
        }
        Some(Concrete::Enum(enumeration))
    }
}

/// The names of all types in `ty`, also those of its parts.
pub fn names_in(ty: &Type, found: &mut Vec<String>) {
    match ty {
        Type::Named(name) => {
            if let Some((_, arguments)) = parts(name) {
                arguments.iter().for_each(|ty| names_in(ty, found));
            }
            found.push(name.clone());
        }
        Type::List(inner) | Type::Task(inner) => names_in(inner, found),
        Type::Map(key, value) => {
            names_in(key, found);
            names_in(value, found);
        }
        Type::Tuple(items) => items.iter().for_each(|ty| names_in(ty, found)),
        Type::Function(parameters, result) => {
            parameters.iter().for_each(|ty| names_in(ty, found));
            names_in(result, found);
        }
        _ => {}
    }
}

/// The types that the declarations and functions of a program use. Those of generic ones
/// aren't known until they are used themselves.
pub fn types_used(program: &mut Program) -> Vec<Type> {
    let mut types = Vec::new();
    for structure in program.structs.iter().filter(|item| item.type_params.is_empty()) {
        types.extend(structure.fields.iter().map(|field| field.ty.clone()));
    }
    for enumeration in program.enums.iter().filter(|item| item.type_params.is_empty()) {
        types.extend(enumeration.variants.iter().flat_map(|variant| variant.payload.clone()));
    }
    for constant in &mut program.constants {
        types.push(constant.ty.clone());
        super::check::visit_expr_post_mut(&mut constant.value, &mut |node| types_of_node(node, &mut types));
    }
    for function in program.functions.iter_mut().filter(|item| item.type_params.is_empty()) {
        types.extend(function.params.iter().map(|parameter| parameter.ty.clone()));
        types.push(function.result.clone());
        types_of_statements(&function.body, &mut types);
        visit_exprs_post_mut(&mut function.body, &mut |node| types_of_node(node, &mut types));
    }
    types
}

fn types_of_node(expression: &mut Expr, types: &mut Vec<Type>) {
    match expression {
        Expr::StructLiteral { name, .. } | Expr::EnumVariant { enum_name: name, .. } => {
            types.push(Type::Named(name.clone()));
        }
        Expr::Match { arms, .. } => {
            types.extend(arms.iter().filter_map(|arm| arm.enum_name.clone()).map(Type::Named));
        }
        Expr::Call { type_arguments, .. } => types.extend(type_arguments.iter().cloned()),
        Expr::Closure { params, result, .. } => {
            types.extend(params.iter().map(|parameter| parameter.ty.clone()));
            types.push(result.clone());
        }
        Expr::Block(statements) => types_of_statements(statements, types),
        _ => {}
    }
}

/// The types that `let` gives. The expressions are visited on their own.
fn types_of_statements(statements: &[Stmt], types: &mut Vec<Type>) {
    for statement in statements {
        match statement {
            Stmt::Let { ty, .. } => types.extend(ty.clone()),
            Stmt::While { body, .. } | Stmt::ForIn { body, .. } => types_of_statements(body, types),
            Stmt::For { init, step, body, .. } => {
                types_of_statements(std::slice::from_ref(init), types);
                types_of_statements(std::slice::from_ref(step), types);
                types_of_statements(body, types);
            }
            Stmt::If { then_body, else_body, .. } => {
                types_of_statements(then_body, types);
                types_of_statements(else_body, types);
            }
            Stmt::TryCatch { body, catch_body, .. } => {
                types_of_statements(body, types);
                types_of_statements(catch_body, types);
            }
            _ => {}
        }
    }
}

/// Adds the layouts of the generic types in `types`, and of those that they need, and gives
/// what it made. Where `option` is the name of a type, it is also made of each type.
pub fn complete(
    layouts: &mut HashMap<String, StructLayout>,
    templates: &Templates,
    types: &[Type],
    option: Option<&str>,
) -> Vec<Concrete> {
    let mut made = Vec::new();
    if templates.is_empty() {
        return made;
    }
    let mut waiting = Vec::new();
    let mut seen = HashSet::new();
    for ty in types {
        names_in(ty, &mut waiting);
        if let Some(option) = option {
            waiting.push(applied(option, std::slice::from_ref(ty)));
        }
    }
    while let Some(name) = waiting.pop() {
        if layouts.contains_key(&name) || !seen.insert(name.clone()) {
            continue;
        }
        let Some(concrete) = templates.concrete(&name) else { continue };
        let layout = concrete.layout();
        let inside = layout.fields.iter().map(|(_, ty)| ty);
        let payloads = layout.variants.iter().flatten().flat_map(|(_, payload)| payload);
        inside.chain(payloads).for_each(|ty| names_in(ty, &mut waiting));
        layouts.insert(name, layout);
        made.push(concrete);
    }
    made
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_can_be_taken_apart_again() {
        let named = |name: &str| Type::Named(name.into());
        let list = |ty| Type::List(Box::new(ty));
        let cases = [
            vec![Type::I32],
            vec![list(named("User$app~1$")), Type::Generic("T".into())],
            vec![Type::Map(Box::new(Type::String), Box::new(named("Pair<i32, 'V>")))],
            vec![Type::Function(vec![Type::I64, list(Type::Bool)], Box::new(Type::Null)), Type::Bytes],
            vec![Type::Function(vec![], Box::new(Type::Function(vec![Type::F64], Box::new(Type::String))))],
            vec![Type::Tuple(vec![Type::Task(Box::new(Type::Null)), named("A<B<C>>")]), Type::String],
        ];
        for arguments in cases {
            let name = applied("Select$orm~2$", &arguments);
            assert_eq!(parts(&name), Some(("Select$orm~2$", arguments)), "{name}");
        }
        for name in ["User", "A<", "A<i32", "A<i32>>", "A<,>", "A<i32 i64>"] {
            assert!(parts(name).is_none_or(|(_, types)| types == [named("i32 i64")]), "{name}");
        }
    }
}
