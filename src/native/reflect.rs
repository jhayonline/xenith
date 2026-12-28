//! `std::types`: what a program can find out about a type. The answers are written into the
//! program when it is compiled, so asking costs nothing when it runs.

use super::analyzer::display_type;
use super::check::visit_exprs_post_mut;
use super::generics;
use super::names;
use super::syntax::{Diagnostic, Expr, Field, Program, Span, Struct, Type, unlocated};
use std::collections::HashMap;

/// The calls that `std::types` makes, each with the type it asks about.
pub const FIELDS: &str = "type_fields";
pub const NAME: &str = "type_name";
pub const ID: &str = "type_id";

const FIELD_INFO: &str = "FieldInfo$std~types$";
const ALIAS_INFO: &str = "AliasInfo$std~types$";

/// Puts the answers in the place of the questions.
pub fn answer(program: &mut Program) -> Vec<Diagnostic> {
    let structs: HashMap<String, Struct> =
        program.structs.iter().map(|item| (item.name.clone(), item.clone())).collect();
    let mut errors = Vec::new();
    for function in &mut program.functions {
        visit_exprs_post_mut(&mut function.body, &mut |expression| {
            let Expr::Call { name, type_arguments, .. } = &*expression else { return };
            let [ty] = type_arguments.as_slice() else { return };
            *expression = match name.as_str() {
                NAME => text(names::display(&display_type(ty))),
                ID => text(display_type(ty)),
                FIELDS => match struct_of(ty, &structs) {
                    Some(structure) => list(structure.fields.iter().map(describe).collect()),
                    None => {
                        errors.push(Diagnostic {
                            message: format!("`fields_of` needs a struct, but is given `{}`", display_type(ty)),
                            span: None,
                        });
                        list(Vec::new())
                    }
                },
                _ => return,
            };
        });
    }
    errors
}

fn struct_of<'a>(ty: &Type, structs: &'a HashMap<String, Struct>) -> Option<&'a Struct> {
    match ty {
        Type::Named(name) => structs.get(name),
        _ => None,
    }
}

fn describe(field: &Field) -> Expr {
    let fields = [
        ("name", text(field.name.clone())),
        ("holds", text(names::display(&display_type(&field.ty)))),
        ("aliases", list(aliases(field))),
        ("constant", Expr::Bool(field.constant)),
        ("default", default(field)),
    ];
    structure(FIELD_INFO, fields)
}

/// The aliases that a field is declared with, from the outside in.
fn aliases(field: &Field) -> Vec<Expr> {
    let names = field.aliases.iter().filter_map(|alias| match alias {
        Type::Named(name) => Some(name),
        _ => None,
    });
    names
        .map(|name| {
            let (alias, arguments) = generics::parts(name).unwrap_or((name, Vec::new()));
            let arguments = arguments.iter().map(|ty| text(display_type(ty))).collect();
            structure(ALIAS_INFO, [("name", text(names::plain(alias).to_owned())), ("arguments", list(arguments))])
        })
        .collect()
}

fn structure<const N: usize>(name: &str, fields: [(&str, Expr); N]) -> Expr {
    Expr::StructLiteral {
        name: name.into(),
        fields: fields.into_iter().map(|(name, value)| (name.to_owned(), value)).collect(),
    }
}

/// The default as JSON, for a text, number or bool.
fn default(field: &Field) -> Expr {
    let simple = matches!(field.ty, Type::String | Type::I32 | Type::I64 | Type::Float | Type::Bool);
    match field.default.as_ref().filter(|_| simple) {
        Some(value) => call("Some", vec![call("serialize", vec![unlocated(value).clone()])]),
        None => Expr::Name("None".into()),
    }
}

fn text(value: String) -> Expr {
    Expr::String(value)
}

fn list(items: Vec<Expr>) -> Expr {
    Expr::List(items, Span::new(0, 0))
}

fn call(name: &str, arguments: Vec<Expr>) -> Expr {
    Expr::Call {
        name: name.into(),
        method: false,
        type_arguments: Vec::new(),
        arguments,
        span: Span::new(0, 0),
    }
}
