//! What a library tells the program that loads it: its functions, what it needs from that
//! program, and how its structs are laid out in memory. The library holds it as JSON, in
//! the zero-terminated text `xenith_interface`.

use super::analyzer::display_type;
use super::check::TypedProgram;
use super::syntax::{Function, Program, Type};
use std::collections::HashMap;

/// The functions that a library offers: those its main file exports, in source order.
pub fn exports(program: &Program) -> impl Iterator<Item = &Function> {
    program.functions.iter().filter(|function| {
        function.exported
            && !function.external
            && function.type_params.is_empty()
            && function.file == program.file
            && !function.name.contains("__")
    })
}

/// A program without `main` is a library, if it offers anything.
pub fn is_library(program: &Program) -> bool {
    !program.functions.iter().any(|function| function.name == "main")
        && exports(program).next().is_some()
}

/// The functions that a program expects from the one that loads it. Their positions are
/// the numbers it calls them by.
pub fn externals(program: &Program) -> impl Iterator<Item = &Function> {
    program
        .functions
        .iter()
        .filter(|function| function.external && function.type_params.is_empty())
}

pub fn export_symbol(name: &str) -> String {
    format!("xenith_export_{name}")
}

/// `layout` gives the size of a type, and the offset and size of each of its values.
///
/// A struct's values lie one after another, each at the next multiple of its own size,
/// and a struct inside another is its values in a row: so where its values are depends
/// on where it starts. `lanes` gives the sizes of a field's values, with which a reader
/// can place them wherever the field's struct is.
pub fn describe(
    program: &TypedProgram,
    layout: impl Fn(&Type) -> (u32, Vec<(i32, u32)>),
) -> String {
    let functions: Vec<_> = exports(&program.0).map(function).collect();
    let externals: Vec<_> = externals(&program.0).map(function).collect();
    let files: HashMap<_, _> = program
        .0
        .structs
        .iter()
        .map(|structure| (&structure.name, &structure.file))
        .collect();
    let mut names: Vec<_> = program
        .2
        .iter()
        .filter(|(_, layout)| layout.variants.is_none())
        .map(|(name, _)| name)
        .collect();
    names.sort();
    let structs: Vec<_> = names
        .into_iter()
        .map(|name| {
            let (size, offsets) = layout(&Type::Named(name.clone()));
            let mut first = 0;
            let fields: Vec<_> = program.2[name]
                .fields
                .iter()
                .map(|(field, ty)| {
                    let offset = offsets.get(first).map_or(size as i32, |(offset, _)| *offset);
                    let lanes: Vec<u32> = layout(ty).1.iter().map(|(_, size)| *size).collect();
                    first += lanes.len();
                    serde_json::json!({
                        "name": field, "type": display_type(ty), "offset": offset,
                        "lanes": lanes,
                    })
                })
                .collect();
            serde_json::json!({
                "name": name, "file": files.get(name), "size": size, "fields": fields,
            })
        })
        .collect();
    serde_json::json!({
        "version": 1, "functions": functions, "externals": externals, "structs": structs,
    })
    .to_string()
}

fn function(function: &Function) -> serde_json::Value {
    let name = function.name.split("__generic__").next().unwrap_or_default();
    let parameters: Vec<_> = function
        .params
        .iter()
        .map(|parameter| {
            serde_json::json!({
                "name": parameter.name,
                "type": display_type(&parameter.ty),
                "mutable": parameter.mutable,
            })
        })
        .collect();
    serde_json::json!({
        "name": name, "parameters": parameters, "result": display_type(&function.result),
    })
}
