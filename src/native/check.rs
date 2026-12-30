use super::generics::{self, Templates};
use super::names;
use super::syntax::*;
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, PartialEq)]
pub struct FunctionSignature {
    pub parameters: Vec<Type>,
    pub result: Type,
}
#[derive(Debug, Clone, PartialEq)]
pub struct StructLayout {
    pub fields: Vec<(String, Type)>,
    pub variants: Option<Vec<(String, Vec<Type>)>>,
}

/// What is wrong with a program that has nowhere to start.
pub const MISSING_MAIN: &str = "expected exactly one main";

#[derive(Debug, Clone)]
pub struct TypedProgram(
    pub Program,
    pub HashMap<String, FunctionSignature>,
    pub HashMap<String, StructLayout>,
);

#[derive(Debug, Clone)]
pub struct LocatedDiagnostic {
    pub file: Option<String>,
    pub diagnostic: Diagnostic,
}

fn display_optional_type(ty: Option<&Type>) -> String {
    ty.map(super::analyzer::display_type)
        .unwrap_or_else(|| "unknown because an earlier expression is invalid".into())
}

#[derive(Default)]
struct Flow {
    returns: bool,
    breaks_loop: bool,
    can_fall_through: bool,
}

pub fn check(program: &Program) -> Result<TypedProgram, Vec<Diagnostic>> {
    check_incremental(program, None)
}

/// Check a project while reusing body checks from a previous successful
/// analysis when global signatures/layouts and an individual function body
/// have not changed. The returned program is always built from `program`.
pub fn check_incremental(
    program: &Program,
    previous: Option<&TypedProgram>,
) -> Result<TypedProgram, Vec<Diagnostic>> {
    check_incremental_with_files(program, previous)
        .map_err(|errors| errors.into_iter().map(|error| error.diagnostic).collect())
}

/// Incremental type checking that retains the source file responsible for
/// diagnostics produced while checking individual functions.
pub fn check_incremental_with_files(
    program: &Program,
    previous: Option<&TypedProgram>,
) -> Result<TypedProgram, Vec<LocatedDiagnostic>> {
    check_with_stats(program, previous).map(|(typed, _)| typed).map_err(|mut errors| {
        for error in &mut errors {
            error.diagnostic.message = names::display(&error.diagnostic.message);
        }
        errors
    })
}

/// `Option<T>` is built in: `Some(value)` or `None`, for a value that may be
/// absent. A program that declares its own `Option` keeps it.
const OPTION_SOURCE: &str = "enum Option<T> { Some(T), None }";

/// `User::email` is a `Field<User, string>`: which field of which struct, and what it holds.
const FIELD_SOURCE: &str = "struct Field<S, T> { name: string }";

fn declares_type(program: &Program, name: &str) -> bool {
    program.structs.iter().any(|structure| structure.name == name)
        || program.enums.iter().any(|enumeration| enumeration.name == name)
}

fn with_option_enum(program: &Program) -> Program {
    let mut program = program.clone();
    let prelude = parse(std::path::Path::new("std::option"), OPTION_SOURCE)
        .expect("the Option declaration parses");
    program.enums.extend(prelude.enums);
    program
}

fn with_field_struct(program: &Program) -> Program {
    let mut program = program.clone();
    let prelude = parse(std::path::Path::new("std::field"), FIELD_SOURCE)
        .expect("the Field declaration parses");
    program.structs.extend(prelude.structs);
    program
}

/// Makes two functions of each `async` one: its body, and one that starts this as a task
/// and has its name. `main` is only started by the system, which waits for it.
fn with_starters(program: &Program) -> Program {
    let mut program = program.clone();
    let mut bodies = Vec::new();
    for function in &mut program.functions {
        if !std::mem::take(&mut function.asynchronous) || function.name == "main" {
            continue;
        }
        let mut body = function.clone();
        // It has the same name in messages.
        body.name = match function.name.strip_suffix('$') {
            Some(name) => format!("{name}~async$"),
            None => format!("{}$main~async$", function.name),
        };
        let work = Expr::Call {
            name: body.name.clone(),
            method: false,
            type_arguments: function.type_params.iter().cloned().map(Type::Generic).collect(),
            arguments: function.params.iter().map(|param| Expr::Name(param.name.clone())).collect(),
            span: Span::new(0, 0),
        };
        function.body = start_task(&function.result, work);
        function.result = Type::Task(Box::new(function.result.clone()));
        // A program that loads this one as a library waits for the result.
        function.exported = false;
        bodies.push(body);
    }
    program.functions.extend(bodies);
    program
}

thread_local! {
    /// Whether generic functions are checked as they are written: see `check_generic_bodies`.
    static AS_WRITTEN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// The type parameters that have a type of their own name for that.
    static PARAMETER_TYPES: std::cell::RefCell<HashSet<String>> = std::cell::RefCell::default();
}

/// Checks each generic function as it is written, so that `hints` knows the types of the
/// names in one that nothing calls, and which of them follow its type parameters.
///
/// A build checks a generic function once for each set of types it is called with, and
/// never by itself. Here each type parameter is a struct of the same name with nothing in
/// it, so `let item = items[0];` in `first<T>` is found to be a `T`. What such a struct
/// can't do is an error that means nothing, so no error of this check is reported: the
/// ones to report are those of `check`.
pub fn check_generic_bodies(program: &Program) {
    if program.functions.iter().all(|function| function.type_params.is_empty()) {
        return;
    }
    let mut program = program.clone();
    // The others were checked already, and what they call is of no use here.
    for function in &mut program.functions {
        if function.type_params.is_empty() {
            function.body.clear();
        }
    }
    AS_WRITTEN.with(|written| written.set(true));
    // The checker was not written for types like these. If it gives up, there are no hints.
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| check_with_stats(&program, None)));
    AS_WRITTEN.with(|written| written.set(false));
}

/// `program` with a struct for each type parameter of its generic functions, which has
/// the parameter's name and nothing in it. A parameter named like a type gets none.
fn with_parameter_types(program: &Program) -> Program {
    let mut program = program.clone();
    let mut names: Vec<&String> = program.functions.iter().flat_map(|function| &function.type_params).collect();
    names.sort();
    names.dedup();
    let taken = |name: &String| {
        declares_type(&program, name) || program.aliases.iter().any(|alias| alias.name == **name)
    };
    let names: Vec<String> = names.into_iter().filter(|name| !taken(name)).cloned().collect();
    let source: String = names.iter().map(|name| format!("struct {name} {{}}\n")).collect();
    if let Ok(declared) = parse(std::path::Path::new("std::parameters"), &source) {
        program.structs.extend(declared.structs);
        PARAMETER_TYPES.with(|types| *types.borrow_mut() = names.into_iter().collect());
    }
    program
}

/// A copy of the generic function `template` in which each type parameter is the struct
/// that `with_parameter_types` made for it.
fn specialize_as_written(
    template: &Function,
    signatures: &mut HashMap<String, FunctionSignature>,
    cache: &mut HashMap<(String, String), String>,
    generated: &mut Vec<Function>,
) {
    let known = PARAMETER_TYPES.with(|types| template.type_params.iter().all(|name| types.borrow().contains(name)));
    if !known {
        return;
    }
    let concrete: Vec<Type> = template.type_params.iter().cloned().map(Type::Named).collect();
    let key_text = specialization_key(&concrete);
    let key = (template.name.clone(), key_text.clone());
    if cache.contains_key(&key) {
        return;
    }
    let mangled = format!("{}__generic__{}", template.name, key_text);
    cache.insert(key, mangled.clone());
    let given: Vec<(String, Type)> = template.type_params.iter().cloned().zip(concrete).collect();
    super::hints::specialized(&mangled, given.clone());
    let substitutions: HashMap<String, Type> = given.into_iter().collect();
    let mut specialized = template.clone();
    specialized.name = mangled.clone();
    specialized.type_params.clear();
    for parameter in &mut specialized.params {
        parameter.ty = generics::substitute(&parameter.ty, &substitutions);
    }
    specialized.result = generics::substitute(&specialized.result, &substitutions);
    signatures.insert(
        mangled,
        FunctionSignature {
            parameters: specialized.params.iter().map(|parameter| parameter.ty.clone()).collect(),
            result: specialized.result.clone(),
        },
    );
    substitute_statements(&mut specialized.body, &substitutions);
    generated.push(specialized);
}

fn check_with_stats(
    program: &Program,
    previous: Option<&TypedProgram>,
) -> Result<(TypedProgram, usize), Vec<LocatedDiagnostic>> {
    let mut errors = vec![];
    TYPED_LITERALS.with(|typed| typed.borrow_mut().clear());
    super::hints::clear();
    JSON_ENCODE_CALLS.with(|calls| calls.borrow_mut().clear());
    ANONYMOUS_STRUCTS.with(|structs| structs.borrow_mut().clear());
    LIST_CONCATS.with(|concats| concats.borrow_mut().clear());
    TYPE_CALLS.with(|calls| calls.borrow_mut().clear());
    LIST_CALLS.with(|calls| calls.borrow_mut().clear());
    AWAITED_LISTS.with(|calls| calls.borrow_mut().clear());
    DEFAULTED_FIELDS.with(|fields| fields.borrow_mut().clear());
    CONSTANTS.with(|constants| constants.borrow_mut().clear());
    CONSTANT_USES.with(|uses| uses.borrow_mut().clear());
    EMPTY_LITERALS.with(|literals| literals.borrow_mut().clear());
    METHODS.with(|methods| methods.borrow_mut().clear());
    CONTEXTUAL_VARIANTS.with(|variants| variants.borrow_mut().clear());
    let alone;
    let program = if program.linked {
        program
    } else {
        alone = names::link_alone(program).map_err(|diagnostics| {
            diagnostics
                .into_iter()
                .map(|diagnostic| LocatedDiagnostic { file: None, diagnostic })
                .collect::<Vec<_>>()
        })?;
        &alone
    };
    let with_option;
    let program = if declares_type(program, "Option") {
        program
    } else {
        with_option = with_option_enum(program);
        &with_option
    };
    let with_field;
    let program = if declares_type(program, names::FIELD) {
        program
    } else {
        with_field = with_field_struct(program);
        &with_field
    };
    let as_written = AS_WRITTEN.with(|written| written.get());
    let with_parameters;
    let program = if as_written {
        with_parameters = with_parameter_types(program);
        &with_parameters
    } else {
        program
    };
    let started;
    let program = if program.functions.iter().any(|function| function.asynchronous) {
        started = with_starters(program);
        &started
    } else {
        program
    };
    names::remember_structs(program);
    generics::remember_fields(program);
    let mut layout_errors = Vec::new();
    let mut layouts = layouts(program, &mut layout_errors);
    TEMPLATES.with(|templates| *templates.borrow_mut() = Templates::of(program));
    let mut program = match monomorphize(program, &layouts) {
        Ok(program) => program,
        Err(errors) => return Err(errors),
    };
    complete_layouts(&mut program, &mut layouts);
    errors.extend(super::reflect::answer(&mut program));
    finish_layouts(&mut layouts, &mut layout_errors);
    STARTED.with(|started| {
        *started.borrow_mut() = program
            .functions
            .iter()
            .filter_map(|function| Some((function.name.clone(), started_function(&function.body)?.to_owned())))
            .collect();
    });
    let mut signatures = signatures(&program, &mut errors);
    remember_text_types(&layouts, &signatures);
    errors.extend(layout_errors);
    for name in layouts.keys() {
        signatures.remove(&format!("{name}__all"));
        signatures.remove(&format!("{name}__filter"));
    }
    let reusable = previous.filter(|previous| previous.1 == signatures && previous.2 == layouts);
    let reusable_functions: HashMap<(String, String), String> = reusable
        .into_iter()
        .flat_map(|previous| previous.0.functions.iter())
        .map(|function| {
            (
                (function.file.clone(), function.name.clone()),
                function_fingerprint(function),
            )
        })
        .collect();
    let mains: Vec<_> = program
        .functions
        .iter()
        .filter(|f| f.name == "main")
        .collect();
    if super::interface::is_library(&program) {
        // Another program calls its functions.
    } else if mains.len() != 1 {
        errors.push(Diagnostic {
            message: MISSING_MAIN.into(),
            span: None,
        });
    } else {
        let main = mains[0];
        if !main.params.is_empty() {
            errors.push(Diagnostic {
                message: "main takes no parameters".into(),
                span: None,
            });
        }
        if main.result != Type::I32 {
            errors.push(Diagnostic {
                message: "main must return -> i32".into(),
                span: None,
            });
        }
    }
    let mut error_files = vec![None; errors.len()];
    // Field defaults: fill struct literals inside the defaults themselves,
    // check each default once at its declaration, then write the valid ones
    // into every struct literal in a function body that leaves the field out.
    // Filling in happens before the bodies are checked, so the filled values
    // are checked, and their literals typed, like anything written there.
    let raw_defaults: HashMap<String, Vec<(String, Expr)>> = program
        .structs
        .iter()
        .filter(|structure| structure.type_params.is_empty())
        .map(|structure| {
            let fields = structure
                .fields
                .iter()
                .filter_map(|field| {
                    let mut default = field.default.clone()?;
                    name_anonymous_structs(&mut default, &field.ty, &layouts);
                    Some((field.name.clone(), default))
                })
                .collect();
            (structure.name.clone(), fields)
        })
        .collect();
    let variant_names: HashSet<String> = layouts
        .values()
        .filter_map(|layout| layout.variants.as_ref())
        .flatten()
        .map(|(name, _)| name.clone())
        .filter(|name| !signatures.contains_key(name))
        .collect();
    let mut defaults: HashMap<String, Vec<(String, Expr)>> = HashMap::new();
    for structure in program.structs.iter().filter(|structure| structure.type_params.is_empty()) {
        for field in &structure.fields {
            let Some(default) = &field.default else {
                continue;
            };
            let mut default = default.clone();
            name_anonymous_structs(&mut default, &field.ty, &layouts);
            let recursive =
                fill_struct_defaults(&mut default, &raw_defaults, &mut vec![structure.name.clone()]);
            let message = if recursive {
                Some(format!(
                    "default for field `{}` of `{}` builds a `{}` from its own defaults, which would never end",
                    field.name, structure.name, structure.name
                ))
            } else if !constant_default(&default, &variant_names) {
                Some(format!(
                    "default for field `{}` of `{}` must be a constant: a literal, an enum variant, or a list, map or struct of constants",
                    field.name, structure.name
                ))
            } else {
                match field_value_type(&default, Some(&field.ty), &HashMap::new(), &signatures, &layouts, &mut errors) {
                    Some(ty) if ty == field.ty => None,
                    found => Some(format!(
                        "default for field `{}` of `{}` has type `{}`, but the field is `{}`",
                        field.name,
                        structure.name,
                        display_optional_type(found.as_ref()),
                        super::analyzer::display_type(&field.ty),
                    )),
                }
            };
            match message {
                Some(message) => errors.push(Diagnostic {
                    message,
                    span: expression_span(&default),
                }),
                None => {
                    // Typed now, so a copy can go into an unnamed struct
                    // literal after its function has been checked.
                    let rewrites = Rewrites::take();
                    visit_expr_post_mut(&mut default, &mut |node| apply_rewrite(node, &rewrites, &HashMap::new()));
                    defaults
                        .entry(structure.name.clone())
                        .or_default()
                        .push((field.name.clone(), default));
                }
            }
            error_files.resize(errors.len(), Some(structure.file.clone()));
        }
    }
    let _ = Rewrites::take();
    DEFAULTED_FIELDS.with(|fields| {
        *fields.borrow_mut() = defaults
            .iter()
            .map(|(name, fields)| (name.clone(), fields.iter().map(|(field, _)| field.clone()).collect()))
            .collect();
    });
    // Each constant is checked once, in order, and its typed value replaces
    // every use. A constant may use the constants declared before it.
    let mut constant_names: HashSet<String> = HashSet::new();
    for constant in &program.constants {
        let mut value = constant.value.clone();
        name_anonymous_structs(&mut value, &constant.ty, &layouts);
        let _ = fill_struct_defaults(&mut value, &defaults, &mut Vec::new());
        let message = if constant_names.contains(&constant.name) || signatures.contains_key(&constant.name) {
            Some(format!("duplicate name `{}`", constant.name))
        } else if !constant_value(&value, &variant_names, &constant_names) {
            Some(format!(
                "value of constant `{}` must be a constant: a literal, an enum variant, an earlier constant, or a list, map or struct of those",
                constant.name
            ))
        } else {
            match expect_type(&value, Some(&constant.ty), &HashMap::new(), &signatures, &layouts, &mut errors) {
                Some(ty) if ty == constant.ty => None,
                found => Some(format!(
                    "constant `{}` has type `{}`, but is declared `{}`",
                    constant.name,
                    display_optional_type(found.as_ref()),
                    super::analyzer::display_type(&constant.ty),
                )),
            }
        };
        match message {
            Some(message) => errors.push(Diagnostic {
                message,
                span: expression_span(&value).or(Some(constant.span)),
            }),
            None => {
                let rewrites = Rewrites::take();
                visit_expr_post_mut(&mut value, &mut |node| apply_rewrite(node, &rewrites, &defaults));
                CONSTANTS.with(|constants| {
                    constants
                        .borrow_mut()
                        .insert(constant.name.clone(), (constant.ty.clone(), value))
                });
            }
        }
        constant_names.insert(constant.name.clone());
        error_files.resize(errors.len(), Some(constant.file.clone()));
    }
    let _ = Rewrites::take();
    if !defaults.is_empty() {
        for function in &mut program.functions {
            // Started once from each statement's expressions: the fill
            // recurses on its own, and visiting the fields it adds again
            // would expand a self-containing default forever.
            visit_statement_roots_mut(&mut function.body, &mut |root| {
                let _ = fill_struct_defaults(root, &defaults, &mut Vec::new());
            });
        }
    }
    let mut reused_functions = 0;
    super::hints::functions(&program.functions);
    for function in &program.functions {
        for parameter in &function.params {
            validate_type(&parameter.ty, &layouts, &mut errors);
        }
        validate_type(&function.result, &layouts, &mut errors);
        let unchanged = !reusable_functions.is_empty()
            && reusable_functions
                .get(&(function.file.clone(), function.name.clone()))
                .is_some_and(|previous| *previous == function_fingerprint(function));
        if !unchanged {
            check_function(function, &signatures, &layouts, &mut errors);
        } else {
            super::hints::keep(function);
            reused_functions += 1;
        }
        error_files.resize(errors.len(), Some(function.file.clone()));
    }
    // What follows goes by the names of functions, so methods get theirs first.
    let methods = METHODS.with(|methods| std::mem::take(&mut *methods.borrow_mut()));
    for function in &mut program.functions {
        visit_exprs_post_mut(&mut function.body, &mut |expression| {
            let address = expression as *const Expr as usize;
            if let Expr::Call { name, method, .. } = expression
                && let Some(Some(function)) = methods.get(&address)
            {
                name.clone_from(function);
                *method = false;
            }
        });
    }
    // Generate the helpers checked code asked for, as Xenith source: a JSON
    // encoder for each type serialize is given, a decoder for each that
    // deserialize makes, and a concatenation for each element type `+` joins lists of. They are checked like any other
    // function, then the calls and operators are pointed at them.
    let encode_calls = JSON_ENCODE_CALLS.with(|calls| std::mem::take(&mut *calls.borrow_mut()));
    let decode_calls = JSON_DECODE_CALLS.with(|calls| std::mem::take(&mut *calls.borrow_mut()));
    let fields_calls = FIELDS_DECODE_CALLS.with(|calls| std::mem::take(&mut *calls.borrow_mut()));
    let concats = LIST_CONCATS.with(|concats| std::mem::take(&mut *concats.borrow_mut()));
    let list_calls = LIST_CALLS.with(|calls| std::mem::take(&mut *calls.borrow_mut()));
    let awaited_lists = AWAITED_LISTS.with(|calls| std::mem::take(&mut *calls.borrow_mut()));
    let generates = [&encode_calls, &decode_calls, &fields_calls, &concats].iter().any(|calls| !calls.is_empty());
    if errors.is_empty() && (generates || !list_calls.is_empty() || !awaited_lists.is_empty()) {
        let mut types = Vec::new();
        for ty in encode_calls.values() {
            encoder_types(ty, &layouts, true, &mut types);
        }
        if !fields_calls.is_empty() {
            encoder_types(&fields_type(), &layouts, true, &mut types);
        }
        let mut source: String = types.iter().map(|ty| encoder_source(ty, &layouts)).collect();
        if !decode_calls.is_empty() || !fields_calls.is_empty() {
            let mut types = Vec::new();
            let mut roots: Vec<&Type> = Vec::new();
            for ty in decode_calls.values() {
                encoder_types(ty, &layouts, false, &mut types);
                if !roots.contains(&ty) {
                    roots.push(ty);
                    source.push_str(&decoder_root_source(ty));
                }
            }
            let mut roots: Vec<&Type> = Vec::new();
            for ty in fields_calls.values() {
                encoder_types(ty, &layouts, false, &mut types);
                if !roots.contains(&ty) {
                    roots.push(ty);
                    source.push_str(&fields_decoder_root_source(ty));
                }
            }
            for ty in &types {
                source.push_str(&decoder_source(ty, &layouts, &defaults));
            }
            // Only the decoders may use these: they trust the index they are given.
            signatures.extend(json_host_functions().into_iter().map(|(name, parameters, result)| {
                (name.to_owned(), FunctionSignature { parameters, result })
            }));
        }
        let mut elements: Vec<&Type> = Vec::new();
        for joined in concats.values() {
            if let Type::List(element) = joined
                && !elements.contains(&&**element)
            {
                elements.push(element);
                source.push_str(&concat_source(element));
            }
        }
        let mut list_loops: Vec<&ListCall> = Vec::new();
        for call in list_calls.values() {
            if !list_loops.contains(&call) {
                list_loops.push(call);
                source.push_str(&call.source());
            }
        }
        let mut awaited_types: Vec<&Type> = Vec::new();
        for result in awaited_lists.values() {
            if !awaited_types.contains(&result) {
                awaited_types.push(result);
                source.push_str(&await_all_source(result));
            }
        }
        match parse(std::path::Path::new("std::generated"), &source) {
            Ok(mut generated) => {
                for function in &mut generated.functions {
                    visit_exprs_post_mut(&mut function.body, &mut |node| call_text_function(node, &signatures));
                    visit_statement_roots_mut(&mut function.body, &mut |root| {
                        let _ = fill_struct_defaults(root, &defaults, &mut Vec::new());
                    });
                }
                for function in &generated.functions {
                    signatures.insert(
                        function.name.clone(),
                        FunctionSignature {
                            parameters: function.params.iter().map(|param| param.ty.clone()).collect(),
                            result: function.result.clone(),
                        },
                    );
                }
                for function in &generated.functions {
                    check_function(function, &signatures, &layouts, &mut errors);
                }
                error_files.resize(errors.len(), Some("std::generated".into()));
                program.functions.extend(generated.functions);
                for function in &mut program.functions {
                    visit_exprs_post_mut(&mut function.body, &mut |expression| {
                        let address = expression as *const Expr as usize;
                        if let (Some(ty), Expr::Call { name, .. }) = (encode_calls.get(&address), &mut *expression) {
                            *name = encoder_name(ty);
                        }
                        if let (Some(ty), Expr::Call { name, type_arguments, .. }) =
                            (decode_calls.get(&address), &mut *expression)
                        {
                            *name = decoder_name(ty);
                            type_arguments.clear();
                        }
                        if let (Some(ty), Expr::Call { name, type_arguments, .. }) =
                            (fields_calls.get(&address), &mut *expression)
                        {
                            *name = fields_decoder_name(ty);
                            type_arguments.clear();
                        }
                        if let (Some(call), Expr::Call { name, .. }) =
                            (list_calls.get(&address), &mut *expression)
                        {
                            *name = call.name();
                        }
                        if let (Some(result), Expr::Call { name, .. }) =
                            (awaited_lists.get(&address), &mut *expression)
                        {
                            *name = await_all_name(result);
                        }
                    });
                }
            }
            Err(parse_errors) => {
                errors.extend(parse_errors.into_iter().map(|diagnostic| Diagnostic {
                    message: format!("internal error generating helpers: {}", diagnostic.message),
                    span: None,
                }));
                error_files.resize(errors.len(), None);
            }
        }
    }
    // Functions reused from `previous` were not checked again, so their
    // rewrites are not recorded. Only xenith-analyzer passes a previous
    // result, and it never generates code from it.
    let rewrites = Rewrites::take();
    let type_calls = TYPE_CALLS.with(|calls| std::mem::take(&mut *calls.borrow_mut()));
    if errors.is_empty() {
        for (error, file) in super::mutation::check(&mut program, &rewrites.tuple_indexes) {
            errors.push(error);
            error_files.push(Some(file));
        }
    }
    if errors.is_empty() {
        for function in &mut program.functions {
            visit_exprs_post_mut(&mut function.body, &mut |expression| {
                apply_rewrite(expression, &rewrites, &defaults);
                // This moves both sides, so it comes after what is known by their addresses.
                if let Some(element) = concats.get(&(expression as *const Expr as usize)) {
                    call_concat(expression, element);
                }
                if let Some(function) = type_calls.get(&(expression as *const Expr as usize)) {
                    call_type_function(expression, function);
                }
            });
        }
        Ok((
            TypedProgram(program.clone(), signatures, layouts),
            reused_functions,
        ))
    } else {
        let mut located = errors
            .into_iter()
            .zip(error_files)
            .map(|(diagnostic, file)| LocatedDiagnostic { file, diagnostic })
            .collect::<Vec<_>>();
        located.sort_by(|left, right| {
            left.diagnostic
                .span
                .map(|span| span.start)
                .unwrap_or(usize::MAX)
                .cmp(
                    &right
                        .diagnostic
                        .span
                        .map(|span| span.start)
                        .unwrap_or(usize::MAX),
                )
                .then_with(|| left.diagnostic.message.cmp(&right.diagnostic.message))
        });
        Err(located)
    }
}

/// Turn `left + right` of two lists or `bytes` into a call of the helper that joins them.
fn call_concat(expression: &mut Expr, joined: &Type) {
    if let Expr::Binary(left, _, right, span) = expression {
        let left = std::mem::replace(&mut **left, Expr::Null);
        let right = std::mem::replace(&mut **right, Expr::Null);
        *expression = Expr::Call {
            name: match joined {
                Type::List(element) => concat_name(element),
                _ => "host_bytes_add".into(),
            },
            method: false,
            type_arguments: Vec::new(),
            arguments: vec![left, right],
            span: *span,
        };
    }
}

fn function_fingerprint(function: &Function) -> String {
    format!(
        "{:?}|{:?}|{}",
        function.type_params,
        function.params,
        super::analyzer::function_source(&function.source, function.span.start)
            .unwrap_or(&function.name)
    )
}

/// Expand generic functions at their call sites before the ordinary checker and
/// native backend see them. Native code generation therefore only ever receives
/// concrete signatures and does not need a runtime type system.
fn monomorphize(program: &Program, layouts: &HashMap<String, StructLayout>) -> Result<Program, Vec<LocatedDiagnostic>> {
    let generic: HashMap<_, _> = program
        .functions
        .iter()
        .filter(|f| !f.type_params.is_empty())
        .map(|f| (f.name.clone(), f.clone()))
        .collect();
    if generic.is_empty() {
        return Ok(program.clone());
    }
    INFERENCE_LAYOUTS.with(|known| known.borrow_mut().clone_from(layouts));
    let mut signatures = HashMap::new();
    for f in &program.functions {
        signatures.insert(
            f.name.clone(),
            FunctionSignature {
                parameters: f.params.iter().map(|p| p.ty.clone()).collect(),
                result: f.result.clone(),
            },
        );
    }
    let mut generated = Vec::new();
    let mut cache = HashMap::<(String, String), String>::new();
    let mut located = Vec::new();
    let mut output = Vec::new();
    let as_written = AS_WRITTEN.with(|written| written.get());
    if as_written {
        for function in program.functions.iter().filter(|function| !function.type_params.is_empty()) {
            specialize_as_written(function, &mut signatures, &mut cache, &mut generated);
        }
    }
    for function in &program.functions {
        if !function.type_params.is_empty() {
            continue;
        }
        let mut errors = Vec::new();
        let mut env = function_environment(function);
        let body = specialize_statements(
            &function.body,
            &mut env,
            &generic,
            &mut signatures,
            &mut cache,
            &mut generated,
            &mut errors,
        );
        located.extend(errors.into_iter().map(|diagnostic| LocatedDiagnostic {
            file: Some(function.file.clone()),
            diagnostic,
        }));
        let mut function = function.clone();
        function.body = body;
        output.push(function);
    }
    while let Some(function) = generated.pop() {
        let mut errors = Vec::new();
        let mut env = function_environment(&function);
        let body = specialize_statements(
            &function.body,
            &mut env,
            &generic,
            &mut signatures,
            &mut cache,
            &mut generated,
            &mut errors,
        );
        located.extend(errors.into_iter().map(|diagnostic| LocatedDiagnostic {
            file: Some(function.file.clone()),
            diagnostic,
        }));
        let mut function = function;
        function.body = body;
        output.push(function);
    }
    // As written, a call may have types that can't be found. The rest is still of use.
    if located.is_empty() || as_written {
        let mut program = program.clone();
        program.functions = output;
        Ok(program)
    } else {
        // A call whose argument is wrong has no type, so what uses its result can't be made
        // concrete either. Only the first of these is worth reading.
        let follows = |error: &LocatedDiagnostic| error.diagnostic.message.starts_with(CANNOT_INFER);
        if !located.iter().all(follows) {
            located.retain(|error| !follows(error));
        }
        Err(located)
    }
}

const CANNOT_INFER: &str = "cannot infer all type arguments";

/// What `specialize_statements` calls the type that a `return` has to give. No variable can
/// have this name.
const RESULT: &str = "return";

/// The types of what a function can use at its start, and of its `RESULT`.
fn function_environment(function: &Function) -> HashMap<String, Type> {
    let parameters = function.params.iter().map(|parameter| (parameter.name.clone(), parameter.ty.clone()));
    parameters.chain([(RESULT.to_owned(), function.result.clone())]).collect()
}

fn unify_generic(pattern: &Type, actual: &Type, substitutions: &mut HashMap<String, Type>) -> bool {
    match pattern {
        Type::Generic(name) => match substitutions.get(name) {
            Some(existing) => existing == actual,
            None => {
                substitutions.insert(name.clone(), actual.clone());
                true
            }
        },
        Type::List(inner) => {
            matches!(actual, Type::List(value) if unify_generic(inner, value, substitutions))
        }
        Type::Task(inner) => {
            matches!(actual, Type::Task(value) if unify_generic(inner, value, substitutions))
        }
        Type::Map(key, value) => {
            matches!(actual, Type::Map(actual_key, actual_value) if unify_generic(key, actual_key, substitutions) && unify_generic(value, actual_value, substitutions))
        }
        Type::Tuple(items) => {
            matches!(actual, Type::Tuple(actual_items) if items.len() == actual_items.len() && items.iter().zip(actual_items).all(|(a,b)| unify_generic(a,b,substitutions)))
        }
        Type::Function(params, result) => {
            matches!(actual, Type::Function(actual_params, actual_result) if params.len() == actual_params.len() && params.iter().zip(actual_params).all(|(a,b)| unify_generic(a,b,substitutions)) && unify_result(result, actual_result, substitutions))
        }
        Type::Named(name) => match (generics::parts(name), actual) {
            (Some((base, arguments)), Type::Named(actual_name)) => {
                generics::parts(actual_name).is_some_and(|(actual_base, given)| {
                    base == actual_base
                        && arguments.len() == given.len()
                        && arguments.iter().zip(&given).all(|(a, b)| unify_generic(a, b, substitutions))
                })
            }
            _ => pattern == actual,
        },
        _ => pattern == actual,
    }
}

/// An `async` function can also be used as one that gives its result right away.
fn unify_result(pattern: &Type, actual: &Type, substitutions: &mut HashMap<String, Type>) -> bool {
    let before = substitutions.clone();
    if unify_generic(pattern, actual, substitutions) {
        return true;
    }
    *substitutions = before;
    matches!(actual, Type::Task(result) if unify_generic(pattern, result, substitutions))
}

fn specialization_key(types: &[Type]) -> String {
    types
        .iter()
        .map(|ty| {
            let key = type_key(ty);
            format!("{}_{}", key.len(), key)
        })
        .collect::<String>()
}

fn type_key(ty: &Type) -> String {
    match ty {
        ty if ty.scalar_name().is_some() => ty.scalar_name().unwrap_or_default().into(),
        Type::I8 | Type::I16 | Type::I32 | Type::I64 | Type::I128 => unreachable!("a number has a name"),
        Type::U8 | Type::U16 | Type::U32 | Type::U64 | Type::U128 => unreachable!("a number has a name"),
        Type::F32 | Type::F64 | Type::Char => unreachable!("a number has a name"),
        Type::Bool => "bool".into(),
        Type::Null => "null".into(),
        Type::String => "string".into(),
        Type::Bytes => "bytes".into(),
        Type::Named(n) | Type::Generic(n) if !n.contains('<') => format!("n{}_{n}", n.len()),
        // It becomes a part of the names of functions, which have none of these characters.
        Type::Named(n) | Type::Generic(n) => {
            let letters = n.chars().map(|letter| match letter {
                '<' | '>' | ',' | ' ' | '(' | ')' | '-' => format!("_{:x}", u32::from(letter)),
                letter => letter.to_string(),
            });
            let name: String = letters.collect();
            format!("g{}_{name}", name.len())
        }
        Type::List(t) => {
            let key = type_key(t);
            format!("l{}_{}", key.len(), key)
        }
        Type::Task(t) => {
            let key = type_key(t);
            format!("a{}_{}", key.len(), key)
        }
        Type::Map(k, v) => {
            let key = type_key(k);
            let value = type_key(v);
            format!("m{}_{}_{}_{}", key.len(), key, value.len(), value)
        }
        Type::Tuple(ts) => {
            let items = ts.iter().map(type_key).collect::<Vec<_>>();
            format!(
                "t{}_{}",
                items.len(),
                items
                    .iter()
                    .map(|key| format!("{}_{}", key.len(), key))
                    .collect::<String>()
            )
        }
        Type::Function(ps, r) => {
            let params = ps.iter().map(type_key).collect::<Vec<_>>();
            let result = type_key(r);
            format!(
                "f{}_{}r{}_{}",
                params.len(),
                params
                    .iter()
                    .map(|key| format!("{}_{}", key.len(), key))
                    .collect::<String>(),
                result.len(),
                result
            )
        }
    }
}

fn scalar_collection_lanes(
    ty: &Type,
    layouts: &HashMap<String, StructLayout>,
) -> Option<Vec<Type>> {
    match ty {
        Type::I32 | Type::I64 | Type::Bool => Some(vec![ty.clone()]),
        Type::Named(name) => layouts.get(name).and_then(|layout| {
            layout
                .fields
                .iter()
                .try_fold(Vec::new(), |mut lanes, (_, field)| {
                    let field_lanes = scalar_collection_lanes(field, layouts)?;
                    lanes.extend(field_lanes);
                    Some(lanes)
                })
        }),
        _ => None,
    }
}

fn scalar_collection_supported(ty: &Type, layouts: &HashMap<String, StructLayout>) -> bool {
    !has_managed_enum_payload(ty, layouts)
        && matches!(ty, Type::I32 | Type::I64 | Type::Bool | Type::Named(_))
        && scalar_collection_lanes(ty, layouts)
            .is_some_and(|lanes| !lanes.is_empty() && lanes.len() <= 8)
}

fn map_collection_supported(ty: &Type, layouts: &HashMap<String, StructLayout>) -> bool {
    if has_managed_enum_payload(ty, layouts) {
        return false;
    }
    fn lanes(ty: &Type, layouts: &HashMap<String, StructLayout>) -> Option<usize> {
        match ty {
            Type::I32 | Type::I64 | Type::Bool => Some(1),
            Type::String | Type::Function(_, _) => Some(2),
            Type::Bytes | Type::List(_) | Type::Map(_, _) | Type::Task(_) => Some(1),
            Type::Named(name) => layouts.get(name).and_then(|layout| {
                layout.fields.iter().try_fold(0usize, |count, (_, field)| {
                    Some(count + lanes(field, layouts)?)
                })
            }),
            _ => None,
        }
    }
    matches!(ty, Type::Named(_)) && lanes(ty, layouts).is_some_and(|count| count > 0 && count <= 8)
}

fn callback_collection_supported(ty: &Type, layouts: &HashMap<String, StructLayout>) -> bool {
    if has_managed_enum_payload(ty, layouts) {
        return false;
    }
    fn lanes(ty: &Type, layouts: &HashMap<String, StructLayout>) -> Option<usize> {
        match ty {
            Type::I32 | Type::I64 | Type::Bool => Some(1),
            Type::String | Type::Function(_, _) => Some(2),
            Type::Bytes | Type::List(_) | Type::Map(_, _) | Type::Task(_) => Some(1),
            Type::Tuple(items) => items
                .iter()
                .try_fold(0usize, |sum, item| Some(sum + lanes(item, layouts)?)),
            Type::Named(name) => layouts.get(name).and_then(|layout| {
                layout
                    .fields
                    .iter()
                    .try_fold(0usize, |sum, (_, field)| Some(sum + lanes(field, layouts)?))
            }),
            // The builtins that call back are made for these lanes. A list of another
            // number is gone through by a loop that the compiler writes.
            Type::I8 | Type::I16 | Type::I128 | Type::U8 | Type::U16 | Type::U32 | Type::U64 | Type::U128 => None,
            Type::F32 | Type::F64 | Type::Char | Type::Null | Type::Generic(_) => None,
        }
    }
    lanes(ty, layouts).is_some_and(|count| count > 0 && count <= 8)
}

fn has_managed_enum_payload(ty: &Type, layouts: &HashMap<String, StructLayout>) -> bool {
    fn managed(ty: &Type, layouts: &HashMap<String, StructLayout>) -> bool {
        match ty {
            Type::String
            | Type::Bytes
            | Type::List(_)
            | Type::Map(_, _)
            | Type::Function(_, _)
            | Type::Task(_) => true,
            Type::Tuple(items) => items.iter().any(|item| managed(item, layouts)),
            Type::Named(name) => layouts.get(name).is_some_and(|layout| {
                layout.variants.as_ref().map_or_else(
                    || {
                        layout
                            .fields
                            .iter()
                            .any(|(_, field)| managed(field, layouts))
                    },
                    |variants| {
                        variants
                            .iter()
                            .any(|(_, payload)| payload.iter().any(|item| managed(item, layouts)))
                    },
                )
            }),
            _ => false,
        }
    }
    matches!(ty, Type::Named(name) if layouts.get(name).is_some_and(|layout| layout.variants.is_some()))
        && managed(ty, layouts)
}

thread_local! {
    /// The fields of structs, while the types of generic functions are worked out.
    /// The generic types of the program that is being checked.
    static TEMPLATES: std::cell::RefCell<Templates> = std::cell::RefCell::default();
    static INFERENCE_LAYOUTS: std::cell::RefCell<HashMap<String, StructLayout>> =
        std::cell::RefCell::new(HashMap::new());
    /// The functions that calls turned out to be, where that depends on types: methods, and
    /// names that a variable has too. By node address. A method on the
    /// result of another would otherwise be worked out again for each one after it.
    static METHODS: std::cell::RefCell<HashMap<usize, Option<String>>> =
        std::cell::RefCell::new(HashMap::new());
}

/// Whether the compiler itself provides a function or type of this name.
/// `json_encode` and `json_decode` are the names that `serialize` and `deserialize` had until
/// 0.8.9. Programs that use them still compile.
pub(super) fn is_builtin(name: &str) -> bool {
    matches!(
        name,
        "echo" | "len" | "append" | "remove" | "contains" | "map" | "filter" | "find" | "reduce"
            | "flat_map" | "range" | "serialize" | "deserialize" | "json_encode" | "json_decode"
            | "fields_decode"
            | "bytes" | "string" | "Error"
    ) || conversion(name).is_some()
        || host_result(name).is_some()
}

/// The function that `value.name(...)` calls, for a value of type `receiver`: one that the
/// file can use, one that the module declaring the type exports, or a built-in. `name` is
/// what the file knows the function as.
fn method_of(
    name: &str,
    receiver: Option<&Type>,
    signatures: &HashMap<String, FunctionSignature>,
) -> Option<String> {
    let Some(receiver) = receiver else {
        return signatures.contains_key(name).then(|| name.to_owned());
    };
    let takes = |function: &str| {
        signatures
            .get(function)
            .and_then(|signature| signature.parameters.first())
            .is_some_and(|parameter| unify_generic(parameter, receiver, &mut HashMap::new()))
    };
    if takes(name) {
        return Some(name.to_owned());
    }
    let plain = names::plain(name);
    let mut functions = names::of_type(receiver, plain);
    functions.extend(names::in_modules_of(receiver, plain));
    functions.extend(names::in_modules_of_fields(receiver, plain));
    if let Some(function) = functions.into_iter().find(|name| takes(name)) {
        return Some(function);
    }
    if is_builtin(plain) {
        return Some(plain.to_owned());
    }
    // It doesn't fit, which gives a better message than that there is none.
    signatures.contains_key(name).then(|| name.to_owned())
}

/// The layout of a type while generic functions are made concrete. A generic type gets its
/// own the first time that it is asked for.
fn inferred_layout(name: &str) -> Option<StructLayout> {
    INFERENCE_LAYOUTS.with(|layouts| {
        let mut layouts = layouts.borrow_mut();
        if !layouts.contains_key(name) {
            let made = TEMPLATES.with(|templates| templates.borrow().concrete(name))?;
            layouts.insert(name.to_owned(), made.layout());
        }
        layouts.get(name).cloned()
    })
}

fn infer_generic_expr(
    expr: &Expr,
    env: &HashMap<String, Type>,
    signatures: &HashMap<String, FunctionSignature>,
) -> Option<Type> {
    match expr {
        Expr::Located(inner, _) => infer_generic_expr(inner, env, signatures),
        Expr::Int(_, ty, _) | Expr::Float(_, ty, _) => Some(ty.clone()),
        Expr::Bool(_) => Some(Type::Bool),
        Expr::Null => Some(Type::Null),
        Expr::String(_) | Expr::Interpolated(_, _) => Some(Type::String),
        Expr::Bytes(_, _) => Some(Type::Bytes),
        Expr::Name(n) => env.get(n).cloned().or_else(|| {
            signatures
                .get(n)
                .map(|s| Type::Function(s.parameters.clone(), Box::new(s.result.clone())))
        }),
        Expr::List(items, _) => Some(Type::List(Box::new(infer_generic_expr(
            items.first()?,
            env,
            signatures,
        )?))),
        // With names as keys it is a struct, and which one depends on its place.
        Expr::Map(items, _) if items.first().is_some_and(|(key, _)| bare_key(key).is_some()) => None,
        Expr::Map(items, _) => Some(Type::Map(
            Box::new(infer_generic_expr(&items.first()?.0, env, signatures)?),
            Box::new(infer_generic_expr(&items.first()?.1, env, signatures)?),
        )),
        Expr::Tuple(items) => Some(Type::Tuple(
            items
                .iter()
                .map(|e| infer_generic_expr(e, env, signatures))
                .collect::<Option<Vec<_>>>()?,
        )),
        Expr::Index { base, index, .. } => match infer_generic_expr(base, env, signatures)? {
            Type::List(t) | Type::Map(_, t) => Some(*t),
            Type::Bytes => Some(Type::I32),
            Type::Tuple(items) => match unlocated(index) {
                Expr::Int(index, ..) => items.get(usize::try_from(*index).ok()?).cloned(),
                _ => None,
            },
            _ => None,
        },
        Expr::Call { name, method, type_arguments, arguments, .. } => {
            let mut name = name.clone();
            if *method {
                let receiver = infer_generic_expr(arguments.first()?, env, signatures);
                name = method_of(&name, receiver.as_ref(), signatures).unwrap_or(name);
            }
            let name = name.as_str();
            if let Some(Type::Function(_, result)) = env.get(names::plain(name)) {
                return Some((**result).clone());
            }
            if let Some(ty) = infer_task_call(name, type_arguments, arguments, env, signatures) {
                return Some(ty);
            }
            if matches!(name, "append" | "filter") {
                return infer_generic_expr(arguments.first()?, env, signatures);
            }
            signatures
            .get(name)
            .map(|s| s.result.clone())
            .or_else(|| type_arguments.first().filter(|_| Decoder::named(name).is_some()).cloned())
            .or_else(|| matches!(name, "serialize" | "json_encode").then_some(Type::String))
            .or_else(|| conversion(name))
            .or_else(|| host_result(name))
            .or_else(|| infer_builtin_call(name, arguments, env, signatures))
            .or_else(|| {
                let [value] = arguments.as_slice() else { return None };
                let value = (name == "Some").then(|| infer_generic_expr(value, env, signatures))??;
                let option = generics::applied("Option", std::slice::from_ref(&value));
                (inferred_layout(&option)?.variants?.first()?.1 == [value]).then_some(Type::Named(option))
            })
        }
        Expr::StructLiteral { name, .. }
        | Expr::EnumVariant {
            enum_name: name, ..
        } => Some(Type::Named(name.clone())),
        Expr::Field { base, name } => {
            let Type::Named(structure) = infer_generic_expr(base, env, signatures)? else {
                return None;
            };
            let fields = inferred_layout(&structure)?.fields;
            fields.into_iter().find(|(field, _)| field == name).map(|(_, ty)| ty)
        }
        Expr::Conditional { then, otherwise, .. } => infer_generic_expr(then, env, signatures)
            .or_else(|| infer_generic_expr(otherwise, env, signatures)),
        Expr::Neg(e) | Expr::Not(e) => infer_generic_expr(e, env, signatures),
        Expr::Logical(_, _, _) | Expr::Compare(_, _, _) => Some(Type::Bool),
        Expr::Binary(left, _, _, _) => infer_generic_expr(left, env, signatures),
        Expr::Closure { params, result, .. } => Some(Type::Function(
            params.iter().map(|p| p.ty.clone()).collect(),
            Box::new(result.clone()),
        )),
        Expr::Block(_) => None,
        Expr::Match { subject, arms } => {
            // As in the checker, arms that are only integer literals follow the others.
            let (literal, typed): (Vec<_>, Vec<_>) = arms.iter().partition(|arm| flexible_integer(&arm.body));
            let subject = infer_generic_expr(subject, env, signatures);
            typed.into_iter().chain(literal).find_map(|arm| {
                infer_generic_expr(&arm.body, &arm_environment(arm, subject.as_ref(), env), signatures)
            })
        }
    }
}

/// The names that the body of an arm can use: those around it, and what its pattern binds.
fn arm_environment(arm: &MatchArm, subject: Option<&Type>, env: &HashMap<String, Type>) -> HashMap<String, Type> {
    let mut env = env.clone();
    let Some(binding) = &arm.binding else {
        return env;
    };
    let payload = subject.and_then(|subject| {
        let Type::Named(name) = subject else { return None };
        let variants = inferred_layout(name)?.variants?;
        let (_, payload) = variants.into_iter().find(|(name, _)| Some(name) == arm.variant.as_ref())?;
        payload.into_iter().next()
    });
    // Without a known type, it still hides an outer variable of the same name.
    match payload {
        Some(ty) => env.insert(binding.clone(), ty),
        None => env.remove(binding),
    };
    env
}

/// The type of a call to a function that the compiler provides for lists, maps and texts.
fn infer_builtin_call(
    name: &str,
    arguments: &[Expr],
    env: &HashMap<String, Type>,
    signatures: &HashMap<String, FunctionSignature>,
) -> Option<Type> {
    let argument = |index: usize| infer_generic_expr(arguments.get(index)?, env, signatures);
    let given_by_callback = || match argument(1)? {
        Type::Function(_, result) => Some(*result),
        _ => None,
    };
    match name {
        "len" | "find" | "remove" => Some(Type::I32),
        "contains" => Some(Type::Bool),
        "range" => {
            let either = argument(0).filter(|ty| *ty == Type::I64).or_else(|| argument(1))?;
            Some(Type::List(Box::new(either)))
        }
        "reduce" => argument(1),
        "flat_map" => given_by_callback(),
        "map" if argument(0) == Some(Type::Bytes) => Some(Type::Bytes),
        "map" => Some(Type::List(Box::new(given_by_callback()?))),
        _ => None,
    }
}

/// The type of a call that has to do with tasks.
fn infer_task_call(
    name: &str,
    type_arguments: &[Type],
    arguments: &[Expr],
    env: &HashMap<String, Type>,
    signatures: &HashMap<String, FunctionSignature>,
) -> Option<Type> {
    match name {
        AWAIT => awaited(&infer_generic_expr(arguments.first()?, env, signatures)?),
        NEW_TASK => Some(Type::Task(Box::new(type_arguments.first()?.clone()))),
        _ => None,
    }
}

/// What `await` makes of a value of this type.
pub(super) fn awaited(ty: &Type) -> Option<Type> {
    match ty {
        Type::Task(result) => Some((**result).clone()),
        Type::List(element) => match &**element {
            Type::Task(result) => Some(Type::List(result.clone())),
            _ => None,
        },
        _ => None,
    }
}

#[allow(clippy::too_many_arguments)]
fn specialize_call(
    name: &str,
    type_arguments: &[Type],
    arguments: &[Expr],
    wanted: Option<&Type>,
    env: &HashMap<String, Type>,
    generic: &HashMap<String, Function>,
    signatures: &mut HashMap<String, FunctionSignature>,
    cache: &mut HashMap<(String, String), String>,
    generated: &mut Vec<Function>,
    errors: &mut Vec<Diagnostic>,
) -> String {
    let Some(template) = generic.get(name) else {
        return name.into();
    };
    if type_arguments.len() > template.type_params.len() {
        errors.push(Diagnostic {
            message: format!(
                "`{name}` has {} type parameter{}, but is given {}",
                template.type_params.len(),
                if template.type_params.len() == 1 { "" } else { "s" },
                type_arguments.len()
            ),
            span: None,
        });
        return name.into();
    }
    // With its types written out, nothing has to be found from the arguments. Those after the
    // last one that is written are found, as in `user.find_related<Post>()`.
    let written = type_arguments.len() == template.type_params.len() && !type_arguments.contains(&names::to_infer());
    if !written && arguments.len() != template.params.len() {
        return name.into();
    }
    let mut substitutions: HashMap<String, Type> =
        template.type_params.iter().cloned().zip(type_arguments.iter().cloned()).collect();
    substitutions.retain(|_, ty| *ty != names::to_infer());
    for (param, argument) in template.params.iter().zip(arguments).filter(|_| !written) {
        // The type of an argument may not be known yet, and may not matter either.
        let Some(actual) = infer_generic_expr(argument, env, signatures) else { continue };
        // The result of a call that couldn't be made concrete, which is an error already.
        if generics::has_parameters(&actual) {
            continue;
        }
        let known = substitutions.clone();
        let pattern = generics::substitute(&param.ty, &known);
        if generics::missing_field(&pattern).is_some() {
            continue;
        }
        if !unify_generic(&pattern, &actual, &mut substitutions) {
            let expected = generics::substitute(&param.ty, &known);
            if expected == Type::I64 && flexible_integer(argument) {
                substitutions = known;
                continue;
            }
            let shown = super::analyzer::display_type;
            errors.push(Diagnostic {
                message: format!(
                    "type arguments for `{name}` do not agree: `{}` has to be `{}`, but is `{}`",
                    param.name,
                    shown(&expected),
                    shown(&actual)
                ),
                span: expression_span(argument),
            });
            return name.into();
        }
    }
    if let Some(wanted) = wanted
        && substitutions.len() < template.type_params.len()
    {
        let mut with_result = substitutions.clone();
        if unify_generic(&template.result, wanted, &mut with_result) {
            substitutions = with_result;
        }
    }
    let concrete: Vec<_> = template
        .type_params
        .iter()
        .map(|n| substitutions.get(n).cloned())
        .collect::<Option<Vec<_>>>()
        .unwrap_or_default();
    if concrete.len() != template.type_params.len() {
        let shown = names::plain(name);
        let missing = template.type_params.iter().filter(|name| !substitutions.contains_key(*name));
        let missing = missing.map(|name| (name.clone(), Type::Null)).collect();
        let in_result = generics::substitute(&template.result, &missing) != template.result;
        let help = if in_result {
            format!("say what it makes, as in `let value: string = {shown}(...);`")
        } else {
            format!("write them, as in `{shown}<string>(...)`")
        };
        errors.push(Diagnostic {
            message: format!("{CANNOT_INFER} for `{shown}`: {help}"),
            span: None,
        });
        return name.into();
    }
    let concrete_key = specialization_key(&concrete);
    let key = (name.into(), concrete_key.clone());
    if let Some(existing) = cache.get(&key) {
        return existing.clone();
    }
    let mangled = format!(
        "{}__generic__{}",
        name,
        concrete.iter().map(type_key).collect::<Vec<_>>().join("_")
    );
    cache.insert(key, mangled.clone());
    super::hints::specialized(&mangled, template.type_params.iter().cloned().zip(concrete.iter().cloned()).collect());
    let mut specialized = template.clone();
    specialized.name = mangled;
    specialized.type_params.clear();
    for p in &mut specialized.params {
        p.ty = generics::substitute(&p.ty, &substitutions);
    }
    specialized.result = generics::substitute(&specialized.result, &substitutions);
    let types = specialized.params.iter().map(|param| &param.ty).chain([&specialized.result]);
    if let Some((ty, alias)) = types.filter_map(generics::missing_field).next() {
        let shown = super::analyzer::display_type(&ty);
        errors.push(Diagnostic {
            message: format!("`{shown}` has no field that is a `{}`", names::plain(&alias)),
            span: None,
        });
        return name.into();
    }
    signatures.insert(
        specialized.name.clone(),
        FunctionSignature {
            parameters: specialized.params.iter().map(|p| p.ty.clone()).collect(),
            result: specialized.result.clone(),
        },
    );
    substitute_statements(&mut specialized.body, &substitutions);
    generated.push(specialized);
    cache.get(&(name.into(), concrete_key)).cloned().unwrap()
}

fn specialize_function_value(
    name: &str,
    expected: &Type,
    generic: &HashMap<String, Function>,
    signatures: &mut HashMap<String, FunctionSignature>,
    cache: &mut HashMap<(String, String), String>,
    generated: &mut Vec<Function>,
    errors: &mut Vec<Diagnostic>,
) -> Option<String> {
    let template = generic.get(name)?;
    let Type::Function(parameters, result) = expected else {
        errors.push(Diagnostic {
            message: format!("generic function `{name}` needs a concrete function type"),
            span: None,
        });
        return None;
    };
    if parameters.len() != template.params.len() {
        errors.push(Diagnostic {
            message: format!("function value `{name}` has the wrong number of parameters"),
            span: None,
        });
        return None;
    }
    let mut substitutions = HashMap::new();
    for (parameter, actual) in template.params.iter().zip(parameters) {
        if !unify_generic(&parameter.ty, actual, &mut substitutions) {
            errors.push(Diagnostic {
                message: format!("cannot infer generic type parameters for `{name}`"),
                span: None,
            });
            return None;
        }
    }
    let given = match &template.result {
        Type::Task(given) if !matches!(**result, Type::Task(_)) => given,
        given => given,
    };
    if !unify_generic(given, result, &mut substitutions) {
        errors.push(Diagnostic {
            message: format!(
                "generic result type for `{name}` does not match the expected function type"
            ),
            span: None,
        });
        return None;
    }
    let concrete = template
        .type_params
        .iter()
        .map(|n| substitutions.get(n).cloned())
        .collect::<Option<Vec<_>>>();
    let Some(concrete) = concrete else {
        errors.push(Diagnostic {
            message: format!(
                "cannot infer all type parameters for `{name}` from its function type"
            ),
            span: None,
        });
        return None;
    };
    let key_text = specialization_key(&concrete);
    let key = (name.to_owned(), key_text.clone());
    if let Some(existing) = cache.get(&key) {
        return Some(existing.clone());
    }
    let mangled = format!("{}__generic__{}", name, key_text);
    cache.insert(key, mangled.clone());
    super::hints::specialized(&mangled, template.type_params.iter().cloned().zip(concrete.iter().cloned()).collect());
    let mut specialized = template.clone();
    specialized.name = mangled.clone();
    specialized.type_params.clear();
    for parameter in &mut specialized.params {
        parameter.ty = generics::substitute(&parameter.ty, &substitutions);
    }
    specialized.result = generics::substitute(&specialized.result, &substitutions);
    signatures.insert(
        mangled.clone(),
        FunctionSignature {
            parameters: specialized.params.iter().map(|p| p.ty.clone()).collect(),
            result: specialized.result.clone(),
        },
    );
    substitute_statements(&mut specialized.body, &substitutions);
    generated.push(specialized);
    Some(mangled)
}

/// The type arguments in the name of a type.
fn substitute_name(name: &mut String, substitutions: &HashMap<String, Type>) {
    generics::change_arguments(name, |ty| *ty = generics::substitute(ty, substitutions));
}

pub(super) fn substitute_expr(expr: &mut Expr, substitutions: &HashMap<String, Type>) {
    match expr {
        Expr::Located(inner, _) => substitute_expr(inner, substitutions),
        Expr::Interpolated(parts, _) => {
            for part in parts {
                if let InterpolationPart::Expr(inner) = part {
                    substitute_expr(inner, substitutions);
                }
            }
        }
        Expr::Closure {
            params,
            result,
            body,
            ..
        } => {
            for p in params {
                p.ty = generics::substitute(&p.ty, substitutions);
            }
            *result = generics::substitute(result, substitutions);
            substitute_expr(body, substitutions);
        }
        Expr::Block(statements) => substitute_statements(statements, substitutions),
        Expr::Call {
            type_arguments,
            arguments,
            ..
        } => {
            for ty in type_arguments {
                *ty = generics::substitute(ty, substitutions);
            }
            for e in arguments {
                substitute_expr(e, substitutions);
            }
        }
        Expr::Tuple(arguments) | Expr::List(arguments, _) => {
            for e in arguments {
                substitute_expr(e, substitutions);
            }
        }
        Expr::Map(items, _) => {
            for (k, v) in items {
                substitute_expr(k, substitutions);
                substitute_expr(v, substitutions);
            }
        }
        Expr::EnumVariant { enum_name, arguments, .. } => {
            substitute_name(enum_name, substitutions);
            for e in arguments {
                substitute_expr(e, substitutions);
            }
        }
        Expr::Match { subject, arms } => {
            substitute_expr(subject, substitutions);
            for arm in arms {
                if let Some(enum_name) = &mut arm.enum_name {
                    substitute_name(enum_name, substitutions);
                }
                substitute_expr(&mut arm.body, substitutions);
            }
        }
        Expr::StructLiteral { name, fields } => {
            substitute_name(name, substitutions);
            for (_, e) in fields {
                substitute_expr(e, substitutions);
            }
        }
        Expr::Field { base, .. } => substitute_expr(base, substitutions),
        Expr::Index { base, index, .. } => {
            substitute_expr(base, substitutions);
            substitute_expr(index, substitutions);
        }
        Expr::Conditional { condition, then, otherwise } => {
            substitute_expr(condition, substitutions);
            substitute_expr(then, substitutions);
            substitute_expr(otherwise, substitutions);
        }
        Expr::Neg(e) | Expr::Not(e) => substitute_expr(e, substitutions),
        Expr::Logical(a, _, b) | Expr::Compare(a, _, b) | Expr::Binary(a, _, b, _) => {
            substitute_expr(a, substitutions);
            substitute_expr(b, substitutions);
        }
        _ => {}
    }
}
fn substitute_statements(statements: &mut [Stmt], substitutions: &HashMap<String, Type>) {
    for statement in statements {
        match statement {
            Stmt::While { condition, body } => {
                substitute_expr(condition, substitutions);
                substitute_statements(body, substitutions);
            }
            Stmt::For {
                init,
                condition,
                step,
                body,
            } => {
                substitute_statements(std::slice::from_mut(&mut **init), substitutions);
                substitute_expr(condition, substitutions);
                substitute_statements(std::slice::from_mut(&mut **step), substitutions);
                substitute_statements(body, substitutions);
            }
            Stmt::ForIn { iterable, body, .. } => {
                substitute_expr(iterable, substitutions);
                substitute_statements(body, substitutions);
            }
            Stmt::If {
                condition,
                then_body,
                else_body,
            } => {
                substitute_expr(condition, substitutions);
                substitute_statements(then_body, substitutions);
                substitute_statements(else_body, substitutions);
            }
            Stmt::Let { ty, value, .. } => {
                if let Some(t) = ty {
                    *t = generics::substitute(t, substitutions);
                }
                substitute_expr(value, substitutions);
            }
            Stmt::Assign { value, .. } => substitute_expr(value, substitutions),
            Stmt::IndexAssign { base, index, value } => {
                substitute_expr(base, substitutions);
                substitute_expr(index, substitutions);
                substitute_expr(value, substitutions);
            }
            Stmt::FieldAssign { target, value } => {
                substitute_expr(target, substitutions);
                substitute_expr(value, substitutions);
            }
            Stmt::Return(e) | Stmt::Expr(e) => substitute_expr(e, substitutions),
            Stmt::Panic { value, .. } => substitute_expr(value, substitutions),
            Stmt::TryCatch {
                body, catch_body, ..
            } => {
                substitute_statements(body, substitutions);
                substitute_statements(catch_body, substitutions);
            }
            Stmt::Stop | Stmt::Skip => {}
        }
    }
}

fn specialize_statements(
    statements: &[Stmt],
    env: &mut HashMap<String, Type>,
    generic: &HashMap<String, Function>,
    signatures: &mut HashMap<String, FunctionSignature>,
    cache: &mut HashMap<(String, String), String>,
    generated: &mut Vec<Function>,
    errors: &mut Vec<Diagnostic>,
) -> Vec<Stmt> {
    statements
        .iter()
        .map(|statement| match statement {
            Stmt::Let {
                name,
                mutable,
                ty,
                value,
                span,
            } => {
                let value = if let (Expr::Name(generic_name), Some(expected)) =
                    (unlocated(value), ty)
                {
                    if generic.contains_key(generic_name) {
                        specialize_function_value(
                            generic_name,
                            expected,
                            generic,
                            signatures,
                            cache,
                            generated,
                            errors,
                        )
                        .map(|name| replace_name_expression(value, name))
                        .unwrap_or_else(|| {
                            specialize_wanted(value, ty.as_ref(), env, generic, signatures, cache, generated, errors)
                        })
                    } else {
                        specialize_wanted(value, ty.as_ref(), env, generic, signatures, cache, generated, errors)
                    }
                } else {
                    specialize_wanted(value, ty.as_ref(), env, generic, signatures, cache, generated, errors)
                };
                let inferred = ty
                    .clone()
                    .or_else(|| infer_generic_expr(&value, env, signatures));
                if let Some(t) = inferred {
                    env.insert(name.clone(), t);
                }
                Stmt::Let {
                    name: name.clone(),
                    mutable: *mutable,
                    ty: ty.clone(),
                    value,
                    span: *span,
                }
            }
            Stmt::Assign { name, value, span } => {
                let value = if let (Expr::Name(generic_name), Some(expected)) =
                    (unlocated(value), env.get(name))
                {
                    if generic.contains_key(generic_name) {
                        specialize_function_value(
                            generic_name,
                            expected,
                            generic,
                            signatures,
                            cache,
                            generated,
                            errors,
                        )
                        .map(|name| replace_name_expression(value, name))
                        .unwrap_or_else(|| {
                            specialize_wanted(value, env.get(name), env, generic, signatures, cache, generated, errors)
                        })
                    } else {
                        specialize_wanted(value, env.get(name), env, generic, signatures, cache, generated, errors)
                    }
                } else {
                    specialize_wanted(value, env.get(name), env, generic, signatures, cache, generated, errors)
                };
                Stmt::Assign {
                    name: name.clone(),
                    value,
                    span: *span,
                }
            }
            Stmt::IndexAssign { base, index, value } => Stmt::IndexAssign {
                base: specialize_expr(base, env, generic, signatures, cache, generated, errors),
                index: specialize_expr(index, env, generic, signatures, cache, generated, errors),
                value: specialize_wanted(
                    value, element_type(base, env, signatures).as_ref(), env, generic, signatures, cache, generated, errors,
                ),
            },
            Stmt::FieldAssign { target, value } => Stmt::FieldAssign {
                target: specialize_expr(target, env, generic, signatures, cache, generated, errors),
                value: specialize_wanted(
                    value, infer_generic_expr(target, env, signatures).as_ref(), env, generic, signatures, cache, generated, errors,
                ),
            },
            Stmt::Return(value) => Stmt::Return(specialize_wanted(
                value, env.get(RESULT), env, generic, signatures, cache, generated, errors,
            )),
            Stmt::Expr(value) => Stmt::Expr(specialize_expr(
                value, env, generic, signatures, cache, generated, errors,
            )),
            Stmt::Panic { value, span } => Stmt::Panic {
                value: specialize_expr(value, env, generic, signatures, cache, generated, errors),
                span: *span,
            },
            Stmt::If {
                condition,
                then_body,
                else_body,
            } => Stmt::If {
                condition: specialize_expr(
                    condition, env, generic, signatures, cache, generated, errors,
                ),
                then_body: specialize_statements(
                    then_body,
                    &mut env.clone(),
                    generic,
                    signatures,
                    cache,
                    generated,
                    errors,
                ),
                else_body: specialize_statements(
                    else_body,
                    &mut env.clone(),
                    generic,
                    signatures,
                    cache,
                    generated,
                    errors,
                ),
            },
            Stmt::While { condition, body } => Stmt::While {
                condition: specialize_expr(
                    condition, env, generic, signatures, cache, generated, errors,
                ),
                body: specialize_statements(
                    body,
                    &mut env.clone(),
                    generic,
                    signatures,
                    cache,
                    generated,
                    errors,
                ),
            },
            Stmt::ForIn {
                names,
                spans,
                iterable,
                body,
            } => {
                let iterable = specialize_expr(iterable, env, generic, signatures, cache, generated, errors);
                let types = match infer_generic_expr(&iterable, env, signatures) {
                    Some(Type::List(element)) => vec![*element],
                    Some(Type::Map(key, value)) => vec![*key, *value],
                    _ => Vec::new(),
                };
                let mut inside = env.clone();
                for name in names {
                    inside.remove(name);
                }
                inside.extend(names.iter().cloned().zip(types));
                Stmt::ForIn {
                    names: names.clone(),
                    spans: spans.clone(),
                    iterable,
                    body: specialize_statements(body, &mut inside, generic, signatures, cache, generated, errors),
                }
            }
            Stmt::For {
                init,
                condition,
                step,
                body,
            } => {
                let env = &mut env.clone();
                Stmt::For {
                    init: Box::new(
                        specialize_statements(
                            std::slice::from_ref(&**init),
                            env,
                            generic,
                            signatures,
                            cache,
                            generated,
                            errors,
                        )
                        .remove(0),
                    ),
                    condition: specialize_expr(
                        condition, env, generic, signatures, cache, generated, errors,
                    ),
                    step: Box::new(
                        specialize_statements(
                            std::slice::from_ref(&**step),
                            &mut env.clone(),
                            generic,
                            signatures,
                            cache,
                            generated,
                            errors,
                        )
                        .remove(0),
                    ),
                    body: specialize_statements(
                        body,
                        &mut env.clone(),
                        generic,
                        signatures,
                        cache,
                        generated,
                        errors,
                    ),
                }
            }
            Stmt::TryCatch {
                body,
                binding,
                catch_body,
            } => Stmt::TryCatch {
                body: specialize_statements(
                    body,
                    &mut env.clone(),
                    generic,
                    signatures,
                    cache,
                    generated,
                    errors,
                ),
                binding: binding.clone(),
                catch_body: specialize_statements(
                    catch_body,
                    &mut env.clone(),
                    generic,
                    signatures,
                    cache,
                    generated,
                    errors,
                ),
            },
            Stmt::Stop => Stmt::Stop,
            Stmt::Skip => Stmt::Skip,
        })
        .collect()
}

fn replace_name_expression(expression: &Expr, name: String) -> Expr {
    match expression {
        Expr::Located(_, span) => Expr::Located(Box::new(Expr::Name(name)), *span),
        _ => Expr::Name(name),
    }
}

fn specialize_expr(
    expr: &Expr,
    env: &HashMap<String, Type>,
    generic: &HashMap<String, Function>,
    signatures: &mut HashMap<String, FunctionSignature>,
    cache: &mut HashMap<(String, String), String>,
    generated: &mut Vec<Function>,
    errors: &mut Vec<Diagnostic>,
) -> Expr {
    specialize_wanted(expr, None, env, generic, signatures, cache, generated, errors)
}

/// The type of what `base[...]` holds.
fn element_type(
    base: &Expr,
    env: &HashMap<String, Type>,
    signatures: &HashMap<String, FunctionSignature>,
) -> Option<Type> {
    match infer_generic_expr(base, env, signatures)? {
        Type::List(element) | Type::Map(_, element) => Some(*element),
        _ => None,
    }
}

/// The type that a struct has for a field, or an enum for the value of a variant.
fn wanted_part(whole: Option<&Type>, part: &str) -> Option<Type> {
    let Type::Named(name) = whole? else { return None };
    let layout = inferred_layout(name)?;
    match layout.variants {
        Some(variants) => variants.into_iter().find(|(name, _)| name == part)?.1.into_iter().next(),
        None => layout.fields.into_iter().find(|(name, _)| name == part).map(|(_, ty)| ty),
    }
}

/// `specialize_expr` for a place that wants a value of the type `wanted`. A generic function
/// whose arguments don't say what it makes, such as `read_form`, takes it from there.
#[allow(clippy::too_many_arguments)]
fn specialize_wanted(
    expr: &Expr,
    wanted: Option<&Type>,
    env: &HashMap<String, Type>,
    generic: &HashMap<String, Function>,
    signatures: &mut HashMap<String, FunctionSignature>,
    cache: &mut HashMap<(String, String), String>,
    generated: &mut Vec<Function>,
    errors: &mut Vec<Diagnostic>,
) -> Expr {
    match expr {
        Expr::Located(inner, span) => {
            let known = errors.len();
            let made = specialize_wanted(inner, wanted, env, generic, signatures, cache, generated, errors);
            for error in &mut errors[known..] {
                error.span = error.span.or(Some(*span));
            }
            Expr::Located(Box::new(made), *span)
        }
        Expr::Call {
            name,
            method,
            type_arguments,
            arguments,
            span,
        } => {
            let mut type_arguments = type_arguments.clone();
            let variable = names::plain(name).to_owned();
            let is_variable = matches!(env.get(&variable), Some(Type::Function(..)));
            let chosen = if is_variable {
                Some(variable)
            } else {
                method.then(|| {
                // Its own calls have to be specialized for its type to be known.
                let receiver = specialize_expr(
                    arguments.first()?, env, generic, signatures, cache, generated, &mut Vec::new(),
                );
                let receiver = infer_generic_expr(&receiver, env, signatures);
                method_of(name, receiver.as_ref(), signatures)
            }).flatten()
            };
            let name = chosen.as_ref().unwrap_or(name);
            let expected_parameters = match env.get(name) {
                Some(Type::Function(parameters, _)) => Some(parameters.clone()),
                _ => signatures.get(name).map(|signature| signature.parameters.clone()),
            };
            let wanted_argument = |index: usize| match (&expected_parameters, name.as_str()) {
                (Some(_), _) if generic.contains_key(name) => None,
                (Some(parameters), _) => parameters.get(index).cloned(),
                (None, AWAIT) => wanted.map(|result| Type::Task(Box::new(result.clone()))),
                (None, variant) => wanted_part(wanted, variant),
            };
            let arguments: Vec<_> = arguments
                .iter()
                .enumerate()
                .map(|(index, expression)| {
                    if let (Expr::Name(value), Some(parameters)) =
                        (unlocated(expression), &expected_parameters)
                    {
                        if let Some(expected) = parameters.get(index) {
                            if generic.contains_key(value) {
                                if let Some(mangled) = specialize_function_value(
                                    value, expected, generic, signatures, cache, generated, errors,
                                ) {
                                    return match expression {
                                        Expr::Located(_, span) => {
                                            Expr::Located(Box::new(Expr::Name(mangled)), *span)
                                        }
                                        _ => Expr::Name(mangled),
                                    };
                                }
                            }
                        }
                    }
                    specialize_wanted(
                        expression, wanted_argument(index).as_ref(), env, generic, signatures, cache, generated, errors,
                    )
                })
                .collect();
            let name = if generic.contains_key(name) {
                specialize_call(
                    name,
                    &std::mem::take(&mut type_arguments),
                    &arguments,
                    wanted,
                    env,
                    generic,
                    signatures,
                    cache,
                    generated,
                    errors,
                )
            } else {
                name.clone()
            };
            Expr::Call {
                name,
                method: *method,
                type_arguments,
                arguments,
                span: *span,
            }
        }
        Expr::List(items, span) => {
            let element = match wanted {
                Some(Type::List(element)) => Some(&**element),
                _ => None,
            };
            Expr::List(
                items
                    .iter()
                    .map(|item| specialize_wanted(item, element, env, generic, signatures, cache, generated, errors))
                    .collect(),
                *span,
            )
        }
        Expr::Map(items, span) => Expr::Map(
            items
                .iter()
                .map(|(k, v)| {
                    let value = match wanted {
                        Some(Type::Map(_, value)) => Some((**value).clone()),
                        _ => bare_key(k).and_then(|field| wanted_part(wanted, field)),
                    };
                    (
                        specialize_expr(k, env, generic, signatures, cache, generated, errors),
                        specialize_wanted(v, value.as_ref(), env, generic, signatures, cache, generated, errors),
                    )
                })
                .collect(),
            *span,
        ),
        Expr::Tuple(items) => Expr::Tuple(
            items
                .iter()
                .map(|e| specialize_expr(e, env, generic, signatures, cache, generated, errors))
                .collect(),
        ),
        Expr::Index { base, index, span } => Expr::Index {
            base: Box::new(specialize_expr(
                base, env, generic, signatures, cache, generated, errors,
            )),
            index: Box::new(specialize_expr(
                index, env, generic, signatures, cache, generated, errors,
            )),
            span: *span,
        },
        Expr::Field { base, name } => Expr::Field {
            base: Box::new(specialize_expr(
                base, env, generic, signatures, cache, generated, errors,
            )),
            name: name.clone(),
        },
        Expr::Interpolated(parts, span) => Expr::Interpolated(
            parts
                .iter()
                .map(|part| match part {
                    InterpolationPart::Expr(inner) => InterpolationPart::Expr(specialize_expr(
                        inner, env, generic, signatures, cache, generated, errors,
                    )),
                    text => text.clone(),
                })
                .collect(),
            *span,
        ),
        Expr::Neg(e) => Expr::Neg(Box::new(specialize_expr(
            e, env, generic, signatures, cache, generated, errors,
        ))),
        Expr::Not(e) => Expr::Not(Box::new(specialize_expr(
            e, env, generic, signatures, cache, generated, errors,
        ))),
        Expr::Conditional { condition, then, otherwise } => Expr::Conditional {
            condition: Box::new(specialize_expr(
                condition, env, generic, signatures, cache, generated, errors,
            )),
            then: Box::new(specialize_wanted(
                then, wanted, env, generic, signatures, cache, generated, errors,
            )),
            otherwise: Box::new(specialize_wanted(
                otherwise, wanted, env, generic, signatures, cache, generated, errors,
            )),
        },
        Expr::Logical(a, op, b) => Expr::Logical(
            Box::new(specialize_expr(
                a, env, generic, signatures, cache, generated, errors,
            )),
            op.clone(),
            Box::new(specialize_expr(
                b, env, generic, signatures, cache, generated, errors,
            )),
        ),
        Expr::Compare(a, op, b) => Expr::Compare(
            Box::new(specialize_expr(
                a, env, generic, signatures, cache, generated, errors,
            )),
            op.clone(),
            Box::new(specialize_expr(
                b, env, generic, signatures, cache, generated, errors,
            )),
        ),
        Expr::Binary(a, op, b, span) => Expr::Binary(
            Box::new(specialize_expr(
                a, env, generic, signatures, cache, generated, errors,
            )),
            *op,
            Box::new(specialize_expr(
                b, env, generic, signatures, cache, generated, errors,
            )),
            *span,
        ),
        Expr::StructLiteral { name, fields } => Expr::StructLiteral {
            name: name.clone(),
            fields: fields
                .iter()
                .map(|(n, e)| {
                    let field = wanted_part(Some(&Type::Named(name.clone())), n);
                    (
                        n.clone(),
                        specialize_wanted(e, field.as_ref(), env, generic, signatures, cache, generated, errors),
                    )
                })
                .collect(),
        },
        Expr::Closure {
            params,
            result,
            body,
            span,
        } => {
            let mut inside = env.clone();
            inside.extend(params.iter().map(|p| (p.name.clone(), p.ty.clone())));
            inside.insert(RESULT.to_owned(), result.clone());
            Expr::Closure {
                params: params.clone(),
                result: result.clone(),
                body: Box::new(specialize_wanted(
                    body, Some(result), &inside, generic, signatures, cache, generated, errors,
                )),
                span: *span,
            }
        }
        Expr::Block(statements) => Expr::Block(specialize_statements(
            statements,
            &mut env.clone(),
            generic,
            signatures,
            cache,
            generated,
            errors,
        )),
        Expr::EnumVariant {
            enum_name,
            variant,
            arguments,
            called,
        } => Expr::EnumVariant {
            called: *called,
            enum_name: enum_name.clone(),
            variant: variant.clone(),
            arguments: arguments
                .iter()
                .map(|e| specialize_expr(e, env, generic, signatures, cache, generated, errors))
                .collect(),
        },
        Expr::Match { subject, arms } => {
            let subject = specialize_expr(subject, env, generic, signatures, cache, generated, errors);
            let subject_type = infer_generic_expr(&subject, env, signatures);
            Expr::Match {
                subject: Box::new(subject),
                arms: arms
                    .iter()
                    .map(|arm| {
                        let env = arm_environment(arm, subject_type.as_ref(), env);
                        MatchArm {
                            enum_name: arm.enum_name.clone(),
                            variant: arm.variant.clone(),
                            binding: arm.binding.clone(),
                            values: arm.values.clone(),
                            body: Box::new(specialize_wanted(
                                &arm.body, wanted, &env, generic, signatures, cache, generated, errors,
                            )),
                        }
                    })
                    .collect(),
            }
        }
        other => other.clone(),
    }
}

fn validate_type(ty: &Type, layouts: &HashMap<String, StructLayout>, errors: &mut Vec<Diagnostic>) {
    match ty {
        Type::Named(name) if !layouts.contains_key(name) => errors.push(Diagnostic {
            message: format!("unknown type `{name}`"),
            span: None,
        }),
        Type::List(element) | Type::Task(element) => validate_type(element, layouts, errors),
        Type::Map(key, value) => {
            validate_type(key, layouts, errors);
            validate_type(value, layouts, errors);
            if **key != Type::String {
                errors.push(Diagnostic {
                    message: "map keys must be string".into(),
                    span: None,
                });
            }
        }
        Type::Tuple(elements) => {
            for element in elements {
                validate_type(element, layouts, errors);
            }
        }
        Type::Function(parameters, result) => {
            for parameter in parameters {
                validate_type(parameter, layouts, errors);
            }
            validate_type(result, layouts, errors);
        }
        _ => {}
    }
}
fn layouts(program: &Program, errors: &mut Vec<Diagnostic>) -> HashMap<String, StructLayout> {
    let mut layouts = HashMap::new();
    layouts.insert(
        "Error".into(),
        StructLayout {
            fields: vec![
                ("message".into(), Type::String),
                ("code".into(), Type::String),
                ("name".into(), Type::String),
                ("hint".into(), Type::String),
                ("function".into(), Type::String),
                ("offset".into(), Type::I64),
                ("line".into(), Type::I64),
                ("column".into(), Type::I64),
                ("file".into(), Type::String),
            ],
            variants: None,
        },
    );
    for structure in &program.structs {
        let mut fields = vec![];
        let mut names = HashMap::new();
        for field in &structure.fields {
            if names.insert(field.name.clone(), ()).is_some() {
                errors.push(Diagnostic {
                    message: format!("duplicate field `{}`", field.name),
                    span: None,
                });
            }
            fields.push((field.name.clone(), field.ty.clone()));
        }
        if layouts
            .insert(
                structure.name.clone(),
                StructLayout {
                    fields,
                    variants: None,
                },
            )
            .is_some()
        {
            errors.push(Diagnostic {
                message: format!("duplicate struct `{}`", structure.name),
                span: None,
            });
        }
    }
    for enumeration in &program.enums {
        let variants = enumeration
            .variants
            .iter()
            .map(|variant| (variant.name.clone(), variant.payload.clone()))
            .collect();
        let fields = vec![("__tag".into(), Type::I32)];
        if layouts
            .insert(
                enumeration.name.clone(),
                StructLayout {
                    fields,
                    variants: Some(variants),
                },
            )
            .is_some()
        {
            errors.push(Diagnostic {
                message: format!("duplicate type `{}`", enumeration.name),
                span: None,
            });
        }
    }
    layouts
}

/// The types that an `Option` is often made of without anyone writing it, as in `Some(3)`.
fn simple_types() -> Vec<Type> {
    let mut types = vec![Type::I32, Type::I64, Type::F64, Type::Bool, Type::String, Type::Bytes, Type::Null];
    types.extend(types.clone().into_iter().map(|ty| Type::List(Box::new(ty))));
    types.push(Type::Map(Box::new(Type::String), Box::new(Type::String)));
    types
}

/// Makes the generic types that a program uses. The structs join its own, so that what
/// follows doesn't have to know where they come from.
fn complete_layouts(program: &mut Program, layouts: &mut HashMap<String, StructLayout>) {
    let mut types = simple_types();
    types.extend(generics::types_used(program));
    let made = TEMPLATES.with(|templates| {
        let templates = templates.borrow();
        types.extend(layouts.keys().filter(|name| !templates.has(name)).cloned().map(Type::Named));
        generics::complete(layouts, &templates, &types, Some("Option"))
    });
    program.structs.extend(made.into_iter().filter_map(|concrete| match concrete {
        generics::Concrete::Struct(structure) => Some(structure),
        generics::Concrete::Enum(_) => None,
    }));
}

/// Gives enums their room, and refuses types that would need endless memory.
fn finish_layouts(layouts: &mut HashMap<String, StructLayout>, errors: &mut Vec<Diagnostic>) {
    // An enum has room for its largest payload, which can hold any of the other types.
    let sizes: Vec<_> = layouts
        .iter()
        .filter(|(_, layout)| layout.variants.is_some())
        .map(|(name, _)| (name.clone(), abi_lanes(&Type::Named(name.clone()), layouts)))
        .collect();
    for (name, lanes) in sizes {
        let payload = (0..lanes - 1).map(|index| (format!("__payload{index}"), Type::I64));
        layouts.get_mut(&name).unwrap().fields.extend(payload);
    }
    let mut states = HashMap::new();
    for name in layouts.keys().cloned().collect::<Vec<_>>() {
        validate_layout(&name, layouts, &mut states, errors);
    }
}

fn abi_lanes(ty: &Type, layouts: &HashMap<String, StructLayout>) -> usize {
    abi_lanes_within(ty, layouts, &mut Vec::new())
}

/// `visiting` holds the named types being sized, so a recursive struct, which
/// validate_layout reports, ends the count instead of recursing forever.
fn abi_lanes_within(ty: &Type, layouts: &HashMap<String, StructLayout>, visiting: &mut Vec<String>) -> usize {
    match ty {
        Type::String | Type::Function(_, _) | Type::I128 | Type::U128 => 2,
        Type::Tuple(items) => items
            .iter()
            .map(|item| abi_lanes_within(item, layouts, visiting))
            .sum(),
        Type::Named(name) => {
            if visiting.contains(name) {
                return 1;
            }
            let Some(layout) = layouts.get(name) else {
                return 1;
            };
            visiting.push(name.clone());
            let lanes = match &layout.variants {
                Some(variants) => {
                    let payloads = variants.iter().map(|(_, payload)| {
                        let types = payload.iter();
                        types.map(|ty| abi_lanes_within(ty, layouts, visiting)).sum()
                    });
                    1 + payloads.max().unwrap_or(0)
                }
                None => {
                    let fields = layout.fields.iter();
                    fields.map(|(_, ty)| abi_lanes_within(ty, layouts, visiting)).sum()
                }
            };
            visiting.pop();
            lanes
        }
        _ => 1,
    }
}

fn validate_layout(
    name: &str,
    layouts: &HashMap<String, StructLayout>,
    states: &mut HashMap<String, u8>,
    errors: &mut Vec<Diagnostic>,
) {
    match states.get(name) {
        Some(1) => {
            errors.push(Diagnostic {
                message: if layouts[name].variants.is_some() {
                    format!("enum `{name}` contains itself: keep the inner value in a list")
                } else {
                    "recursive struct layout".into()
                },
                span: None,
            });
            return;
        }
        Some(2) => return,
        _ => {}
    }
    states.insert(name.into(), 1);
    for (_, ty) in &layouts[name].fields {
        if let Type::Named(field_type) = ty {
            if layouts.contains_key(field_type) {
                validate_layout(field_type, layouts, states, errors);
            } else if !generics::is_open(field_type) {
                errors.push(Diagnostic {
                    message: format!("unknown struct `{field_type}`"),
                    span: None,
                });
            }
        }
    }
    let variants = layouts[name].variants.iter().flatten();
    for ty in variants.flat_map(|(_, payload)| payload) {
        if let Type::Named(payload_type) = ty
            && layouts.contains_key(payload_type)
        {
            validate_layout(payload_type, layouts, states, errors);
        }
    }
    states.insert(name.into(), 2);
}

/// The functions of the runtime that all work the same way: `host_wait` is
/// `xenith_host_wait` in C. That gets the lanes of its arguments, and a place for those of
/// its result. The standard modules wrap them.
fn host_functions() -> Vec<(&'static str, Vec<Type>, Type)> {
    let list = |element: Type| Type::List(Box::new(element));
    vec![
        ("bytes", vec![Type::String], Type::Bytes),
        ("host_text_from_bytes", vec![Type::Bytes], Type::Tuple(vec![Type::String, Type::Bool])),
        ("host_text_contains", vec![Type::String, Type::String], Type::Bool),
        ("host_text_chars", vec![Type::String], list(Type::Char)),
        ("host_text_index_of", vec![Type::String, Type::String, Type::I32], Type::I32),
        ("host_text_split", vec![Type::String, Type::String], list(Type::String)),
        ("host_text_join", vec![list(Type::String), Type::String], Type::String),
        ("host_text_slice", vec![Type::String, Type::I32, Type::I32], Type::String),
        ("host_text_trim", vec![Type::String], Type::String),
        ("host_text_starts_with", vec![Type::String, Type::String], Type::Bool),
        ("host_text_ends_with", vec![Type::String, Type::String], Type::Bool),
        ("host_text_lower", vec![Type::String], Type::String),
        ("host_text_upper", vec![Type::String], Type::String),
        ("host_text_replace", vec![Type::String, Type::String, Type::String], Type::String),
        ("host_text_parse_i64", vec![Type::String], Type::Tuple(vec![Type::I64, Type::Bool])),
        ("host_text_parse_float", vec![Type::String], Type::Tuple(vec![Type::F64, Type::Bool])),
        ("host_bytes_add", vec![Type::Bytes, Type::Bytes], Type::Bytes),
        ("host_bytes_from_list", vec![list(Type::I32)], Type::Bytes),
        ("host_bytes_index_of", vec![Type::Bytes, Type::Bytes, Type::I32], Type::I32),
        ("host_bytes_of_i64", vec![Type::I64, Type::I32, Type::Bool], Type::Bytes),
        ("host_bytes_to_i64", vec![Type::Bytes, Type::I32, Type::I32, Type::Bool], Type::I64),
        ("host_bytes_of_float", vec![Type::F64, Type::Bool], Type::Bytes),
        ("host_bytes_to_float", vec![Type::Bytes, Type::I32, Type::I32, Type::Bool], Type::F64),
        ("host_db_column_name", vec![Type::I64, Type::I32], Type::String),
        ("host_db_row", vec![Type::I64], list(Type::Named(generics::applied("Option", &[Type::String])))),
        ("host_task_spawn", vec![Type::Function(vec![], Box::new(Type::Null))], Type::I64),
        ("host_task_wait", vec![Type::I64], Type::Null),
        ("host_task_wait_all", vec![], Type::Null),
        ("host_task_pause", vec![], Type::Null),
        ("host_task_wait_for_stop", vec![], Type::Null),
        ("host_task_workers", vec![Type::I32], Type::I32),
        ("host_shared_get", vec![Type::String], Type::I64),
        (
            "host_shared_replace",
            vec![Type::String, Type::I64, Type::I64, Type::I64],
            Type::Bool,
        ),
        ("host_shared_serial", vec![], Type::I64),
        ("host_shared_publish", vec![Type::String, Type::Bytes], Type::Null),
        ("host_shared_position", vec![], Type::I64),
        (
            "host_shared_next",
            vec![Type::String, Type::I64],
            Type::Tuple(vec![Type::Bytes, Type::I64]),
        ),
        ("host_task_processors", vec![], Type::I32),
        ("host_tls_server", vec![Type::String, Type::String], Type::Tuple(vec![Type::I64, Type::String])),
        ("host_tls_secure", vec![Type::I64, Type::I64], Type::String),
        (
            "host_tls_connect",
            vec![Type::String, Type::String, Type::String],
            Type::Tuple(vec![Type::I64, Type::String]),
        ),
        (
            "host_tls_upgrade",
            vec![Type::I64, Type::String, Type::String, Type::Bool],
            Type::String,
        ),
        ("host_bytes_slice", vec![Type::Bytes, Type::I32, Type::I32], Type::Bytes),
        ("host_bytes_to_base64", vec![Type::Bytes, Type::Bool], Type::String),
        (
            "host_bytes_from_base64",
            vec![Type::String, Type::Bool],
            Type::Tuple(vec![Type::Bytes, Type::Bool]),
        ),
        ("host_bytes_join", vec![list(Type::Bytes)], Type::Bytes),
        ("host_bytes_xor", vec![Type::Bytes, Type::Bytes], Type::Bytes),
        ("host_compress_gzip", vec![Type::Bytes], Type::Tuple(vec![Type::Bytes, Type::String])),
        (
            "host_compress_gunzip",
            vec![Type::Bytes, Type::I64],
            Type::Tuple(vec![Type::Bytes, Type::String]),
        ),
        ("host_crypto_md5", vec![Type::Bytes], Type::Bytes),
        ("host_crypto_sha1", vec![Type::Bytes], Type::Bytes),
        ("host_crypto_sha256", vec![Type::Bytes], Type::Bytes),
        ("host_crypto_hmac_sha256", vec![Type::Bytes, Type::Bytes], Type::Bytes),
        ("host_crypto_same", vec![Type::Bytes, Type::Bytes], Type::Bool),
        ("host_crypto_hash_password", vec![Type::String], Type::String),
        ("host_crypto_check_password", vec![Type::String, Type::String], Type::Bool),
        (
            "host_fs_read_part",
            vec![Type::String, Type::I64, Type::I64],
            Type::Tuple(vec![Type::Bytes, Type::String]),
        ),
        ("host_fs_modified", vec![Type::String], Type::Tuple(vec![Type::I64, Type::String])),
        ("host_fs_rename", vec![Type::String, Type::String], Type::String),
        ("host_decimal_read", vec![Type::String], Type::Tuple(vec![Type::I64, Type::I32, Type::Bool])),
        (
            "host_decimal_operate",
            vec![Type::String, Type::I64, Type::I32, Type::I64, Type::I32],
            Type::Tuple(vec![Type::I64, Type::I32]),
        ),
        (
            "host_decimal_round",
            vec![Type::I64, Type::I32, Type::I32],
            Type::Tuple(vec![Type::I64, Type::I32]),
        ),
        ("host_decimal_text", vec![Type::I64, Type::I32, Type::I32], Type::String),
        ("host_decimal_float", vec![Type::I64, Type::I32], Type::F64),
        ("host_date_read", vec![Type::String], Type::Tuple(vec![Type::I64, Type::Bool])),
        ("host_date_parts", vec![Type::I64], Type::Tuple(vec![Type::I32; 7])),
        ("host_date_text", vec![Type::I64], Type::String),
        ("host_date_now", vec![], Type::I64),
        ("host_uuid_read", vec![Type::String], Type::String),
        ("host_uuid_new", vec![], Type::String),
        ("host_regex_problem", vec![Type::String], Type::String),
        ("host_regex_matches", vec![Type::String, Type::String], Type::Bool),
        ("host_regex_names", vec![Type::String], list(Type::String)),
        ("host_regex_find", vec![Type::String, Type::String, Type::I32], list(Type::I32)),
        ("host_regex_replace", vec![Type::String, Type::String, Type::String], Type::String),
    ]
}

/// What the decoders that `decoder_source` writes are made of. A text comes with its index,
/// from `host_json_index`, and a place in that; see `XenithJsonNode` in the runtime.
fn json_host_functions() -> Vec<(&'static str, Vec<Type>, Type)> {
    let place = || vec![Type::String, Type::Bytes, Type::I64];
    let with = |mut parameters: Vec<Type>, more: Vec<Type>| {
        parameters.extend(more);
        parameters
    };
    vec![
        ("host_json_index", vec![Type::String], Type::Bytes),
        ("host_fields_index", vec![Type::String], Type::Bytes),
        ("host_json_text", place(), Type::String),
        ("host_json_i32", place(), Type::I32),
        ("host_json_i64", place(), Type::I64),
        ("host_json_i128", place(), Type::I128),
        ("host_json_u128", place(), Type::U128),
        ("host_json_float", place(), Type::F64),
        ("host_json_bool", place(), Type::Bool),
        ("host_json_null", place(), Type::Null),
        ("host_json_is_null", vec![Type::Bytes, Type::I64], Type::Bool),
        ("host_json_next", vec![Type::Bytes, Type::I64], Type::I64),
        ("host_json_list", with(place(), vec![Type::I64]), Type::I64),
        ("host_json_object", place(), Type::I64),
        ("host_json_field", with(place(), vec![Type::String, Type::Bool]), Type::I64),
        ("host_json_variant", place(), Type::String),
        ("host_json_payload", vec![Type::Bytes, Type::I64], Type::I64),
        ("host_json_unknown", with(place(), vec![Type::String]), Type::Null),
        ("host_json_word", place(), Type::String),
        ("host_json_misfit", with(place(), vec![Type::String]), Type::Null),
        ("host_json_outside", with(place(), vec![Type::String]), Type::Null),
    ]
}

/// The result of a function in `host_functions` or `json_host_functions`.
pub(super) fn host_result(name: &str) -> Option<Type> {
    static RESULTS: std::sync::OnceLock<HashMap<&'static str, Type>> = std::sync::OnceLock::new();
    RESULTS
        .get_or_init(|| {
            host_functions()
                .into_iter()
                .chain(json_host_functions())
                .map(|(name, _, result)| (name, result))
                .collect()
        })
        .get(name)
        .cloned()
}

fn signatures(
    program: &Program,
    errors: &mut Vec<Diagnostic>,
) -> HashMap<String, FunctionSignature> {
    let mut signatures = HashMap::new();
    signatures.insert(
        "fs_read".into(),
        FunctionSignature {
            parameters: vec![Type::String],
            result: Type::Tuple(vec![Type::String, Type::String]),
        },
    );
    signatures.insert(
        "fs_write".into(),
        FunctionSignature {
            parameters: vec![Type::String, Type::String],
            result: Type::String,
        },
    );
    for (name, parameters, result) in [
        ("fs_append", vec![Type::String, Type::String], Type::String),
        (
            "fs_write_bytes",
            vec![Type::String, Type::Bytes],
            Type::String,
        ),
        (
            "fs_append_bytes",
            vec![Type::String, Type::Bytes],
            Type::String,
        ),
        (
            "fs_read_bytes",
            vec![Type::String],
            Type::Tuple(vec![Type::Bytes, Type::String]),
        ),
        ("fs_remove", vec![Type::String], Type::String),
        ("fs_exists", vec![Type::String], Type::Bool),
        ("fs_is_file", vec![Type::String], Type::Bool),
        ("fs_is_dir", vec![Type::String], Type::Bool),
        (
            "fs_size",
            vec![Type::String],
            Type::Tuple(vec![Type::I64, Type::String]),
        ),
        (
            "fs_list",
            vec![Type::String],
            Type::Tuple(vec![Type::List(Box::new(Type::String)), Type::String]),
        ),
        ("fs_create_dir", vec![Type::String], Type::String),
        ("fs_remove_dir", vec![Type::String], Type::String),
        (
            "env_get",
            vec![Type::String],
            Type::Tuple(vec![Type::String, Type::Bool]),
        ),
        ("env_set", vec![Type::String, Type::String], Type::Null),
        ("env_unset", vec![Type::String], Type::Null),
        (
            "env_vars",
            vec![],
            Type::Map(Box::new(Type::String), Box::new(Type::String)),
        ),
        ("env_args", vec![], Type::List(Box::new(Type::String))),
        (
            "env_cwd",
            vec![],
            Type::Tuple(vec![Type::String, Type::String]),
        ),
        ("env_exit", vec![Type::I32], Type::Null),
        (
            "cli_parse",
            vec![Type::List(Box::new(Type::String))],
            Type::Tuple(vec![
                Type::List(Box::new(Type::String)),
                Type::Map(Box::new(Type::String), Box::new(Type::String)),
                Type::List(Box::new(Type::String)),
            ]),
        ),
        (
            "io_read_stdin",
            vec![],
            Type::Tuple(vec![Type::String, Type::String]),
        ),
        ("io_write_stdout", vec![Type::String], Type::String),
        ("io_write_stderr", vec![Type::String], Type::String),
        (
            "process_run",
            vec![Type::String, Type::List(Box::new(Type::String))],
            Type::Tuple(vec![Type::I32, Type::String, Type::String, Type::String]),
        ),
        (
            "process_become",
            vec![Type::String, Type::List(Box::new(Type::String))],
            Type::String,
        ),
        ("config_load", vec![Type::String], Type::I64),
        (
            "config_get_string",
            vec![Type::I64, Type::String, Type::String],
            Type::String,
        ),
        (
            "config_get_i32",
            vec![Type::I64, Type::String, Type::I32],
            Type::I32,
        ),
        (
            "config_get_i64",
            vec![Type::I64, Type::String, Type::I64],
            Type::I64,
        ),
        (
            "config_get_bool",
            vec![Type::I64, Type::String, Type::Bool],
            Type::Bool,
        ),
        (
            "config_required",
            vec![Type::I64, Type::String],
            Type::String,
        ),
        ("config_close", vec![Type::I64], Type::Null),
        ("db_open", vec![Type::String], Type::I64),
        ("db_exec", vec![Type::I64, Type::String], Type::String),
        ("db_prepare", vec![Type::I64, Type::String], Type::I64),
        (
            "db_bind_i64",
            vec![Type::I64, Type::I32, Type::I64],
            Type::Null,
        ),
        (
            "db_bind_float",
            vec![Type::I64, Type::I32, Type::F64],
            Type::Null,
        ),
        (
            "db_bind_string",
            vec![Type::I64, Type::I32, Type::String],
            Type::Null,
        ),
        (
            "db_bind_bool",
            vec![Type::I64, Type::I32, Type::Bool],
            Type::Null,
        ),
        ("db_bind_null", vec![Type::I64, Type::I32], Type::Null),
        ("db_step", vec![Type::I64], Type::Bool),
        ("db_column_i64", vec![Type::I64, Type::I32], Type::I64),
        ("db_column_float", vec![Type::I64, Type::I32], Type::F64),
        ("db_column_string", vec![Type::I64, Type::I32], Type::String),
        ("db_column_is_null", vec![Type::I64, Type::I32], Type::Bool),
        ("db_column_count", vec![Type::I64], Type::I32),
        ("db_reset", vec![Type::I64], Type::Null),
        ("db_finalize", vec![Type::I64], Type::Null),
        (
            "db_error_detail",
            vec![Type::String],
            Type::Tuple(vec![Type::String, Type::String]),
        ),
        ("db_close", vec![Type::I64], Type::Null),
        ("db_store", vec![Type::I64, Type::String], Type::I64),
        (
            "db_find",
            vec![Type::I64, Type::I64],
            Type::Tuple(vec![Type::String, Type::String]),
        ),
        (
            "db_find_map",
            vec![Type::I64, Type::I64],
            Type::Map(Box::new(Type::String), Box::new(Type::String)),
        ),
        (
            "db_map_i64",
            vec![
                Type::Map(Box::new(Type::String), Box::new(Type::String)),
                Type::String,
            ],
            Type::I64,
        ),
        (
            "db_map_i32",
            vec![
                Type::Map(Box::new(Type::String), Box::new(Type::String)),
                Type::String,
            ],
            Type::I32,
        ),
        (
            "db_map_bool",
            vec![
                Type::Map(Box::new(Type::String), Box::new(Type::String)),
                Type::String,
            ],
            Type::Bool,
        ),
        (
            "db_map_string",
            vec![
                Type::Map(Box::new(Type::String), Box::new(Type::String)),
                Type::String,
            ],
            Type::String,
        ),
        (
            "db_set_i32",
            vec![
                Type::Map(Box::new(Type::String), Box::new(Type::String)),
                Type::String,
                Type::I32,
            ],
            Type::Null,
        ),
        (
            "db_set_i64",
            vec![
                Type::Map(Box::new(Type::String), Box::new(Type::String)),
                Type::String,
                Type::I64,
            ],
            Type::Null,
        ),
        (
            "db_set_bool",
            vec![
                Type::Map(Box::new(Type::String), Box::new(Type::String)),
                Type::String,
                Type::Bool,
            ],
            Type::Null,
        ),
        (
            "db_set_string",
            vec![
                Type::Map(Box::new(Type::String), Box::new(Type::String)),
                Type::String,
                Type::String,
            ],
            Type::Null,
        ),
        (
            "db_insert",
            vec![
                Type::I64,
                Type::Map(Box::new(Type::String), Box::new(Type::String)),
            ],
            Type::I64,
        ),
        ("db_delete", vec![Type::I64, Type::I64], Type::String),
        (
            "db_update",
            vec![
                Type::I64,
                Type::I64,
                Type::Map(Box::new(Type::String), Box::new(Type::String)),
            ],
            Type::String,
        ),
        (
            "db_all",
            vec![Type::I64],
            Type::List(Box::new(Type::Map(
                Box::new(Type::String),
                Box::new(Type::String),
            ))),
        ),
        (
            "db_filter",
            vec![Type::I64, Type::String, Type::String],
            Type::List(Box::new(Type::Map(
                Box::new(Type::String),
                Box::new(Type::String),
            ))),
        ),
        (
            "db_order",
            vec![Type::I64, Type::String, Type::Bool],
            Type::List(Box::new(Type::Map(
                Box::new(Type::String),
                Box::new(Type::String),
            ))),
        ),
        (
            "db_page",
            vec![Type::I64, Type::I64, Type::I64],
            Type::List(Box::new(Type::Map(
                Box::new(Type::String),
                Box::new(Type::String),
            ))),
        ),
        (
            "db_query",
            vec![
                Type::I64,
                Type::String,
                Type::String,
                Type::String,
                Type::Bool,
                Type::I64,
                Type::I64,
            ],
            Type::List(Box::new(Type::Map(
                Box::new(Type::String),
                Box::new(Type::String),
            ))),
        ),
        ("db_begin", vec![Type::I64], Type::String),
        ("db_commit", vec![Type::I64], Type::String),
        ("db_rollback", vec![Type::I64], Type::String),
        ("tcp_bind", vec![Type::String, Type::I64], Type::I64),
        ("tcp_accept", vec![Type::I64], Type::I64),
        (
            "tcp_read",
            vec![Type::I64, Type::I64],
            Type::Tuple(vec![Type::Bytes, Type::String]),
        ),
        ("tcp_write", vec![Type::I64, Type::Bytes], Type::String),
        ("tcp_close", vec![Type::I64], Type::Null),
        ("tcp_connect", vec![Type::String], Type::I64),
        (
            "tcp_timeout",
            vec![Type::I64, Type::I64, Type::I64],
            Type::String,
        ),
        ("tcp_local", vec![Type::I64], Type::String),
        ("tcp_peer", vec![Type::I64], Type::String),
        ("tcp_poller", vec![], Type::I64),
        ("tcp_watch", vec![Type::I64, Type::I64], Type::Null),
        ("tcp_unwatch", vec![Type::I64, Type::I64], Type::Null),
        (
            "tcp_ready",
            vec![Type::I64, Type::I64, Type::I64],
            Type::List(Box::new(Type::I64)),
        ),
        ("time_unix_seconds", vec![], Type::I64),
        ("time_unix_millis", vec![], Type::I64),
        ("time_monotonic_millis", vec![], Type::I64),
        ("time_sleep_millis", vec![Type::I64], Type::Null),
        ("random_integer", vec![Type::I64, Type::I64], Type::I64),
        ("random_bytes", vec![Type::I64], Type::Bytes),
        ("json_validate", vec![Type::String], Type::String),
        ("json_escape", vec![Type::String], Type::String),
        ("json_object_new", vec![], Type::String),
        ("json_array_new", vec![], Type::String),
        (
            "json_object_set",
            vec![Type::String, Type::String, Type::String],
            Type::Tuple(vec![Type::String, Type::String]),
        ),
        (
            "json_object_remove",
            vec![Type::String, Type::String],
            Type::Tuple(vec![Type::String, Type::String]),
        ),
        (
            "json_array_append",
            vec![Type::String, Type::String],
            Type::Tuple(vec![Type::String, Type::String]),
        ),
        (
            "json_array_set",
            vec![Type::String, Type::I64, Type::String],
            Type::Tuple(vec![Type::String, Type::String]),
        ),
        (
            "json_array_remove",
            vec![Type::String, Type::I64],
            Type::Tuple(vec![Type::String, Type::String]),
        ),
        (
            "json_size",
            vec![Type::String],
            Type::Tuple(vec![Type::I64, Type::String]),
        ),
        (
            "json_keys",
            vec![Type::String],
            Type::Tuple(vec![Type::String, Type::String]),
        ),
        (
            "json_float",
            vec![Type::String],
            Type::Tuple(vec![Type::F64, Type::String]),
        ),
        (
            "json_float_text",
            vec![Type::F64],
            Type::Tuple(vec![Type::String, Type::String]),
        ),
        (
            "json_kind",
            vec![Type::String],
            Type::Tuple(vec![Type::String, Type::String]),
        ),
        (
            "json_get",
            vec![Type::String, Type::String],
            Type::Tuple(vec![Type::String, Type::String]),
        ),
        (
            "json_at",
            vec![Type::String, Type::I64],
            Type::Tuple(vec![Type::String, Type::String]),
        ),
        (
            "json_format",
            vec![Type::String],
            Type::Tuple(vec![Type::String, Type::String]),
        ),
        (
            "json_object",
            vec![Type::String],
            Type::Tuple(vec![
                Type::Map(Box::new(Type::String), Box::new(Type::String)),
                Type::String,
            ]),
        ),
        (
            "json_string",
            vec![Type::String],
            Type::Tuple(vec![Type::String, Type::String]),
        ),
        (
            "json_i64",
            vec![Type::String],
            Type::Tuple(vec![Type::I64, Type::String]),
        ),
        (
            "json_bool",
            vec![Type::String],
            Type::Tuple(vec![Type::Bool, Type::String]),
        ),
    ] {
        signatures.insert(name.into(), FunctionSignature { parameters, result });
    }
    for (name, parameters, result) in host_functions() {
        signatures.insert(name.into(), FunctionSignature { parameters, result });
    }
    for function in &program.functions {
        let signature = FunctionSignature {
            parameters: function
                .params
                .iter()
                .map(|parameter| parameter.ty.clone())
                .collect(),
            result: function.result.clone(),
        };
        if signatures
            .insert(function.name.clone(), signature)
            .is_some()
        {
            errors.push(Diagnostic {
                message: format!("duplicate function `{}`", function.name),
                span: None,
            });
        }
    }
    signatures
}

/// The type that `i32(x)`, `u8(x)`, `f64(x)`, `char(x)` and the like convert to.
pub(super) fn conversion(name: &str) -> Option<Type> {
    if name == "char" {
        return Some(Type::Char);
    }
    Type::number(name)
}

/// Keeps the type found for a name that was written without one, for an editor to show.
fn remember_binding(function: &Function, span: Span, written: &Option<Type>, found: &Option<Type>) {
    if let (None, Some(found)) = (written, found) {
        super::hints::remember(function, span, found);
    }
}

/// `remember_binding` for the names of a `for (name in ...)`.
fn remember_bindings(function: &Function, spans: &[Span], found: &[&Type]) {
    for (span, found) in spans.iter().zip(found) {
        super::hints::remember(function, *span, found);
    }
}

fn check_function(
    function: &Function,
    signatures: &HashMap<String, FunctionSignature>,
    layouts: &HashMap<String, StructLayout>,
    errors: &mut Vec<Diagnostic>,
) {
    let mut names = HashMap::new();
    for parameter in &function.params {
        if names
            .insert(
                parameter.name.clone(),
                (parameter.ty.clone(), parameter.mutable),
            )
            .is_some()
        {
            errors.push(Diagnostic {
                message: format!("duplicate parameter `{}`", parameter.name),
                span: None,
            });
        }
    }
    if !function.external {
        super::hints::enter(function);
        check_body(function, &function.body, names, signatures, layouts, errors);
    }
}

/// Checks the body of a function or closure. `names` are the parameters, and what a
/// closure can see around it.
fn check_body(
    function: &Function,
    body: &[Stmt],
    mut names: HashMap<String, (Type, bool)>,
    signatures: &HashMap<String, FunctionSignature>,
    layouts: &HashMap<String, StructLayout>,
    errors: &mut Vec<Diagnostic>,
) {
    let mut declared: HashSet<String> =
        function.params.iter().map(|parameter| parameter.name.clone()).collect();
    let mut returned = false;
    for statement in body {
        match statement {
            Stmt::ForIn {
                names: bindings,
                spans,
                iterable,
                body,
            } => {
                let iterable_type = expr(iterable, &names, signatures, layouts, errors);
                let mut loop_names = names.clone();
                match (bindings.as_slice(), iterable_type) {
                    ([binding], Some(Type::List(element))) => {
                        remember_bindings(function, spans, &[&element]);
                        loop_names.insert(binding.clone(), (*element, false));
                    }
                    ([binding], Some(Type::Map(key, _))) => {
                        remember_bindings(function, spans, &[&key]);
                        loop_names.insert(binding.clone(), (*key, false));
                    }
                    ([key, value], Some(Type::Map(key_ty, value_ty))) => {
                        remember_bindings(function, spans, &[&key_ty, &value_ty]);
                        loop_names.insert(key.clone(), (*key_ty, false));
                        loop_names.insert(value.clone(), (*value_ty, false));
                    }
                    _ => errors.push(Diagnostic {
                        message: "for-in expects a list or map with one or two bindings".into(),
                        span: None,
                    }),
                }
                let _ = check_block(body, &loop_names, function, signatures, layouts, errors, 1);
            }
            Stmt::For {
                init,
                condition,
                step,
                body,
            } => {
                let mut loop_names = names.clone();
                if let Stmt::Let {
                    name,
                    mutable,
                    ty,
                    value,
                    span,
                } = init.as_ref()
                {
                    let value_type =
                        typed_literal(value, ty, &loop_names, signatures, layouts, errors);
                    remember_binding(function, *span, ty, &value_type);
                    if let Some(annotation) = ty {
                        validate_type(annotation, layouts, errors);
                    }
                    loop_names.insert(
                        name.clone(),
                        (ty.clone().or(value_type).unwrap_or(Type::I32), *mutable),
                    );
                } else {
                    errors.push(Diagnostic {
                        message: "for initializer must be a binding".into(),
                        span: None,
                    });
                }
                if expr(condition, &loop_names, signatures, layouts, errors) != Some(Type::Bool) {
                    errors.push(Diagnostic {
                        message: "for condition must be bool".into(),
                        span: expression_span(condition),
                    });
                }
                if !matches!(step.as_ref(), Stmt::Assign { .. }) {
                    errors.push(Diagnostic {
                        message: "for step must be an assignment".into(),
                        span: None,
                    });
                }
                let _ = check_block(
                    std::slice::from_ref(step),
                    &loop_names,
                    function,
                    signatures,
                    layouts,
                    errors,
                    1,
                );
                let _ = check_block(body, &loop_names, function, signatures, layouts, errors, 1);
            }
            Stmt::While { condition, body } => {
                if expr(condition, &names, signatures, layouts, errors) != Some(Type::Bool) {
                    errors.push(Diagnostic {
                        message: "while condition must be bool".into(),
                        span: expression_span(condition),
                    });
                }
                let body_flow = check_block(body, &names, function, signatures, layouts, errors, 1);
                returned |= matches!(unlocated(condition), Expr::Bool(true))
                    && body_flow.returns
                    && !body_flow.breaks_loop;
            }
            Stmt::If {
                condition,
                then_body,
                else_body,
            } => {
                if expr(condition, &names, signatures, layouts, errors) != Some(Type::Bool) {
                    errors.push(Diagnostic {
                        message: "if condition must be bool".into(),
                        span: expression_span(condition),
                    });
                }
                let then_flow =
                    check_block(then_body, &names, function, signatures, layouts, errors, 0);
                let else_flow =
                    check_block(else_body, &names, function, signatures, layouts, errors, 0);
                returned |= then_flow.returns && else_flow.returns;
            }
            Stmt::Let {
                name,
                mutable,
                ty,
                value,
                span,
            } => {
                let duplicate = !declared.insert(name.clone());
                if duplicate {
                    errors.push(Diagnostic {
                        message: format!("duplicate binding `{name}`"),
                        span: None,
                    });
                }
                if let Some(ty) = ty {
                    validate_type(ty, layouts, errors);
                }
                let value_type = typed_literal(value, ty, &names, signatures, layouts, errors);
                remember_binding(function, *span, ty, &value_type);
                if let (Some(annotation), Some(inferred)) = (ty, value_type.clone()) {
                    if *annotation != inferred {
                        errors.push(Diagnostic {
                            message: format!(
                                "type mismatch for `{name}`: expected `{}`, found `{}`",
                                super::analyzer::display_type(annotation),
                                super::analyzer::display_type(&inferred),
                            ),
                            span: expression_span(value),
                        });
                    }
                }
                if !duplicate {
                    names.insert(
                        name.clone(),
                        (ty.clone().or(value_type).unwrap_or(Type::I32), *mutable),
                    );
                }
            }
            Stmt::Assign { name, value, span } => {
                if let Some((binding_type, mutable)) = names.get(name).cloned() {
                    if !mutable {
                        errors.push(Diagnostic {
                            message: format!("immutable binding `{name}`"),
                            span: located(*span),
                        });
                    }
                    if let Some(value_type) = expect_type(
                        value,
                        Some(&binding_type),
                        &names,
                        signatures,
                        layouts,
                        errors,
                    ) {
                        if value_type != binding_type {
                            errors.push(Diagnostic {
                                message: format!(
                                    "type mismatch for `{name}`: expected `{}`, found `{}`",
                                    super::analyzer::display_type(&binding_type),
                                    super::analyzer::display_type(&value_type),
                                ),
                                span: expression_span(value),
                            });
                        }
                    }
                } else {
                    errors.push(Diagnostic {
                        message: format!("unknown name `{name}`"),
                        span: located(*span),
                    });
                }
            }
            Stmt::FieldAssign { target, value } => {
                check_field_assignment(target, value, &names, signatures, layouts, errors)
            }
            Stmt::IndexAssign { base, index, value } => {
                let base_type = expr(base, &names, signatures, layouts, errors);
                if let Some(name) = root_name(base) {
                    if !names.get(name).is_some_and(|(_, mutable)| *mutable) {
                        errors.push(Diagnostic {
                            message: format!("immutable binding `{name}`"),
                            span: None,
                        });
                    }
                }
                let index_type = expr(index, &names, signatures, layouts, errors);
                let expected = match base_type {
                    Some(Type::List(element)) => {
                        if index_type != Some(Type::I32) {
                            errors.push(Diagnostic {
                                message: "list index must be i32".into(),
                                span: expression_span(index),
                            });
                        }
                        Some(*element)
                    }
                    Some(Type::Map(key, value)) => {
                        if index_type != Some(*key.clone()) {
                            errors.push(Diagnostic {
                                message: "map key type mismatch".into(),
                                span: expression_span(index),
                            });
                        }
                        Some(*value)
                    }
                    Some(Type::Bytes) => {
                        if index_type != Some(Type::I32) {
                            errors.push(Diagnostic {
                                message: "bytes index must be i32".into(),
                                span: expression_span(index),
                            });
                        }
                        Some(Type::I32)
                    }
                    _ => {
                        errors.push(Diagnostic {
                            message: "indexed assignment requires a collection".into(),
                            span: None,
                        });
                        None
                    }
                };
                let value_type =
                    expect_type(value, expected.as_ref(), &names, signatures, layouts, errors);
                if expected != value_type {
                    errors.push(Diagnostic {
                        message: "indexed assignment type mismatch".into(),
                        span: expression_span(value),
                    });
                }
            }
            Stmt::Return(value) => {
                returned = true;
                let actual =
                    expect_type(value, Some(&function.result), &names, signatures, layouts, errors);
                if actual != Some(function.result.clone()) {
                    errors.push(Diagnostic {
                        message: format!(
                            "return type mismatch in `{}`: expected `{}`, found `{}`",
                            function.name,
                            super::analyzer::display_type(&function.result),
                            display_optional_type(actual.as_ref()),
                        ),
                        span: expression_span(value),
                    });
                }
            }
            Stmt::Panic { value, .. } => {
                returned = true;
                if expr(value, &names, signatures, layouts, errors) != Some(Type::String) {
                    errors.push(Diagnostic {
                        message: "panic expects one string message".into(),
                        span: expression_span(value),
                    });
                }
            }
            Stmt::TryCatch {
                body,
                binding,
                catch_body,
            } => {
                let body_flow = check_block(body, &names, function, signatures, layouts, errors, 0);
                let mut catch_names = names.clone();
                catch_names.insert(binding.clone(), (Type::Named("Error".into()), false));
                let catch_flow = check_block(
                    catch_body,
                    &catch_names,
                    function,
                    signatures,
                    layouts,
                    errors,
                    0,
                );
                returned |= body_flow.returns && catch_flow.returns;
            }
            Stmt::Expr(value) => {
                let _ = expr(value, &names, signatures, layouts, errors);
            }
            Stmt::Stop => {
                errors.push(Diagnostic {
                    message: "stop outside a loop".into(),
                    span: None,
                });
            }
            Stmt::Skip => {
                errors.push(Diagnostic {
                    message: "skip outside a loop".into(),
                    span: None,
                });
            }
        }
    }
    if !returned {
        errors.push(Diagnostic {
            message: format!("{} must return", function.name),
            span: None,
        });
    }
}

fn check_block(
    statements: &[Stmt],
    inherited: &HashMap<String, (Type, bool)>,
    function: &Function,
    signatures: &HashMap<String, FunctionSignature>,
    layouts: &HashMap<String, StructLayout>,
    errors: &mut Vec<Diagnostic>,
    loop_depth: usize,
) -> Flow {
    let mut names = inherited.clone();
    let mut declared = HashSet::new();
    let mut flow = Flow {
        can_fall_through: true,
        ..Flow::default()
    };
    for statement in statements {
        if !flow.can_fall_through {
            break;
        }
        match statement {
            Stmt::ForIn {
                names: bindings,
                spans,
                iterable,
                body,
            } => {
                let iterable_type = expr(iterable, &names, signatures, layouts, errors);
                let mut loop_names = names.clone();
                match (bindings.as_slice(), iterable_type) {
                    ([binding], Some(Type::List(element))) => {
                        remember_bindings(function, spans, &[&element]);
                        loop_names.insert(binding.clone(), (*element, false));
                    }
                    ([binding], Some(Type::Map(key, _))) => {
                        remember_bindings(function, spans, &[&key]);
                        loop_names.insert(binding.clone(), (*key, false));
                    }
                    ([key, value], Some(Type::Map(key_ty, value_ty))) => {
                        remember_bindings(function, spans, &[&key_ty, &value_ty]);
                        loop_names.insert(key.clone(), (*key_ty, false));
                        loop_names.insert(value.clone(), (*value_ty, false));
                    }
                    _ => errors.push(Diagnostic {
                        message: "for-in expects a list or map with one or two bindings".into(),
                        span: None,
                    }),
                }
                let _ = check_block(
                    body,
                    &loop_names,
                    function,
                    signatures,
                    layouts,
                    errors,
                    loop_depth + 1,
                );
            }
            Stmt::For {
                init,
                condition,
                step,
                body,
            } => {
                let mut loop_names = names.clone();
                if let Stmt::Let {
                    name,
                    mutable,
                    ty,
                    value,
                    span,
                } = init.as_ref()
                {
                    let value_type =
                        typed_literal(value, ty, &loop_names, signatures, layouts, errors);
                    remember_binding(function, *span, ty, &value_type);
                    if let Some(annotation) = ty {
                        validate_type(annotation, layouts, errors);
                    }
                    loop_names.insert(
                        name.clone(),
                        (ty.clone().or(value_type).unwrap_or(Type::I32), *mutable),
                    );
                } else {
                    errors.push(Diagnostic {
                        message: "for initializer must be a binding".into(),
                        span: None,
                    });
                }
                if expr(condition, &loop_names, signatures, layouts, errors) != Some(Type::Bool) {
                    errors.push(Diagnostic {
                        message: "for condition must be bool".into(),
                        span: expression_span(condition),
                    });
                }
                if !matches!(step.as_ref(), Stmt::Assign { .. }) {
                    errors.push(Diagnostic {
                        message: "for step must be an assignment".into(),
                        span: None,
                    });
                }
                let _ = check_block(
                    std::slice::from_ref(step),
                    &loop_names,
                    function,
                    signatures,
                    layouts,
                    errors,
                    loop_depth + 1,
                );
                let _ = check_block(
                    body,
                    &loop_names,
                    function,
                    signatures,
                    layouts,
                    errors,
                    loop_depth + 1,
                );
            }
            Stmt::Let {
                name,
                mutable,
                ty,
                value,
                span,
            } => {
                let duplicate = !declared.insert(name.clone());
                if duplicate {
                    errors.push(Diagnostic {
                        message: format!("duplicate binding `{name}`"),
                        span: None,
                    });
                }
                if let Some(ty) = ty {
                    validate_type(ty, layouts, errors);
                }
                let value_type = typed_literal(value, ty, &names, signatures, layouts, errors);
                remember_binding(function, *span, ty, &value_type);
                if let (Some(annotation), Some(inferred)) = (ty, value_type.clone()) {
                    if *annotation != inferred {
                        errors.push(Diagnostic {
                            message: format!(
                                "type mismatch for `{name}`: expected `{}`, found `{}`",
                                super::analyzer::display_type(annotation),
                                super::analyzer::display_type(&inferred),
                            ),
                            span: expression_span(value),
                        });
                    }
                }
                if !duplicate {
                    names.insert(
                        name.clone(),
                        (ty.clone().or(value_type).unwrap_or(Type::I32), *mutable),
                    );
                }
            }
            Stmt::Assign { name, value, span } => match names.get(name).cloned() {
                Some((ty, mutable)) => {
                    if !mutable {
                        errors.push(Diagnostic {
                            message: format!("immutable binding `{name}`"),
                            span: located(*span),
                        });
                    }
                    let actual = expect_type(value, Some(&ty), &names, signatures, layouts, errors);
                    if actual.as_ref() != Some(&ty) {
                        errors.push(Diagnostic {
                            message: format!(
                                "type mismatch for `{name}`: expected `{}`, found `{}`",
                                super::analyzer::display_type(&ty),
                                display_optional_type(actual.as_ref()),
                            ),
                            span: expression_span(value),
                        });
                    }
                }
                None => errors.push(Diagnostic {
                    message: format!("unknown name `{name}`"),
                    span: located(*span),
                }),
            },
            Stmt::FieldAssign { target, value } => {
                check_field_assignment(target, value, &names, signatures, layouts, errors)
            }
            Stmt::IndexAssign { base, index, value } => {
                let base_type = expr(base, &names, signatures, layouts, errors);
                if let Some(name) = root_name(base) {
                    if !names.get(name).is_some_and(|(_, mutable)| *mutable) {
                        errors.push(Diagnostic {
                            message: format!("immutable binding `{name}`"),
                            span: None,
                        });
                    }
                }
                let index_type = expr(index, &names, signatures, layouts, errors);
                let expected = match base_type {
                    Some(Type::List(element)) => {
                        if index_type != Some(Type::I32) {
                            errors.push(Diagnostic {
                                message: "list index must be i32".into(),
                                span: expression_span(index),
                            });
                        }
                        Some(*element)
                    }
                    Some(Type::Map(key, value)) => {
                        if index_type != Some(*key.clone()) {
                            errors.push(Diagnostic {
                                message: "map key type mismatch".into(),
                                span: expression_span(index),
                            });
                        }
                        Some(*value)
                    }
                    Some(Type::Bytes) => {
                        if index_type != Some(Type::I32) {
                            errors.push(Diagnostic {
                                message: "bytes index must be i32".into(),
                                span: expression_span(index),
                            });
                        }
                        Some(Type::I32)
                    }
                    _ => None,
                };
                let value_type =
                    expect_type(value, expected.as_ref(), &names, signatures, layouts, errors);
                if expected != value_type {
                    errors.push(Diagnostic {
                        message: "indexed assignment type mismatch".into(),
                        span: expression_span(value),
                    });
                }
            }
            Stmt::Return(value) => {
                flow.returns = true;
                flow.can_fall_through = false;
                let actual =
                    expect_type(value, Some(&function.result), &names, signatures, layouts, errors);
                if actual != Some(function.result.clone()) {
                    errors.push(Diagnostic {
                        message: format!(
                            "return type mismatch in `{}`: expected `{}`, found `{}`",
                            function.name,
                            super::analyzer::display_type(&function.result),
                            display_optional_type(actual.as_ref()),
                        ),
                        span: expression_span(value),
                    });
                }
            }
            Stmt::Panic { value, .. } => {
                // What follows is never reached, but still checked.
                flow.returns = true;
                if expr(value, &names, signatures, layouts, errors) != Some(Type::String) {
                    errors.push(Diagnostic {
                        message: "panic expects one string message".into(),
                        span: None,
                    });
                }
            }
            Stmt::TryCatch {
                body,
                binding,
                catch_body,
            } => {
                let body_flow = check_block(
                    body, &names, function, signatures, layouts, errors, loop_depth,
                );
                let mut catch_names = names.clone();
                catch_names.insert(binding.clone(), (Type::Named("Error".into()), false));
                let catch_flow = check_block(
                    catch_body,
                    &catch_names,
                    function,
                    signatures,
                    layouts,
                    errors,
                    loop_depth,
                );
                flow.returns |= body_flow.returns && catch_flow.returns;
                flow.breaks_loop |= body_flow.breaks_loop || catch_flow.breaks_loop;
            }
            Stmt::Expr(value) => {
                let _ = expr(value, &names, signatures, layouts, errors);
            }
            Stmt::If {
                condition,
                then_body,
                else_body,
            } => {
                if expr(condition, &names, signatures, layouts, errors) != Some(Type::Bool) {
                    errors.push(Diagnostic {
                        message: "if condition must be bool".into(),
                        span: expression_span(condition),
                    });
                }
                let then_flow = check_block(
                    then_body, &names, function, signatures, layouts, errors, loop_depth,
                );
                let else_flow = check_block(
                    else_body, &names, function, signatures, layouts, errors, loop_depth,
                );
                flow.returns |= then_flow.returns && else_flow.returns;
                flow.breaks_loop |= then_flow.breaks_loop || else_flow.breaks_loop;
                flow.can_fall_through = then_flow.can_fall_through || else_flow.can_fall_through;
            }
            Stmt::While { condition, body } => {
                if expr(condition, &names, signatures, layouts, errors) != Some(Type::Bool) {
                    errors.push(Diagnostic {
                        message: "while condition must be bool".into(),
                        span: expression_span(condition),
                    });
                }
                let body_flow = check_block(
                    body,
                    &names,
                    function,
                    signatures,
                    layouts,
                    errors,
                    loop_depth + 1,
                );
                flow.returns |= matches!(unlocated(condition), Expr::Bool(true))
                    && body_flow.returns
                    && !body_flow.breaks_loop;
                flow.can_fall_through =
                    !matches!(unlocated(condition), Expr::Bool(true)) || body_flow.breaks_loop;
            }
            Stmt::Stop => {
                if loop_depth == 0 {
                    errors.push(Diagnostic {
                        message: "stop outside a loop".into(),
                        span: None,
                    });
                } else {
                    flow.breaks_loop = true;
                    flow.can_fall_through = false;
                }
            }
            Stmt::Skip => {
                if loop_depth == 0 {
                    errors.push(Diagnostic {
                        message: "skip outside a loop".into(),
                        span: None,
                    });
                } else {
                    flow.can_fall_through = false;
                }
            }
        }
    }
    flow
}

fn expr(
    expression: &Expr,
    names: &HashMap<String, (Type, bool)>,
    signatures: &HashMap<String, FunctionSignature>,
    layouts: &HashMap<String, StructLayout>,
    errors: &mut Vec<Diagnostic>,
) -> Option<Type> {
    match expression {
        Expr::Located(inner, span) => {
            let first_diagnostic = errors.len();
            let ty = expr(inner, names, signatures, layouts, errors);
            for diagnostic in &mut errors[first_diagnostic..] {
                diagnostic.span.get_or_insert(*span);
            }
            ty
        }
        Expr::Int(_, ty, _) | Expr::Float(_, ty, _) => Some(ty.clone()),
        Expr::Bool(_) => Some(Type::Bool),
        Expr::Null => Some(Type::Null),
        Expr::Tuple(elements) => Some(Type::Tuple(
            elements
                .iter()
                .filter_map(|element| expr(element, names, signatures, layouts, errors))
                .collect(),
        )),
        Expr::String(_) => Some(Type::String),
        Expr::Interpolated(parts, _) => {
            for part in parts {
                if let InterpolationPart::Expr(inner) = part {
                    let ty = expr(inner, names, signatures, layouts, errors);
                    if let Some(ty @ Type::Named(name)) = &ty {
                        let to_text = text_type(name).map(|(to_text, _)| to_text);
                        let own = std::slice::from_ref(ty);
                        let function = to_text
                            .or_else(|| function_of_type(ty, "to_text", own, &Type::String, signatures));
                        if let Some(function) = function {
                            remember_type_call(inner, function);
                            continue;
                        }
                    }
                    if let Some(ty) = ty
                        && !matches!(ty, Type::String | Type::Bool | Type::Char)
                        && !ty.is_number()
                    {
                        errors.push(Diagnostic {
                            message: format!(
                                "cannot interpolate a value of type `{}`: interpolation takes string, char, number and bool values, and types with a `to_text` function",
                                super::analyzer::display_type(&ty)
                            ),
                            span: expression_span(inner),
                        });
                    }
                }
            }
            Some(Type::String)
        }
        Expr::Bytes(_, _) => Some(Type::Bytes),
        Expr::Closure {
            params,
            result,
            body,
            ..
        } => {
            let mut closure_names = names.clone();
            let mut duplicate = HashSet::new();
            for parameter in params {
                if !duplicate.insert(parameter.name.clone()) {
                    errors.push(Diagnostic {
                        message: format!("duplicate closure parameter `{}`", parameter.name),
                        span: None,
                    });
                }
                closure_names.insert(parameter.name.clone(), (parameter.ty.clone(), false));
                validate_type(&parameter.ty, layouts, errors);
            }
            let mut captured = HashSet::new();
            collect_expr_names(expression, &mut captured);
            for name in captured {
                if names.get(&name).is_some_and(|(_, mutable)| *mutable) {
                    errors.push(Diagnostic {
                        message: format!("closures cannot capture mutable binding `{name}`"),
                        span: None,
                    });
                }
            }
            validate_type(result, layouts, errors);
            let function_type = Some(Type::Function(
                params
                    .iter()
                    .map(|parameter| parameter.ty.clone())
                    .collect(),
                Box::new(result.clone()),
            ));
            if let Expr::Block(_) = &**body {
                check_closure_body(expression, closure_names, signatures, layouts, errors);
                return function_type;
            }
            // The body is typed against the declared result, so a bare
            // `{ field: value }`, variant or `[]` takes its type from it.
            let body_type = field_value_type(body, Some(result), &closure_names, signatures, layouts, errors);
            if body_type != Some(result.clone()) {
                errors.push(Diagnostic {
                    message: "closure body does not match its result type".into(),
                    span: None,
                });
            }
            function_type
        }
        Expr::Block(_) => unreachable!("only closures have blocks"),
        Expr::List(elements, _) => {
            let parts: Vec<&Expr> = elements.iter().collect();
            let inferred = part_types(&parts, names, signatures, layouts, errors);
            let first = inferred.first().cloned().flatten();
            if first.is_none() {
                errors.push(Diagnostic {
                    message: "list literals cannot be empty without a type".into(),
                    span: None,
                });
            }
            if inferred.iter().any(|ty| *ty != first) {
                errors.push(Diagnostic {
                    message: "list elements must have the same type".into(),
                    span: None,
                });
            }
            first.map(|ty| Type::List(Box::new(ty)))
        }
        Expr::Map(pairs, _) => {
            refuse_bare_keys(pairs, errors);
            let keys: Vec<_> = pairs
                .iter()
                .map(|(key, _)| match bare_key(key) {
                    Some(_) => Some(Type::String),
                    None => expr(key, names, signatures, layouts, errors),
                })
                .collect();
            let parts: Vec<&Expr> = pairs.iter().map(|(_, value)| value).collect();
            let values = part_types(&parts, names, signatures, layouts, errors);
            let key = keys.first().cloned().flatten();
            let value = values.first().cloned().flatten();
            if key.is_none() || value.is_none() {
                errors.push(Diagnostic {
                    message: "map literals cannot be empty without a type".into(),
                    span: None,
                });
            }
            if keys.iter().any(|ty| *ty != key) || values.iter().any(|ty| *ty != value) {
                errors.push(Diagnostic {
                    message: "map keys and values must each have the same type".into(),
                    span: None,
                });
            }
            if key != Some(Type::String) {
                errors.push(Diagnostic {
                    message: "map keys must be string".into(),
                    span: None,
                });
            }
            match (key, value) {
                (Some(key), Some(value)) => Some(Type::Map(Box::new(key), Box::new(value))),
                _ => None,
            }
        }
        Expr::EnumVariant {
            enum_name,
            variant,
            arguments,
            ..
        } => {
            let Some(layout) = layouts.get(enum_name) else {
                errors.push(Diagnostic {
                    message: format!("unknown enum `{enum_name}`"),
                    span: None,
                });
                return None;
            };
            let Some(variants) = &layout.variants else {
                errors.push(Diagnostic {
                    message: format!("`{enum_name}` is not an enum"),
                    span: None,
                });
                return None;
            };
            let Some((_, payload)) = variants.iter().find(|(name, _)| name == variant) else {
                errors.push(Diagnostic {
                    message: format!("enum `{enum_name}` has no variant `{variant}`"),
                    span: None,
                });
                return None;
            };
            if arguments.len() != payload.len() {
                errors.push(Diagnostic {
                    message: format!(
                        "variant `{enum_name}::{variant}` expects {} payload values",
                        payload.len()
                    ),
                    span: None,
                });
            }
            for (argument, expected) in arguments.iter().zip(payload) {
                if expect_type(argument, Some(expected), names, signatures, layouts, errors)
                    != Some(expected.clone())
                {
                    errors.push(Diagnostic {
                        message: format!("variant `{enum_name}::{variant}` payload type mismatch"),
                        span: None,
                    });
                }
            }
            Some(Type::Named(enum_name.clone()))
        }
        Expr::Match { subject, arms } => match_type(subject, arms, None, names, signatures, layouts, errors),
        Expr::Neg(value) => {
            let ty = expr(value, names, signatures, layouts, errors);
            if let Some(unsigned) = ty.as_ref().filter(|ty| ty.is_integer() && !ty.is_signed()) {
                errors.push(Diagnostic {
                    message: format!(
                        "unary `-` on a `{}`, which has no values below zero",
                        super::analyzer::display_type(unsigned)
                    ),
                    span: None,
                });
            } else if !ty.as_ref().is_some_and(Type::is_number) {
                errors.push(Diagnostic {
                    message: "unary `-` requires an integer".into(),
                    span: None,
                });
            } else if constant_negation_overflows(value, ty.as_ref()) {
                errors.push(Diagnostic {
                    message: "integer overflow".into(),
                    span: None,
                });
            }
            ty
        }
        Expr::Not(value) => {
            if expr(value, names, signatures, layouts, errors) != Some(Type::Bool) {
                errors.push(Diagnostic {
                    message: "`!` requires bool".into(),
                    span: None,
                });
            }
            Some(Type::Bool)
        }
        Expr::Conditional { condition, then, otherwise } => {
            conditional_type(condition, then, otherwise, None, names, signatures, layouts, errors)
        }
        Expr::Logical(left, operator, right) => {
            let left_type = expr(left, names, signatures, layouts, errors);
            if left_type != Some(Type::Bool) {
                errors.push(Diagnostic {
                    message: format!("`{operator}` requires bool"),
                    span: None,
                });
            }
            let short_circuits = matches!(
                (operator.as_str(), unlocated(left)),
                ("&&", Expr::Bool(false)) | ("||", Expr::Bool(true))
            );
            let mut right_errors = vec![];
            let right_type = expr(right, names, signatures, layouts, &mut right_errors);
            if right_type != Some(Type::Bool) {
                right_errors.push(Diagnostic {
                    message: format!("`{operator}` requires bool"),
                    span: None,
                });
            }
            if short_circuits {
                right_errors.retain(|error| error.message != "division by zero");
            }
            errors.append(&mut right_errors);
            Some(Type::Bool)
        }
        Expr::Name(name) => names
            .get(name)
            .map(|binding| binding.0.clone())
            .or_else(|| {
                signatures.get(name).map(|signature| {
                    Type::Function(
                        signature.parameters.clone(),
                        Box::new(signature.result.clone()),
                    )
                })
            })
            .or_else(|| constant_use(expression, name))
            .or_else(|| {
                errors.push(Diagnostic {
                    message: if name == "None" {
                        "nothing here says what type this `None` has: write it, as in `let title: Option<string> = None;`".into()
                    } else {
                        format!("unknown name `{name}`")
                    },
                    span: None,
                });
                None
            }),
        Expr::Call {
            name,
            method,
            type_arguments,
            arguments,
            span,
        } => {
            if let Some(ty) = check_task_call(expression, names, signatures, layouts, errors) {
                return ty;
            }
            let address = expression as *const Expr as usize;
            let variable = names::plain(name);
            let chosen;
            let name = if matches!(names.get(variable), Some((Type::Function(..), _))) {
                chosen = variable.to_owned();
                METHODS.with(|methods| methods.borrow_mut().insert(address, Some(chosen.clone())));
                &chosen
            } else if *method {
                let known = METHODS.with(|methods| methods.borrow().get(&address).cloned());
                let found = known.unwrap_or_else(|| {
                    // The receiver is checked again as an argument, which reports its errors.
                    let receiver = expr(&arguments[0], names, signatures, layouts, &mut Vec::new());
                    let found = method_of(name, receiver.as_ref(), signatures);
                    METHODS.with(|methods| methods.borrow_mut().insert(address, found.clone()));
                    if let (None, Some(receiver)) = (&found, receiver) {
                        errors.push(Diagnostic {
                            message: format!(
                                "no function `{}` for `{}`",
                                names::plain(name),
                                super::analyzer::display_type(&receiver)
                            ),
                            span: None,
                        });
                    }
                    found
                });
                let Some(found) = found else {
                    for argument in arguments {
                        expr(argument, names, signatures, layouts, errors);
                    }
                    return None;
                };
                chosen = found;
                &chosen
            } else {
                name
            };
            if !names.contains_key(name) {
                super::hints::call(*span, name, *method);
            }
            // Those of generic functions are gone by now.
            if !type_arguments.is_empty() && (Decoder::named(name).is_none() || signatures.contains_key(name)) {
                errors.push(Diagnostic {
                    message: format!("`{name}` takes no type arguments"),
                    span: None,
                });
            }
            if let Some((Type::Function(parameters, result), _)) = names.get(name) {
                if arguments.len() != parameters.len() {
                    errors.push(Diagnostic {
                        message: format!(
                            "function value `{name}` expects {} arguments",
                            parameters.len()
                        ),
                        span: None,
                    });
                }
                for (index, (argument, expected)) in arguments.iter().zip(parameters).enumerate() {
                    let actual = expect_type(argument, Some(expected), names, signatures, layouts, errors);
                    if actual.as_ref() != Some(expected) {
                        errors.push(Diagnostic {
                            message: format!(
                                "argument {} to function value `{name}` has type `{}`, but its function type expects `{}`",
                                index + 1,
                                display_optional_type(actual.as_ref()),
                                super::analyzer::display_type(expected),
                            ),
                            span: expression_span(argument),
                        });
                    }
                }
                return Some((**result).clone());
            }
            if let Some(target) = conversion(name).filter(|_| !signatures.contains_key(name)) {
                if arguments.len() != 1 {
                    errors.push(Diagnostic {
                        message: format!("{name} conversion expects one number"),
                        span: None,
                    });
                    return Some(target);
                }
                // A literal is the type it converts to, or it is an error here and not later.
                let argument_type = if target.is_integer() && flexible_integer(&arguments[0]) {
                    expect_type(&arguments[0], Some(&target), names, signatures, layouts, errors)
                } else {
                    expr(&arguments[0], names, signatures, layouts, errors)
                };
                let given = argument_type.as_ref();
                // A `char` is the number of its character, and only a whole number is one.
                let takes = match &target {
                    Type::Char => given.is_some_and(|ty| ty.is_integer() || *ty == Type::Char),
                    target if target.is_integer() => given.is_some_and(|ty| ty.is_number() || *ty == Type::Char),
                    _ => given.is_some_and(Type::is_number),
                };
                if !takes && given.is_some() {
                    let expects = match &target {
                        Type::Char => "a whole number",
                        target if target.is_integer() => "a number or a char",
                        _ => "a number",
                    };
                    errors.push(Diagnostic {
                        message: format!("{name} conversion expects {expects}"),
                        span: None,
                    });
                }
                return Some(target);
            }
            if matches!(name.as_str(), "map" | "filter" | "find" | "contains") {
                if let Some(signature) = signatures.get(name) {
                    if arguments.len() != signature.parameters.len() {
                        errors.push(Diagnostic {
                            message: format!(
                                "function `{name}` expects {} arguments",
                                signature.parameters.len()
                            ),
                            span: None,
                        });
                    }
                    for (index, (argument, expected)) in
                        arguments.iter().zip(&signature.parameters).enumerate()
                    {
                        let actual = expect_type(argument, Some(expected), names, signatures, layouts, errors);
                        if actual.as_ref() != Some(expected) {
                            errors.push(Diagnostic {
                                message: format!(
                                    "argument {} to `{}` has type `{}`, but the parameter expects `{}`",
                                    index + 1,
                                    name.split("__generic__").next().unwrap_or(name),
                                    display_optional_type(actual.as_ref()),
                                    super::analyzer::display_type(expected),
                                ),
                                span: expression_span(argument),
                            });
                        }
                    }
                    for argument in arguments.iter().skip(signature.parameters.len()) {
                        expr(argument, names, signatures, layouts, errors);
                    }
                    return Some(signature.result.clone());
                }
            }
            if name == "echo" {
                if arguments.len() != 1
                    || expr(&arguments[0], names, signatures, layouts, errors) != Some(Type::String)
                {
                    errors.push(Diagnostic {
                        message: "echo expects one string".into(),
                        span: None,
                    });
                }
                return Some(Type::I32);
            }
            if matches!(name.as_str(), "serialize" | "json_encode") && !signatures.contains_key(name) {
                if arguments.len() != 1 {
                    errors.push(Diagnostic {
                        message: format!("{name} takes one value"),
                        span: None,
                    });
                    return Some(Type::String);
                }
                if let Some(ty) = expr(&arguments[0], names, signatures, layouts, errors) {
                    match json_encodable(&ty, layouts, &mut Vec::new()) {
                        Ok(()) => JSON_ENCODE_CALLS.with(|calls| {
                            calls
                                .borrow_mut()
                                .insert(expression as *const Expr as usize, ty)
                        }),
                        Err(reason) => {
                            errors.push(Diagnostic {
                                message: format!(
                                    "cannot encode `{}` as JSON: {reason}",
                                    super::analyzer::display_type(&ty)
                                ),
                                span: expression_span(&arguments[0]),
                            });
                            None
                        }
                    };
                }
                return Some(Type::String);
            }
            if let Some(decoder) = Decoder::named(name).filter(|_| !signatures.contains_key(name)) {
                let ty = match type_arguments.as_slice() {
                    [ty] => Some(ty),
                    _ => None,
                };
                return decode_call(expression, decoder, name, ty, arguments, names, signatures, layouts, errors);
            }
            // A program function called range takes precedence, as it does
            // in codegen.
            if name == "range" && !signatures.contains_key(name) {
                if arguments.len() != 2 {
                    errors.push(Diagnostic {
                        message: "range expects a start and an end".into(),
                        span: None,
                    });
                    return Some(Type::List(Box::new(Type::I32)));
                }
                let (start, end) =
                    operand_types(&arguments[0], &arguments[1], names, signatures, layouts, errors);
                return match (start, end) {
                    (Some(Type::I32), Some(Type::I32)) => Some(Type::List(Box::new(Type::I32))),
                    (Some(Type::I64), Some(Type::I64)) => Some(Type::List(Box::new(Type::I64))),
                    _ => {
                        errors.push(Diagnostic {
                            message: "range expects two integers of the same type, i32 or i64".into(),
                            span: None,
                        });
                        None
                    }
                };
            }
            if name == "len" {
                if arguments.len() != 1 {
                    errors.push(Diagnostic {
                        message: "len expects one argument".into(),
                        span: None,
                    });
                    return Some(Type::I32);
                }
                let argument_type = expr(&arguments[0], names, signatures, layouts, errors);
                if !matches!(
                    argument_type,
                    Some(Type::String | Type::Bytes | Type::List(_) | Type::Map(_, _))
                ) {
                    errors.push(Diagnostic {
                        message: "len expects string, bytes, list, or map".into(),
                        span: None,
                    });
                }
                return Some(Type::I32);
            }
            if name == "flat_map" {
                if arguments.len() != 2 {
                    errors.push(Diagnostic {
                        message: "flat_map expects a list and a callback that returns a list".into(),
                        span: None,
                    });
                    return None;
                }
                let list_type = expr(&arguments[0], names, signatures, layouts, errors);
                let callback_type = expr(&arguments[1], names, signatures, layouts, errors);
                return match (list_type, callback_type) {
                    (Some(Type::List(element)), Some(Type::Function(parameters, result)))
                        if parameters.len() == 1 && parameters[0] == *element && matches!(&*result, Type::List(_)) =>
                    {
                        remember_list_call(expression, "flat_map", &element, &result);
                        Some(*result)
                    }
                    (Some(Type::List(element)), Some(Type::Function(_, _))) => {
                        errors.push(Diagnostic {
                            message: format!(
                                "flat_map callback must take `{}` and return a list",
                                super::analyzer::display_type(&element)
                            ),
                            span: expression_span(&arguments[1]),
                        });
                        None
                    }
                    _ => {
                        errors.push(Diagnostic {
                            message: "flat_map expects a list and a callback that returns a list".into(),
                            span: None,
                        });
                        None
                    }
                };
            }
            if name == "map" {
                if arguments.len() != 2 {
                    errors.push(Diagnostic {
                        message: "map expects a list and a callback".into(),
                        span: None,
                    });
                    return None;
                }
                let list_type = expr(&arguments[0], names, signatures, layouts, errors);
                let callback_type = expr(&arguments[1], names, signatures, layouts, errors);
                if matches!(&list_type, Some(Type::Bytes)) {
                    if let Some(Type::Function(parameters, result)) = callback_type {
                        if parameters != vec![Type::I32] || *result != Type::I32 {
                            errors.push(Diagnostic {
                                message: "map on bytes expects an i32 -> i32 callback".into(),
                                span: None,
                            });
                        }
                        return Some(Type::Bytes);
                    }
                    errors.push(Diagnostic {
                        message: "map on bytes expects an i32 -> i32 callback".into(),
                        span: None,
                    });
                    return Some(Type::Bytes);
                }
                if let (Some(Type::List(element)), Some(Type::Function(parameters, result))) =
                    (list_type, callback_type)
                {
                    if parameters.len() != 1 || parameters[0] != *element {
                        errors.push(Diagnostic {
                            message: "map callback must accept the list element type".into(),
                            span: None,
                        });
                    }
                    if !callback_collection_supported(&element, layouts)
                        || !(matches!(&*result, Type::I32 | Type::I64 | Type::String | Type::Task(_))
                            || (matches!(&*result, Type::Named(_))
                                && map_collection_supported(&result, layouts)))
                    {
                        remember_list_call(expression, "map", &element, &result);
                    }
                    return Some(Type::List(result));
                }
                errors.push(Diagnostic {
                    message: "map expects a typed list and callback".into(),
                    span: None,
                });
                return None;
            }
            if name == "filter" {
                if arguments.len() != 2 {
                    errors.push(Diagnostic {
                        message: "filter expects a list and a predicate".into(),
                        span: None,
                    });
                    return None;
                }
                let list_type = expr(&arguments[0], names, signatures, layouts, errors);
                let callback_type = expr(&arguments[1], names, signatures, layouts, errors);
                if matches!(&list_type, Some(Type::Bytes)) {
                    if let Some(Type::Function(parameters, result)) = callback_type {
                        if parameters != vec![Type::I32] || *result != Type::Bool {
                            errors.push(Diagnostic {
                                message: "filter on bytes expects an i32 -> bool predicate".into(),
                                span: None,
                            });
                        }
                        return Some(Type::Bytes);
                    }
                    errors.push(Diagnostic {
                        message: "filter on bytes expects an i32 -> bool predicate".into(),
                        span: None,
                    });
                    return Some(Type::Bytes);
                }
                if let (Some(Type::List(element)), Some(Type::Function(parameters, result))) =
                    (list_type, callback_type)
                {
                    if parameters != vec![*element.clone()] || *result != Type::Bool {
                        errors.push(Diagnostic {
                            message: format!(
                                "filter callback must take `{}` and return `bool`",
                                super::analyzer::display_type(&element)
                            ),
                            span: expression_span(&arguments[1]),
                        });
                    } else if !callback_collection_supported(&element, layouts) {
                        remember_list_call(expression, "filter", &element, &result);
                    }
                    return Some(Type::List(element));
                }
                errors.push(Diagnostic {
                    message: "filter expects a typed list and predicate".into(),
                    span: None,
                });
                return None;
            }
            if name == "find" {
                if arguments.len() != 2 {
                    errors.push(Diagnostic {
                        message: "find expects a list and a predicate".into(),
                        span: None,
                    });
                    return None;
                }
                let list_type = expr(&arguments[0], names, signatures, layouts, errors);
                let callback_type = expr(&arguments[1], names, signatures, layouts, errors);
                if matches!(&list_type, Some(Type::Bytes)) {
                    if let Some(Type::Function(parameters, result)) = callback_type {
                        if parameters != vec![Type::I32] || *result != Type::Bool {
                            errors.push(Diagnostic {
                                message: "find on bytes expects an i32 -> bool predicate".into(),
                                span: None,
                            });
                        }
                        return Some(Type::I32);
                    }
                    errors.push(Diagnostic {
                        message: "find on bytes expects an i32 -> bool predicate".into(),
                        span: None,
                    });
                    return Some(Type::I32);
                }
                if let (Some(Type::List(element)), Some(Type::Function(parameters, result))) =
                    (list_type, callback_type)
                {
                    if parameters != vec![*element.clone()] || *result != Type::Bool {
                        errors.push(Diagnostic {
                            message: format!(
                                "find callback must take `{}` and return `bool`",
                                super::analyzer::display_type(&element)
                            ),
                            span: expression_span(&arguments[1]),
                        });
                    } else if !callback_collection_supported(&element, layouts) {
                        remember_list_call(expression, "find", &element, &result);
                    }
                    return Some(Type::I32);
                }
                errors.push(Diagnostic {
                    message: "find expects a typed list and predicate".into(),
                    span: None,
                });
                return None;
            }
            if name == "reduce" {
                if arguments.len() != 3 {
                    errors.push(Diagnostic {
                        message: "reduce expects a list, initial value, and callback".into(),
                        span: None,
                    });
                    return None;
                }
                let list_type = expr(&arguments[0], names, signatures, layouts, errors);
                let callback_type = expr(&arguments[2], names, signatures, layouts, errors);
                // A plain number to start with is of the type that the callback goes on with.
                let wanted = match &callback_type {
                    Some(Type::Function(parameters, _)) => parameters.first().cloned(),
                    _ => None,
                };
                let initial_type = expect_type(&arguments[1], wanted.as_ref(), names, signatures, layouts, errors);
                if let (
                    Some(Type::List(element)),
                    Some(initial),
                    Some(Type::Function(parameters, result)),
                ) = (list_type, initial_type, callback_type)
                {
                    if parameters != vec![initial.clone(), (*element).clone()] || *result != initial {
                        let (initial, element) =
                            (super::analyzer::display_type(&initial), super::analyzer::display_type(&element));
                        errors.push(Diagnostic {
                            message: format!(
                                "reduce callback must take what it has so far and an element, and return the same as it took: `fn({initial}, {element}) -> {initial}`"
                            ),
                            span: expression_span(&arguments[2]),
                        });
                    } else if !matches!(initial, Type::Bool | Type::I32 | Type::I64) || *element != initial {
                        // Only these have a loop of their own in the runtime.
                        remember_list_call(expression, "reduce", &element, &initial);
                    }
                    return Some(initial);
                }
                errors.push(Diagnostic {
                    message: "reduce expects a typed list, accumulator, and callback".into(),
                    span: None,
                });
                return None;
            }
            // A program function of the same name, such as std::fs append,
            // takes precedence over the intrinsic, as it does in codegen.
            if name == "append" && !signatures.contains_key(name) {
                if arguments.len() != 2 {
                    errors.push(Diagnostic {
                        message: "append expects a list and one value".into(),
                        span: None,
                    });
                    return None;
                }
                let list_type = expr(&arguments[0], names, signatures, layouts, errors);
                let element_type = match &list_type {
                    Some(Type::List(element)) => Some(&**element),
                    _ => None,
                };
                let value_type =
                    expect_type(&arguments[1], element_type, names, signatures, layouts, errors);
                match list_type {
                    Some(Type::List(element)) if Some(*element.clone()) == value_type => {
                        Some(Type::List(element))
                    }
                    Some(Type::List(_)) => {
                        errors.push(Diagnostic {
                            message: "append value type mismatch".into(),
                            span: None,
                        });
                        None
                    }
                    _ => {
                        errors.push(Diagnostic {
                            message: "append expects a list".into(),
                            span: None,
                        });
                        None
                    }
                }
            } else {
                if name == "remove" && !signatures.contains_key(name) {
                    if arguments.len() != 2 {
                        errors.push(Diagnostic {
                            message: "remove expects a map and a string key".into(),
                            span: None,
                        });
                        return Some(Type::I32);
                    }
                    let map_type = expr(&arguments[0], names, signatures, layouts, errors);
                    let key_type = expr(&arguments[1], names, signatures, layouts, errors);
                    if !matches!(map_type, Some(Type::Map(_, _))) {
                        errors.push(Diagnostic {
                            message: "remove expects a map".into(),
                            span: None,
                        });
                    }
                    if key_type != Some(Type::String) {
                        errors.push(Diagnostic {
                            message: "remove key must be string".into(),
                            span: None,
                        });
                    }
                    return Some(Type::I32);
                }
                if name == "contains" {
                    if arguments.len() != 2 {
                        errors.push(Diagnostic {
                            message: "contains expects a map and a string key".into(),
                            span: None,
                        });
                        return Some(Type::Bool);
                    }
                    let map_type = expr(&arguments[0], names, signatures, layouts, errors);
                    // A plain number that is looked for is of the type of the elements.
                    let wanted = match &map_type {
                        Some(Type::List(element)) => Some((**element).clone()),
                        _ => None,
                    };
                    let key_type = expect_type(&arguments[1], wanted.as_ref(), names, signatures, layouts, errors);
                    if let Some(Type::List(element)) = map_type.clone() {
                        if key_type != Some(*element.clone()) {
                            errors.push(Diagnostic {
                                message: "contains value must match the list element type".into(),
                                span: None,
                            });
                        }
                        if !scalar_collection_supported(&element, layouts)
                            && !map_collection_supported(&element, layouts)
                            && *element != Type::String
                            && *element != Type::Char
                            && !element.is_integer()
                        {
                            errors.push(Diagnostic { message: "contains supports scalar lists and struct or enum elements with at most eight managed lanes".into(), span: None });
                        }
                        return Some(Type::Bool);
                    }
                    if matches!(&map_type, Some(Type::Bytes)) {
                        if key_type != Some(Type::I32) {
                            errors.push(Diagnostic {
                                message: "contains on bytes expects an i32 value".into(),
                                span: None,
                            });
                        }
                        return Some(Type::Bool);
                    }
                    if !matches!(map_type, Some(Type::Map(_, _) | Type::String)) {
                        errors.push(Diagnostic {
                            message: "contains expects a map".into(),
                            span: None,
                        });
                    }
                    if key_type != Some(Type::String) {
                        errors.push(Diagnostic {
                            message: "contains key must be string".into(),
                            span: None,
                        });
                    }
                    return Some(Type::Bool);
                }
                let Some(signature) = signatures.get(name) else {
                    if let Some(ty) = inferred_some(expression, names, signatures, layouts, errors) {
                        return ty;
                    }
                    errors.push(Diagnostic {
                        message: format!("unknown function `{name}`"),
                        span: None,
                    });
                    for argument in arguments {
                        expr(argument, names, signatures, layouts, errors);
                    }
                    return None;
                };
                if arguments.len() != signature.parameters.len() {
                    errors.push(Diagnostic {
                        message: format!(
                            "function `{name}` expects {} arguments",
                            signature.parameters.len()
                        ),
                        span: None,
                    });
                }
                let argument_types: Vec<_> = arguments
                    .iter()
                    .enumerate()
                    .map(|(index, argument)| {
                        expect_type(
                            argument,
                            signature.parameters.get(index),
                            names,
                            signatures,
                            layouts,
                            errors,
                        )
                    })
                    .collect();
                for (index, (argument_type, parameter_type)) in
                    argument_types.iter().zip(&signature.parameters).enumerate()
                {
                    if *argument_type != Some(parameter_type.clone()) {
                        errors.push(Diagnostic {
                            message: format!(
                                "argument {} to `{}` has type `{}`, but the parameter expects `{}`",
                                index + 1,
                                name.split("__generic__").next().unwrap_or(name),
                                display_optional_type(argument_type.as_ref()),
                                super::analyzer::display_type(parameter_type),
                            ),
                            span: arguments.get(index).and_then(expression_span),
                        });
                    }
                }
                Some(signature.result.clone())
            }
        }
        Expr::StructLiteral { name, fields } => {
            let Some(layout) = layouts.get(name) else {
                errors.push(Diagnostic {
                    message: format!("unknown struct `{name}`"),
                    span: None,
                });
                for (_, value) in fields {
                    expr(value, names, signatures, layouts, errors);
                }
                return None;
            };
            let mut given = HashMap::new();
            for (field, _) in fields {
                if given.insert(field, ()).is_some() {
                    errors.push(Diagnostic {
                        message: format!("duplicate field `{field}`"),
                        span: None,
                    });
                }
            }
            let field_types: Vec<_> = fields
                .iter()
                .map(|(field, value)| {
                    let expected = layout
                        .fields
                        .iter()
                        .find(|(name, _)| name == field)
                        .map(|(_, ty)| ty);
                    field_value_type(value, expected, names, signatures, layouts, errors)
                })
                .collect();
            for (field, ty) in &layout.fields {
                match fields.iter().position(|(given, _)| given == field) {
                    Some(index) if field_types[index] == Some(ty.clone()) => {}
                    Some(index) => errors.push(Diagnostic {
                        message: format!(
                            "field `{field}` of `{name}` expects `{}`, found `{}`",
                            super::analyzer::display_type(ty),
                            display_optional_type(field_types[index].as_ref()),
                        ),
                        span: expression_span(&fields[index].1),
                    }),
                    None => errors.push(Diagnostic {
                        message: format!("missing field `{field}`: it has no default"),
                        span: None,
                    }),
                }
            }
            for (field, value) in fields {
                if !layout.fields.iter().any(|(known, _)| known == field) {
                    errors.push(Diagnostic {
                        message: unknown_field(field, name, layout),
                        span: expression_span(value),
                    });
                }
            }
            Some(Type::Named(name.clone()))
        }
        Expr::Field { base, name } => match expr(base, names, signatures, layouts, errors) {
            Some(Type::Named(structure)) => layouts
                .get(&structure)
                .and_then(|layout| {
                    layout
                        .fields
                        .iter()
                        .find(|(field, _)| field == name)
                        .map(|(_, ty)| ty.clone())
                })
                .or_else(|| {
                    errors.push(Diagnostic {
                        message: layouts.get(&structure).map_or_else(
                            || format!("unknown field `{name}`"),
                            |layout| unknown_field(name, &structure, layout),
                        ),
                        span: None,
                    });
                    None
                }),
            Some(ty @ Type::Task(_)) => {
                errors.push(Diagnostic {
                    message: format!(
                        "a `{}` has no field `{name}`: `await` its result first",
                        super::analyzer::display_type(&ty)
                    ),
                    span: None,
                });
                None
            }
            _ => {
                errors.push(Diagnostic {
                    message: "field access requires a struct".into(),
                    span: None,
                });
                None
            }
        },
        Expr::Index { base, index, .. } => match (
            expr(base, names, signatures, layouts, errors),
            expr(index, names, signatures, layouts, errors),
        ) {
            (Some(Type::List(element)), Some(Type::I32)) => Some(*element),
            (Some(Type::Map(key, value)), Some(index)) if *key == index => Some(*value),
            (Some(Type::Tuple(elements)), Some(Type::I32)) => {
                TUPLE_INDEXES.with(|indexes| {
                    indexes.borrow_mut().insert(expression as *const Expr as usize)
                });
                let Expr::Int(index, ..) = unlocated(index) else {
                    errors.push(Diagnostic {
                        message: "tuple index must be a constant integer".into(),
                        span: None,
                    });
                    return None;
                };
                if *index < 0 {
                    return None;
                }
                elements.get(*index as usize).cloned().or_else(|| {
                    errors.push(Diagnostic {
                        message: "tuple index out of bounds".into(),
                        span: None,
                    });
                    None
                })
            }
            (Some(Type::Bytes), Some(Type::I32)) => Some(Type::I32),
            (Some(Type::List(_)), _) | (Some(Type::Bytes), _) => {
                errors.push(Diagnostic {
                    message: "collection index must be i32".into(),
                    span: None,
                });
                None
            }
            (Some(Type::Map(_, _)), _) => {
                errors.push(Diagnostic {
                    message: "map key type mismatch".into(),
                    span: None,
                });
                None
            }
            _ => {
                errors.push(Diagnostic {
                    message: "indexing requires a collection".into(),
                    span: None,
                });
                None
            }
        },
        Expr::Compare(left, operator, right) => {
            let (left, right) = operand_types(left, right, names, signatures, layouts, errors);
            if left != right {
                errors.push(Diagnostic {
                    message: format!("comparison operands must have same type{}", mixed_numbers(&left, &right)),
                    span: None,
                });
            } else if let Some((function, _)) =
                left.as_ref().and_then(|ty| operator_function(ty, operator, signatures))
            {
                remember_type_call(expression, function);
            } else if let Some(ty @ Type::Task(_)) = &left {
                errors.push(Diagnostic {
                    message: format!(
                        "a `{}` can't be compared: `await` its result first",
                        super::analyzer::display_type(ty)
                    ),
                    span: None,
                });
            } else if !matches!(operator.as_str(), "==" | "!=")
                && !left.as_ref().is_some_and(|ty| ty.is_number() || *ty == Type::Char)
            {
                errors.push(Diagnostic {
                    message: "ordering comparisons require integer operands".into(),
                    span: None,
                });
            }
            Some(Type::Bool)
        }
        Expr::Binary(left, operator, right, operator_span) => {
            let (left_type, right_type) =
                operand_types(left, right, names, signatures, layouts, errors);
            if *operator == '+' && left_type == Some(Type::String) && right_type == Some(Type::String) {
                return Some(Type::String);
            }
            if left_type == right_type
                && let Some((function, result)) =
                    left_type.as_ref().and_then(|ty| operator_function(ty, &operator.to_string(), signatures))
            {
                remember_type_call(expression, function);
                return Some(result);
            }
            if *operator == '+'
                && let Some(joined @ (Type::List(_) | Type::Bytes)) = &left_type
                && left_type == right_type
            {
                LIST_CONCATS.with(|concats| {
                    concats
                        .borrow_mut()
                        .insert(expression as *const Expr as usize, joined.clone())
                });
                return left_type;
            }
            if left_type != right_type {
                errors.push(Diagnostic {
                    message: format!("numeric operands must have same type{}", mixed_numbers(&left_type, &right_type)),
                    span: Some(*operator_span),
                });
            } else if !left_type.as_ref().is_some_and(Type::is_number) {
                errors.push(Diagnostic {
                    message: "arithmetic operands require integers".into(),
                    span: Some(*operator_span),
                });
            } else if *operator == '/' && matches!(unlocated(right), Expr::Int(0, ty, _) if ty.is_integer()) {
                errors.push(Diagnostic {
                    message: "division by zero".into(),
                    span: Some(*operator_span),
                });
            } else if constant_arithmetic_overflows(left, *operator, right, left_type.as_ref()) {
                errors.push(Diagnostic {
                    message: "integer overflow".into(),
                    span: Some(*operator_span),
                });
            }
            left_type
        }
    }
}

thread_local! {
    /// Unsuffixed number literals that the checker gave another type than the parser did,
    /// because their place needs it, by node address. check_with_stats writes the type
    /// into exactly these nodes once checking succeeds, so codegen emits each literal at
    /// the type it was checked as.
    static TYPED_LITERALS: std::cell::RefCell<HashMap<usize, Type>> =
        std::cell::RefCell::new(HashMap::new());
}

/// An expression built only from unsuffixed integer literals, such as `5`,
/// `-1` or `2 * 3`. Its integer type can come from where it is used.
fn flexible_integer(expression: &Expr) -> bool {
    match unlocated(expression) {
        Expr::Int(_, ty, false) => ty.is_integer(),
        Expr::Neg(inner) => flexible_integer(inner),
        Expr::Binary(left, _, right, _) => flexible_integer(left) && flexible_integer(right),
        _ => false,
    }
}

/// The same for numbers written with a `.` and no suffix, such as `0.5` or `-1.0 * 2.0`.
fn flexible_float(expression: &Expr) -> bool {
    match unlocated(expression) {
        Expr::Float(_, _, false) => true,
        Expr::Neg(inner) => flexible_float(inner),
        Expr::Binary(left, _, right, _) => flexible_float(left) && flexible_float(right),
        _ => false,
    }
}

/// Whether the literals of `expression` take the type `expected` from their place.
fn takes_type(expression: &Expr, expected: &Type) -> bool {
    expected.is_integer() && flexible_integer(expression) || expected.is_float() && flexible_float(expression)
}

/// The integer type that the unsuffixed literals of `expression` have when nothing around
/// them asks for one: an `i32`, or the first larger type that holds them all.
fn natural_integer(expression: &Expr) -> Type {
    match unlocated(expression) {
        Expr::Int(_, ty, _) => ty.clone(),
        Expr::Neg(inner) => natural_integer(inner),
        Expr::Binary(left, _, right, _) => larger_integer(natural_integer(left), natural_integer(right)),
        _ => Type::I32,
    }
}

/// The one of two types of plain literals that holds the values of the other.
fn larger_integer(left: Type, right: Type) -> Type {
    const BY_SIZE: [Type; 4] = [Type::I32, Type::I64, Type::I128, Type::U128];
    let size = |ty: &Type| BY_SIZE.iter().position(|other| other == ty).unwrap_or(0);
    if size(&left) >= size(&right) { left } else { right }
}

/// Gives the literals of `expression` the type `ty`. One that the type can't hold is an
/// error here, where it is written, and not when the program runs.
fn type_literals(expression: &Expr, ty: &Type, errors: &mut Vec<Diagnostic>) {
    match unlocated(expression) {
        literal @ Expr::Int(value, written, _) => {
            if !literal_fits(*value, written, ty) {
                let shown = if *written == Type::U128 { (*value as u128).to_string() } else { value.to_string() };
                errors.push(Diagnostic {
                    message: format!(
                        "`{shown}` does not fit in `{}`, which holds {}",
                        super::analyzer::display_type(ty),
                        range_of(ty)
                    ),
                    span: expression_span(expression),
                });
            }
            TYPED_LITERALS.with(|typed| typed.borrow_mut().insert(literal as *const Expr as usize, ty.clone()));
        }
        literal @ Expr::Float(value, _, _) => {
            if *ty == Type::F32 && value.is_finite() && !(*value as f32).is_finite() {
                errors.push(Diagnostic {
                    message: format!("`{value}` does not fit in `f32`"),
                    span: expression_span(expression),
                });
            }
            TYPED_LITERALS.with(|typed| typed.borrow_mut().insert(literal as *const Expr as usize, ty.clone()));
        }
        Expr::Neg(inner) => {
            let before = errors.len();
            type_literals(inner, ty, errors);
            if errors.len() == before && constant_negation_overflows(inner, Some(ty)) {
                errors.push(Diagnostic { message: "integer overflow".into(), span: expression_span(expression) });
            }
        }
        Expr::Binary(left, operator, right, span) => {
            let before = errors.len();
            type_literals(left, ty, errors);
            type_literals(right, ty, errors);
            if errors.len() != before {
                return;
            }
            let by_zero = *operator == '/' && matches!(unlocated(right), Expr::Int(0, ..)) && ty.is_integer();
            if by_zero {
                errors.push(Diagnostic { message: "division by zero".into(), span: Some(*span) });
            } else if constant_arithmetic_overflows(left, *operator, right, Some(ty)) {
                errors.push(Diagnostic { message: "integer overflow".into(), span: Some(*span) });
            }
        }
        _ => {}
    }
}

/// The types of the elements of a list, or of the values of a map. The plain numbers among
/// them are of the type of the first one that says its own, so `[1u8, 2, 3]` is a `list<u8>`.
fn part_types(
    parts: &[&Expr],
    names: &HashMap<String, (Type, bool)>,
    signatures: &HashMap<String, FunctionSignature>,
    layouts: &HashMap<String, StructLayout>,
    errors: &mut Vec<Diagnostic>,
) -> Vec<Option<Type>> {
    let plain = |part: &Expr| flexible_integer(part) || flexible_float(part);
    let leading = parts.iter().position(|part| !plain(part));
    let said = leading.and_then(|index| expr(parts[index], names, signatures, layouts, errors));
    let mut types: Vec<Option<Type>> = Vec::with_capacity(parts.len());
    for (index, part) in parts.iter().enumerate() {
        types.push(if Some(index) == leading {
            said.clone()
        } else if plain(part) && said.is_some() {
            expect_type(part, said.as_ref(), names, signatures, layouts, errors)
        } else if plain(part) && index > 0 {
            // All of them are plain, and so of the type of the first.
            let first = types[0].clone();
            expect_type(part, first.as_ref(), names, signatures, layouts, errors)
        } else {
            expr(part, names, signatures, layouts, errors)
        });
    }
    types
}

/// What to say after "must have same type" about two numbers of different types, which
/// never mix: `: this has a `u8` and an `i32`, so convert one, as in `i32(value)``.
fn mixed_numbers(left: &Option<Type>, right: &Option<Type>) -> String {
    let scalar = |ty: &Type| ty.is_number() || *ty == Type::Char;
    match (left, right) {
        (Some(left), Some(right)) if scalar(left) && scalar(right) => {
            let (left, right) = (super::analyzer::display_type(left), super::analyzer::display_type(right));
            format!(": one is `{left}` and the other `{right}`, so convert one of them, as in `{right}(value)`")
        }
        _ => String::new(),
    }
}

/// The values of an integer type, for a message: `0 to 255`.
fn range_of(ty: &Type) -> String {
    match ty.limits() {
        Some((least, most)) => format!("{least} to {most}"),
        None => "no whole numbers".into(),
    }
}

/// Type an expression whose context requires `expected`. An unsuffixed
/// integer literal, or arithmetic on only such literals, takes an expected
/// `i64`, so `i < 10` and `let n: i64 = 1` need no suffix. Anything else is
/// typed as usual and the caller compares. Two typed integer values of
/// different types still never mix.
fn expect_type(
    expression: &Expr,
    expected: Option<&Type>,
    names: &HashMap<String, (Type, bool)>,
    signatures: &HashMap<String, FunctionSignature>,
    layouts: &HashMap<String, StructLayout>,
    errors: &mut Vec<Diagnostic>,
) -> Option<Type> {
    if let Expr::Conditional { condition, then, otherwise } = unlocated(expression) {
        return conditional_type(condition, then, otherwise, expected, names, signatures, layouts, errors);
    }
    if let Expr::Match { subject, arms } = unlocated(expression) {
        let first_diagnostic = errors.len();
        let ty = match_type(subject, arms, expected, names, signatures, layouts, errors);
        for diagnostic in &mut errors[first_diagnostic..] {
            diagnostic.span = diagnostic.span.or(expression_span(expression));
        }
        return ty;
    }
    if let Some(expected) = expected.filter(|expected| takes_type(expression, expected)) {
        type_literals(expression, expected, errors);
        return Some(expected.clone());
    }
    if let node @ Expr::Call { name, type_arguments, arguments, .. } = unlocated(expression)
        && type_arguments.is_empty()
        && expected.is_some()
        && let Some(decoder) = Decoder::named(names::plain(name))
        && !names.contains_key(name)
        && !signatures.contains_key(name)
    {
        let name = names::plain(name);
        return decode_call(node, decoder, name, expected, arguments, names, signatures, layouts, errors);
    }
    if let Some(ty) = contextual_variant(expression, expected, names, signatures, layouts, errors) {
        return Some(ty);
    }
    if let Some(ty) = contextual_struct(expression, expected, names, signatures, layouts, errors) {
        return Some(ty);
    }
    // The parts of a literal take the types its context expects, so a typed
    // list can hold `Some(1)`, `("H", Left)` or `{ app: "Finder" }`.
    match (expected, unlocated(expression)) {
        (Some(Type::Tuple(types)), Expr::Tuple(items)) if types.len() == items.len() => {
            for (item, ty) in items.iter().zip(types) {
                expect_part(item, ty, "tuple element", names, signatures, layouts, errors);
            }
            expected.cloned()
        }
        (Some(Type::List(element)), Expr::List(items, _)) if !items.is_empty() => {
            for item in items {
                expect_part(item, element, "list element", names, signatures, layouts, errors);
            }
            expected.cloned()
        }
        (Some(wanted @ Type::List(_)), literal @ Expr::List(..))
        | (Some(wanted @ Type::Map(..)), literal @ Expr::Map(..))
            if is_empty_literal(literal) =>
        {
            EMPTY_LITERALS.with(|literals| {
                literals.borrow_mut().insert(literal as *const Expr as usize, wanted.clone())
            });
            expected.cloned()
        }
        (Some(Type::Map(key, value)), Expr::Map(pairs, _)) => {
            refuse_bare_keys(pairs, errors);
            for (pair_key, pair_value) in pairs {
                if bare_key(pair_key).is_none() {
                    expect_part(pair_key, key, "map key", names, signatures, layouts, errors);
                }
                expect_part(pair_value, value, "map value", names, signatures, layouts, errors);
            }
            expected.cloned()
        }
        _ => {
            let ty = expr(expression, names, signatures, layouts, errors);
            if used_as_ordinary(unlocated(expression), ty.as_ref(), expected, names) {
                return expected.cloned();
            }
            ty
        }
    }
}

fn is_empty_literal(expression: &Expr) -> bool {
    match expression {
        Expr::List(items, _) => items.is_empty(),
        Expr::Map(pairs, _) => pairs.is_empty(),
        _ => false,
    }
}

/// The built-in functions that make a value of the type that is wanted.
#[derive(Clone, Copy)]
enum Decoder {
    Json,
    Fields,
}

impl Decoder {
    fn named(name: &str) -> Option<Self> {
        match name {
            "deserialize" | "json_decode" => Some(Self::Json),
            "fields_decode" => Some(Self::Fields),
            _ => None,
        }
    }
}

/// Checks `deserialize(text)` or `fields_decode(fields)`, which makes a `ty`.
#[allow(clippy::too_many_arguments)]
fn decode_call(
    expression: &Expr,
    decoder: Decoder,
    name: &str,
    ty: Option<&Type>,
    arguments: &[Expr],
    names: &HashMap<String, (Type, bool)>,
    signatures: &HashMap<String, FunctionSignature>,
    layouts: &HashMap<String, StructLayout>,
    errors: &mut Vec<Diagnostic>,
) -> Option<Type> {
    let span = arguments.first().and_then(expression_span).or(expression_span(expression));
    let Some(ty) = ty else {
        errors.push(Diagnostic {
            message: format!("{name} needs the type to make, as in `let user: User = {name}(...);`"),
            span,
        });
        return None;
    };
    let given = match arguments {
        [argument] => expr(argument, names, signatures, layouts, errors),
        _ => None,
    };
    let (takes, shown, calls, possible, source) = match decoder {
        Decoder::Json => {
            let possible = json_encodable(ty, layouts, &mut Vec::new());
            (Type::String, "string", &JSON_DECODE_CALLS, possible, "JSON")
        }
        Decoder::Fields => {
            let possible = fields_decodable(ty, layouts);
            (fields_type(), "`map<string, list<string>>`", &FIELDS_DECODE_CALLS, possible, "fields")
        }
    };
    if given != Some(takes) {
        errors.push(Diagnostic {
            message: format!("{name} takes one {shown}"),
            span,
        });
    }
    match possible {
        Ok(()) => calls.with(|calls| {
            calls.borrow_mut().insert(expression as *const Expr as usize, ty.clone());
        }),
        Err(reason) => errors.push(Diagnostic {
            message: format!(
                "cannot make `{}` from {source}: {reason}",
                super::analyzer::display_type(ty)
            ),
            span,
        }),
    }
    Some(ty.clone())
}

/// Whether an `async` function stands where an ordinary one is expected. Whoever calls it
/// there waits for its result.
fn used_as_ordinary(
    node: &Expr,
    ty: Option<&Type>,
    expected: Option<&Type>,
    names: &HashMap<String, (Type, bool)>,
) -> bool {
    let (Some(Type::Function(given, task)), Some(Type::Function(parameters, result))) = (ty, expected) else {
        return false;
    };
    if given != parameters || !matches!(&**task, Type::Task(given) if given == result) {
        return false;
    }
    let function = match node {
        Expr::Name(name) if !names.contains_key(name) => {
            let started = STARTED.with(|started| started.borrow().get(name).cloned());
            if started.is_none() {
                return false;
            }
            started
        }
        closure if is_async_closure(closure) => None,
        _ => return false,
    };
    let address = node as *const Expr as usize;
    ORDINARY.with(|functions| functions.borrow_mut().insert(address, function));
    true
}

/// Checks a call that has to do with tasks. `None` if it is another one.
fn check_task_call(
    expression: &Expr,
    names: &HashMap<String, (Type, bool)>,
    signatures: &HashMap<String, FunctionSignature>,
    layouts: &HashMap<String, StructLayout>,
    errors: &mut Vec<Diagnostic>,
) -> Option<Option<Type>> {
    let Expr::Call { name, type_arguments, arguments, .. } = expression else {
        return None;
    };
    match name.as_str() {
        NEW_TASK => return Some(Some(Type::Task(Box::new(type_arguments[0].clone())))),
        RUN_TASK | FINISH_TASK => {
            for argument in arguments {
                expr(argument, names, signatures, layouts, errors);
            }
            return Some(Some(Type::Null));
        }
        AWAIT => {}
        _ => return None,
    }
    let Some(ty) = expr(&arguments[0], names, signatures, layouts, errors) else {
        return Some(None);
    };
    let address = expression as *const Expr as usize;
    let argument = unlocated(&arguments[0]);
    let called = match argument {
        Expr::Call { name, method, .. } => {
            let address = argument as *const Expr as usize;
            let chosen = METHODS.with(|methods| methods.borrow().get(&address).cloned()).flatten();
            chosen.or_else(|| (!method).then(|| name.clone()))
        }
        _ => None,
    };
    let result = awaited(&ty);
    match (&result, &ty) {
        (Some(result), Type::Task(_)) => {
            let started = called
                .filter(|name| !names.contains_key(name))
                .and_then(|name| STARTED.with(|started| started.borrow().get(&name).cloned()));
            if let Some(started) = started {
                DIRECT_AWAITS.with(|awaits| awaits.borrow_mut().insert(address, started));
            }
            Some(Some(result.clone()))
        }
        (Some(result), _) => {
            if let Type::List(element) = result {
                AWAITED_LISTS.with(|lists| lists.borrow_mut().insert(address, (**element).clone()));
            }
            Some(Some(result.clone()))
        }
        (None, _) => {
            let found = super::analyzer::display_type(&ty);
            errors.push(Diagnostic {
                message: match called {
                    Some(name) => format!("nothing to `await`: `{name}` isn't an `async` function, and gives a `{found}`"),
                    None => format!("nothing to `await`: this is a `{found}`, not a task"),
                },
                span: expression_span(&arguments[0]),
            });
            Some(None)
        }
    }
}

/// The type of a `match`. Its arms take the type that is expected of it.
fn match_type(
    subject: &Expr,
    arms: &[MatchArm],
    expected: Option<&Type>,
    names: &HashMap<String, (Type, bool)>,
    signatures: &HashMap<String, FunctionSignature>,
    layouts: &HashMap<String, StructLayout>,
    errors: &mut Vec<Diagnostic>,
) -> Option<Type> {
    let subject_type = expr(subject, names, signatures, layouts, errors);
    if arms.iter().any(|arm| !arm.values.is_empty()) {
        return value_match_type(subject_type?, arms, expected, names, signatures, layouts, errors);
    }
    let Some(Type::Named(enum_name)) = subject_type else {
        errors.push(Diagnostic {
            message: "match subject must be an enum, or its cases plain values such as `1`, `'a'` or `\"on\"`".into(),
            span: None,
        });
        return None;
    };
    let Some(layout) = layouts.get(&enum_name) else {
        return None;
    };
    let Some(variants) = &layout.variants else {
        return None;
    };
    let mut seen = HashSet::new();
    let mut result: Option<Type> = None;
    // Arms that are only integer literals, or a `None`, are typed last, so they
    // can take the type the other arms agree on: `Close => 0` beside an i64 arm
    // is an i64.
    let mut literal_arms = Vec::new();
    for arm in arms {
        let mut arm_names = names.clone();
        if let Some(variant) = &arm.variant {
            if let Some(pattern_enum) = &arm.enum_name
                && pattern_enum != &enum_name
            {
                errors.push(Diagnostic {
                    message: format!(
                        "match arm names enum `{pattern_enum}`, but the matched value has type `{enum_name}`"
                    ),
                    span: None,
                });
                continue;
            }
            let Some((_, payload)) = variants.iter().find(|(name, _)| name == variant)
            else {
                errors.push(Diagnostic {
                    message: format!("enum `{enum_name}` has no variant `{variant}`"),
                    span: None,
                });
                continue;
            };
            seen.insert(variant.clone());
            if let Some(binding) = &arm.binding {
                if payload.len() != 1 {
                    errors.push(Diagnostic {
                        message: "variant binding requires exactly one payload".into(),
                        span: None,
                    });
                } else {
                    arm_names.insert(binding.clone(), (payload[0].clone(), false));
                }
            }
        }
        if needs_context(&arm.body, &arm_names, signatures) {
            literal_arms.push((arm, arm_names));
            continue;
        }
        let wanted = expected.or(result.as_ref());
        let arm_type = expect_type(&arm.body, wanted, &arm_names, signatures, layouts, errors);
        if let Some(previous) = &result {
            if Some(previous.clone()) != arm_type {
                errors.push(Diagnostic {
                    message: "match arms must have the same type".into(),
                    span: None,
                });
            }
        } else {
            result = arm_type;
        }
    }
    for (arm, arm_names) in literal_arms {
        let wanted = expected.or(result.as_ref());
        let arm_type = expect_type(&arm.body, wanted, &arm_names, signatures, layouts, errors);
        if let Some(previous) = &result {
            if Some(previous.clone()) != arm_type {
                errors.push(Diagnostic {
                    message: "match arms must have the same type".into(),
                    span: None,
                });
            }
        } else {
            result = arm_type;
        }
    }
    if !arms.iter().any(|arm| arm.variant.is_none())
        && variants.iter().any(|(name, _)| !seen.contains(name))
    {
        errors.push(Diagnostic {
            message: format!("match on `{enum_name}` is not exhaustive"),
            span: None,
        });
    }
    result
}

/// A `match` whose cases are plain values: `match letter { 'a' | 'e' => 1  _ => 0 }`. The
/// subject is a number, a char, a text or a bool, and every case is of its type.
fn value_match_type(
    subject: Type,
    arms: &[MatchArm],
    expected: Option<&Type>,
    names: &HashMap<String, (Type, bool)>,
    signatures: &HashMap<String, FunctionSignature>,
    layouts: &HashMap<String, StructLayout>,
    errors: &mut Vec<Diagnostic>,
) -> Option<Type> {
    let shown = super::analyzer::display_type(&subject);
    if !(subject.is_number() || matches!(subject, Type::Char | Type::String | Type::Bool)) {
        errors.push(Diagnostic {
            message: format!(
                "the cases of this match are plain values, but the value matched is `{shown}`: only a number, a char, a string or a bool is matched this way"
            ),
            span: None,
        });
        return None;
    }
    let mut seen = HashSet::new();
    for (index, arm) in arms.iter().enumerate() {
        if arm.variant.is_some() {
            errors.push(Diagnostic {
                message: format!("a case of a match on `{shown}` is a value of it, or `_`"),
                span: None,
            });
        }
        if arm.values.is_empty() && arm.variant.is_none() && index + 1 != arms.len() {
            errors.push(Diagnostic {
                message: "`_` is for every other value, so it is the last case of a match".into(),
                span: None,
            });
        }
        for value in &arm.values {
            let found = expect_type(value, Some(&subject), names, signatures, layouts, errors);
            if found.as_ref().is_some_and(|found| *found != subject) {
                errors.push(Diagnostic {
                    message: format!(
                        "a case is `{}`, but the value matched is `{shown}`",
                        display_optional_type(found.as_ref())
                    ),
                    span: expression_span(value),
                });
            }
            if !seen.insert(format!("{:?}", unlocated(value))) {
                errors.push(Diagnostic {
                    message: "this value is a case of the match twice".into(),
                    span: expression_span(value),
                });
            }
        }
    }
    // Only the two values of a bool can all be written.
    let both = subject == Type::Bool && seen.len() == 2;
    if !both && !arms.iter().any(|arm| arm.values.is_empty() && arm.variant.is_none()) {
        errors.push(Diagnostic {
            message: format!("match on `{shown}` is not exhaustive: add a `_` case for the other values"),
            span: None,
        });
    }
    let mut result: Option<Type> = None;
    // As in a match on an enum, the plain numbers among the results are typed last.
    let (plain, typed): (Vec<_>, Vec<_>) = arms.iter().partition(|arm| needs_context(&arm.body, names, signatures));
    for arm in typed.into_iter().chain(plain) {
        let wanted = expected.or(result.as_ref());
        let arm_type = expect_type(&arm.body, wanted, names, signatures, layouts, errors);
        if let Some(previous) = &result {
            if Some(previous.clone()) != arm_type {
                errors.push(Diagnostic {
                    message: "match arms must have the same type".into(),
                    span: None,
                });
            }
        } else {
            result = arm_type;
        }
    }
    result
}

/// Whether the values beside it decide the type of an expression: a number without a suffix,
/// or a bare `None`.
fn needs_context(
    expression: &Expr,
    names: &HashMap<String, (Type, bool)>,
    signatures: &HashMap<String, FunctionSignature>,
) -> bool {
    let is_none = matches!(unlocated(expression), Expr::Name(name)
        if name == "None" && !names.contains_key(name) && !signatures.contains_key(name));
    is_none || flexible_integer(expression)
}

/// `Option<ty>`, if there is such a type.
fn option_of(ty: &Type, layouts: &HashMap<String, StructLayout>) -> Option<Type> {
    let option = Type::Named(generics::applied("Option", std::slice::from_ref(ty)));
    (optional_payload(&option, layouts) == Some(ty)).then_some(option)
}

/// `Some(value)` where no type is expected is an `Option` of what the value is. `None` if
/// the expression is something else.
fn inferred_some(
    node: &Expr,
    names: &HashMap<String, (Type, bool)>,
    signatures: &HashMap<String, FunctionSignature>,
    layouts: &HashMap<String, StructLayout>,
    errors: &mut Vec<Diagnostic>,
) -> Option<Option<Type>> {
    let Expr::Call { name, arguments, .. } = node else {
        return None;
    };
    let [argument] = arguments.as_slice() else {
        return None;
    };
    let some = Type::Named(generics::applied("Option", &[Type::String]));
    if name != "Some" || optional_payload(&some, layouts).is_none() {
        return None;
    }
    let first_error = errors.len();
    let ty = expr(argument, names, signatures, layouts, errors);
    let option = ty.as_ref().and_then(|ty| option_of(ty, layouts));
    if option.is_none() {
        // What is wrong with the value itself says more.
        if errors.len() == first_error {
            errors.push(Diagnostic {
                message: format!("an `Option` can't hold a `{}`", display_optional_type(ty.as_ref())),
                span: None,
            });
        }
        return Some(None);
    }
    errors.truncate(first_error);
    Some(contextual_variant(node, option.as_ref(), names, signatures, layouts, errors))
}

/// The type of `condition ? then : otherwise`. Both values have one type, which
/// the place it is used in may give: `let key: Key = held ? A : B`. A value that
/// is only an integer literal takes the other value's type.
#[allow(clippy::too_many_arguments)]
fn conditional_type(
    condition: &Expr,
    then: &Expr,
    otherwise: &Expr,
    expected: Option<&Type>,
    names: &HashMap<String, (Type, bool)>,
    signatures: &HashMap<String, FunctionSignature>,
    layouts: &HashMap<String, StructLayout>,
    errors: &mut Vec<Diagnostic>,
) -> Option<Type> {
    let condition_type = expr(condition, names, signatures, layouts, errors);
    if condition_type.is_some() && condition_type != Some(Type::Bool) {
        errors.push(Diagnostic {
            message: format!(
                "the condition of `? :` must be `bool`, found `{}`",
                display_optional_type(condition_type.as_ref())
            ),
            span: expression_span(condition),
        });
    }
    let swapped = expected.is_none() && needs_context(then, names, signatures);
    let (first, second) = if swapped { (otherwise, then) } else { (then, otherwise) };
    let first_type = expect_type(first, expected, names, signatures, layouts, errors);
    let second_type = expect_type(
        second,
        expected.or(first_type.as_ref()),
        names,
        signatures,
        layouts,
        errors,
    );
    if let (Some(first_type), Some(second_type)) = (&first_type, &second_type)
        && first_type != second_type
    {
        let (then_type, otherwise_type) =
            if swapped { (second_type, first_type) } else { (first_type, second_type) };
        errors.push(Diagnostic {
            message: format!(
                "both values of `? :` must have the same type, found `{}` and `{}`",
                super::analyzer::display_type(then_type),
                super::analyzer::display_type(otherwise_type),
            ),
            span: expression_span(second),
        });
    }
    first_type
}

/// Type one part of a literal against the type its place requires.
fn expect_part(
    part: &Expr,
    expected: &Type,
    what: &str,
    names: &HashMap<String, (Type, bool)>,
    signatures: &HashMap<String, FunctionSignature>,
    layouts: &HashMap<String, StructLayout>,
    errors: &mut Vec<Diagnostic>,
) {
    let actual = expect_type(part, Some(expected), names, signatures, layouts, errors);
    if actual.is_some() && actual.as_ref() != Some(expected) {
        errors.push(Diagnostic {
            message: format!(
                "{what} has type `{}`, but `{}` is expected",
                display_optional_type(actual.as_ref()),
                super::analyzer::display_type(expected),
            ),
            span: expression_span(part),
        });
    }
}

thread_local! {
    /// `{ field: value }` literals the checker read as a struct because one
    /// was expected, by node address, with the struct's name.
    static ANONYMOUS_STRUCTS: std::cell::RefCell<HashMap<usize, String>> =
        std::cell::RefCell::new(HashMap::new());
    /// The fields of each struct that have a default, so an unnamed struct
    /// literal may leave them out.
    static DEFAULTED_FIELDS: std::cell::RefCell<HashMap<String, HashSet<String>>> =
        std::cell::RefCell::new(HashMap::new());
    /// Calls such as `flat_map` that become a loop in Xenith, by node address.
    static LIST_CALLS: std::cell::RefCell<HashMap<usize, ListCall>> =
        std::cell::RefCell::new(HashMap::new());
    /// `+` between two lists or two `bytes`, by node address, with their type.
    static LIST_CONCATS: std::cell::RefCell<HashMap<usize, Type>> =
        std::cell::RefCell::new(HashMap::new());
}

thread_local! {
    /// Checked constants: each one's type and typed value.
    static CONSTANTS: std::cell::RefCell<HashMap<String, (Type, Expr)>> =
        std::cell::RefCell::new(HashMap::new());
    /// `[]` and `{}` whose type comes from their context, by node address.
    static EMPTY_LITERALS: std::cell::RefCell<HashMap<usize, Type>> =
        std::cell::RefCell::new(HashMap::new());
    /// Uses of constants, by node address, with the constant's name.
    static CONSTANT_USES: std::cell::RefCell<HashMap<usize, String>> =
        std::cell::RefCell::new(HashMap::new());
    static TUPLE_INDEXES: std::cell::RefCell<HashSet<usize>> = std::cell::RefCell::new(HashSet::new());
    /// The functions that start another one as a task, with that one.
    static STARTED: std::cell::RefCell<HashMap<String, String>> =
        std::cell::RefCell::new(HashMap::new());
    /// `await load(1)` calls, by node address, with the function to call without a task.
    static DIRECT_AWAITS: std::cell::RefCell<HashMap<usize, String>> =
        std::cell::RefCell::new(HashMap::new());
    /// `await` of a list of tasks, by node address, with the type of a result.
    static AWAITED_LISTS: std::cell::RefCell<HashMap<usize, Type>> =
        std::cell::RefCell::new(HashMap::new());
    /// `async` functions and closures where an ordinary function is expected, by node
    /// address, with the function to use instead of a name.
    static ORDINARY: std::cell::RefCell<HashMap<usize, Option<String>>> =
        std::cell::RefCell::new(HashMap::new());
}

/// The type of constant `name`, recording `expression` as a use of it.
fn constant_use(expression: &Expr, name: &str) -> Option<Type> {
    let ty = CONSTANTS.with(|constants| constants.borrow().get(name).map(|(ty, _)| ty.clone()))?;
    CONSTANT_USES.with(|uses| {
        uses.borrow_mut()
            .insert(expression as *const Expr as usize, name.to_owned())
    });
    Some(ty)
}

/// A constant's value: what a field default may be, or an earlier constant.
fn constant_value(expression: &Expr, variants: &HashSet<String>, constants: &HashSet<String>) -> bool {
    let constant = |expression: &Expr| constant_value(expression, variants, constants);
    match unlocated(expression) {
        Expr::Name(name) if constants.contains(name) => true,
        Expr::Call { name, arguments, .. } => variants.contains(name) && arguments.iter().all(constant),
        Expr::Neg(inner) => constant(inner),
        Expr::Binary(left, _, right, _) => constant(left) && constant(right),
        Expr::EnumVariant { arguments, .. } | Expr::List(arguments, _) | Expr::Tuple(arguments) => {
            arguments.iter().all(constant)
        }
        Expr::Map(pairs, _) => pairs.iter().all(|(key, value)| constant(key) && constant(value)),
        Expr::StructLiteral { fields, .. } => fields.iter().all(|(_, value)| constant(value)),
        _ => constant_default(expression, variants),
    }
}

/// `unknown field `gaps_ot` of `General`: did you mean `gaps_out`?`
fn unknown_field(field: &str, struct_name: &str, layout: &StructLayout) -> String {
    let shown = super::analyzer::display_type(&Type::Named(struct_name.to_owned()));
    let suggestion = super::error::closest(field, layout.fields.iter().map(|(name, _)| name.as_str()));
    format!(
        "unknown field `{field}` of `{shown}`{}",
        suggestion.map_or(String::new(), |name| format!(": did you mean `{name}`?")),
    )
}

/// The name that a key in braces is, if it is written without quotes or parentheses. Such a
/// key is always a field: `(name)`, which the parser gives a location of its own, is the
/// value of a variable.
fn bare_key(key: &Expr) -> Option<&str> {
    match key {
        Expr::Name(name) => Some(names::plain(name)),
        Expr::Located(inner, _) => match &**inner {
            // One that is also in scope stands for a declaration by now.
            Expr::Name(name) => Some(names::plain(name)),
            _ => None,
        },
        _ => None,
    }
}

/// Reports the keys of a map that look like the fields of a struct.
fn refuse_bare_keys(pairs: &[(Expr, Expr)], errors: &mut Vec<Diagnostic>) {
    for (key, _) in pairs {
        let Some(name) = bare_key(key) else { continue };
        errors.push(Diagnostic {
            message: format!(
                "`{name}` is written like a field, but this is a map and not a struct: write `\"{name}\"` for this text as the key, or `({name})` for the value of a variable"
            ),
            span: expression_span(key),
        });
    }
}

/// The field names of `{ name: value, ... }`, if every key is a bare name.
fn struct_literal_keys(pairs: &[(Expr, Expr)]) -> Option<Vec<String>> {
    pairs
        .iter()
        .map(|(key, _)| bare_key(key).map(str::to_owned))
        .collect()
}

/// Where a struct is expected, `{ field: value }` builds one without naming
/// it, and `{}` takes every default: `general: { gaps_in: 6 }`. Fields left
/// out take their defaults.
fn contextual_struct(
    expression: &Expr,
    expected: Option<&Type>,
    names: &HashMap<String, (Type, bool)>,
    signatures: &HashMap<String, FunctionSignature>,
    layouts: &HashMap<String, StructLayout>,
    errors: &mut Vec<Diagnostic>,
) -> Option<Type> {
    let Some(Type::Named(struct_name)) = expected else {
        return None;
    };
    let layout = layouts.get(struct_name)?;
    if layout.variants.is_some() {
        return None;
    }
    let node = unlocated(expression);
    let Expr::Map(pairs, _) = node else {
        return None;
    };
    let keys = struct_literal_keys(pairs)?;
    let build = || {
        ANONYMOUS_STRUCTS.with(|structs| {
            structs.borrow_mut().insert(node as *const Expr as usize, struct_name.clone())
        });
        Some(Type::Named(struct_name.clone()))
    };
    if let Some((owner, value_type)) = values_for_fields(struct_name) {
        check_values_for_fields(&owner, &value_type, &keys, pairs, names, signatures, layouts, errors);
        return build();
    }
    let shown = super::analyzer::display_type(&Type::Named(struct_name.clone()));
    let mut given = HashSet::new();
    for (key, (key_expression, value)) in keys.iter().zip(pairs) {
        if !given.insert(key.clone()) {
            errors.push(Diagnostic {
                message: format!("duplicate field `{key}`"),
                span: expression_span(key_expression).or(expression_span(value)),
            });
        }
        match layout.fields.iter().find(|(name, _)| name == key) {
            Some(_) if names::is_constant_field(struct_name, key) => errors.push(Diagnostic {
                message: names::constant_field(&shown, key),
                span: expression_span(key_expression).or(expression_span(value)),
            }),
            Some((_, field_type)) => {
                let actual = field_value_type(value, Some(field_type), names, signatures, layouts, errors);
                if actual.is_some() && actual.as_ref() != Some(field_type) {
                    errors.push(Diagnostic {
                        message: format!(
                            "field `{key}` of `{shown}` expects `{}`, found `{}`",
                            super::analyzer::display_type(field_type),
                            display_optional_type(actual.as_ref()),
                        ),
                        span: expression_span(value),
                    });
                }
            }
            None => errors.push(Diagnostic {
                message: unknown_field(key, struct_name, layout),
                span: expression_span(key_expression).or(expression_span(value)),
            }),
        }
    }
    let defaulted = DEFAULTED_FIELDS.with(|fields| fields.borrow().get(struct_name).cloned().unwrap_or_default());
    for (field, _) in &layout.fields {
        if !given.contains(field) && !defaulted.contains(field) {
            errors.push(Diagnostic {
                message: format!("missing field `{field}`: it has no default"),
                span: expression_span(expression),
            });
        }
    }
    build()
}

/// `Fields<T, V>` of `std::types` holds a `V` for some fields of `T`. Its literal has the names
/// of those fields: `{ name: 1, email: 2 }`. This gives `T` and `V`.
fn values_for_fields(name: &str) -> Option<(Type, Type)> {
    let (base, arguments) = generics::parts(name)?;
    let [owner, value] = <[Type; 2]>::try_from(arguments).ok()?;
    (base == "Fields$std~types$").then_some((owner, value))
}

#[allow(clippy::too_many_arguments)]
fn check_values_for_fields(
    owner: &Type,
    value_type: &Type,
    keys: &[String],
    pairs: &[(Expr, Expr)],
    names: &HashMap<String, (Type, bool)>,
    signatures: &HashMap<String, FunctionSignature>,
    layouts: &HashMap<String, StructLayout>,
    errors: &mut Vec<Diagnostic>,
) {
    let shown = super::analyzer::display_type;
    let structure = match owner {
        Type::Named(name) => layouts.get(name).filter(|layout| layout.variants.is_none()).map(|layout| (name, layout)),
        _ => None,
    };
    let Some((owner, layout)) = structure else {
        errors.push(Diagnostic {
            message: format!("`{}` has no fields to give values for: it isn't a struct", shown(owner)),
            span: pairs.first().and_then(|(key, _)| expression_span(key)),
        });
        return;
    };
    let mut given = HashSet::new();
    for (key, (key_expression, value)) in keys.iter().zip(pairs) {
        let place = expression_span(key_expression).or(expression_span(value));
        if !given.insert(key) {
            errors.push(Diagnostic { message: format!("duplicate field `{key}`"), span: place });
        }
        if !layout.fields.iter().any(|(name, _)| name == key) {
            errors.push(Diagnostic { message: unknown_field(key, owner, layout), span: place });
        }
        let actual = field_value_type(value, Some(value_type), names, signatures, layouts, errors);
        if actual.is_some() && actual.as_ref() != Some(value_type) {
            errors.push(Diagnostic {
                message: format!(
                    "the value for `{key}` has to be `{}`, but is `{}`",
                    shown(value_type),
                    display_optional_type(actual.as_ref()),
                ),
                span: expression_span(value),
            });
        }
    }
}

/// The struct that `{ field: value }` stands for.
fn named_literal(name: &str, pairs: Vec<(Expr, Expr)>) -> Option<Expr> {
    let keys = struct_literal_keys(&pairs)?;
    let values = pairs.into_iter().map(|(_, value)| value);
    let fields = match values_for_fields(name) {
        Some((_, value_type)) => {
            let span = Span::new(0, 0);
            let pairs: Vec<_> = keys.into_iter().map(Expr::String).zip(values).collect();
            let values = if pairs.is_empty() {
                Expr::Call {
                    name: EMPTY_LITERAL.into(),
                    method: false,
                    type_arguments: vec![Type::Map(Box::new(Type::String), Box::new(value_type))],
                    arguments: Vec::new(),
                    span,
                }
            } else {
                Expr::Map(pairs, span)
            };
            vec![("values".into(), values)]
        }
        None => keys.into_iter().zip(values).collect(),
    };
    Some(Expr::StructLiteral { name: name.into(), fields })
}

fn unlocated_mut(expression: &mut Expr) -> &mut Expr {
    match expression {
        Expr::Located(inner, _) => unlocated_mut(inner),
        other => other,
    }
}

/// Name the unnamed struct literals in a field default from the field's
/// declared type, so defaults go through the same steps as named ones.
fn name_anonymous_structs(expression: &mut Expr, ty: &Type, layouts: &HashMap<String, StructLayout>) {
    let node = unlocated_mut(expression);
    match ty {
        Type::Named(type_name) => {
            let Some(layout) = layouts.get(type_name) else {
                return;
            };
            match &layout.variants {
                None => {
                    if let Expr::Map(pairs, _) = node
                        && struct_literal_keys(pairs).is_some()
                        && let Some(named) = named_literal(type_name, std::mem::take(pairs))
                    {
                        *node = named;
                    }
                    if let Expr::StructLiteral { name, fields } = node
                        && name == type_name
                    {
                        for (field, value) in fields {
                            if let Some((_, field_type)) = layout.fields.iter().find(|(name, _)| name == field) {
                                name_anonymous_structs(value, field_type, layouts);
                            }
                        }
                    }
                }
                Some(variants) => {
                    let (variant, arguments) = match node {
                        Expr::Call { name, arguments, .. } => (name.clone(), arguments),
                        Expr::EnumVariant { variant, arguments, .. } => (variant.clone(), arguments),
                        _ => return,
                    };
                    if let Some((_, payload)) = variants.iter().find(|(name, _)| *name == variant) {
                        for (argument, payload_type) in arguments.iter_mut().zip(payload) {
                            name_anonymous_structs(argument, payload_type, layouts);
                        }
                    }
                }
            }
        }
        Type::List(element) => {
            if let Expr::List(items, _) = node {
                items.iter_mut().for_each(|item| name_anonymous_structs(item, element, layouts));
            }
        }
        Type::Tuple(types) => {
            if let Expr::Tuple(items) = node {
                for (item, item_type) in items.iter_mut().zip(types) {
                    name_anonymous_structs(item, item_type, layouts);
                }
            }
        }
        Type::Map(_, value) => {
            if let Expr::Map(pairs, _) = node {
                for (_, pair_value) in pairs {
                    name_anonymous_structs(pair_value, value, layouts);
                }
            }
        }
        _ => {}
    }
}

thread_local! {
    /// Bare variants such as `Some(x)` and `None` the checker resolved against
    /// an expected enum type, by node address, with that enum's name.
    /// check_with_stats rewrites them into enum variants once checking
    /// succeeds.
    static CONTEXTUAL_VARIANTS: std::cell::RefCell<HashMap<usize, String>> =
        std::cell::RefCell::new(HashMap::new());
}

/// Where an enum is expected, `Variant(arguments)` and `Variant` name one of
/// its variants without the enum's name: `title: Option<string> = None`,
/// `Some("Finder")`. A function or binding of that name takes precedence.
fn contextual_variant(
    expression: &Expr,
    expected: Option<&Type>,
    names: &HashMap<String, (Type, bool)>,
    signatures: &HashMap<String, FunctionSignature>,
    layouts: &HashMap<String, StructLayout>,
    errors: &mut Vec<Diagnostic>,
) -> Option<Type> {
    let Some(Type::Named(enum_name)) = expected else {
        return None;
    };
    let variants = layouts.get(enum_name)?.variants.as_ref()?;
    let node = unlocated(expression);
    let (variant, arguments) = match node {
        Expr::Call { name, arguments, .. } => (name, arguments.as_slice()),
        Expr::Name(name) => (name, &[][..]),
        _ => return None,
    };
    if names.contains_key(variant) || signatures.contains_key(variant) {
        return None;
    }
    let Some((_, payload)) = variants.iter().find(|(name, _)| name == variant) else {
        // An enum is expected and nothing else has this name, so it is a
        // misspelled variant: say which enum, and the closest variant.
        let capitalized = variant.chars().next().is_some_and(char::is_uppercase);
        let suggestion = super::error::closest(variant, variants.iter().map(|(name, _)| name.as_str()));
        if !capitalized && suggestion.is_none() {
            return None;
        }
        errors.push(Diagnostic {
            message: format!(
                "unknown variant `{variant}` of `{}`{}",
                super::analyzer::display_type(&Type::Named(enum_name.clone())),
                suggestion.map_or(String::new(), |name| format!(": did you mean `{name}`?")),
            ),
            span: expression_span(expression),
        });
        return Some(Type::Named(enum_name.clone()));
    };
    if payload.len() != arguments.len() {
        errors.push(Diagnostic {
            message: format!(
                "variant `{variant}` of `{}` takes {} {}",
                super::analyzer::display_type(&Type::Named(enum_name.clone())),
                payload.len(),
                if payload.len() == 1 { "value" } else { "values" }
            ),
            span: expression_span(expression),
        });
        return Some(Type::Named(enum_name.clone()));
    }
    for (argument, expected) in arguments.iter().zip(payload) {
        let actual = expect_type(argument, Some(expected), names, signatures, layouts, errors);
        if actual.as_ref() != Some(expected) {
            errors.push(Diagnostic {
                message: format!(
                    "`{variant}` expects `{}`, found `{}`",
                    super::analyzer::display_type(expected),
                    display_optional_type(actual.as_ref()),
                ),
                span: expression_span(argument),
            });
        }
    }
    CONTEXTUAL_VARIANTS.with(|variants| {
        variants
            .borrow_mut()
            .insert(node as *const Expr as usize, enum_name.clone())
    });
    Some(Type::Named(enum_name.clone()))
}

/// Type the two operands of an arithmetic or comparison operator, letting a
/// literal side take the other side's type.
fn operand_types(
    left: &Expr,
    right: &Expr,
    names: &HashMap<String, (Type, bool)>,
    signatures: &HashMap<String, FunctionSignature>,
    layouts: &HashMap<String, StructLayout>,
    errors: &mut Vec<Diagnostic>,
) -> (Option<Type>, Option<Type>) {
    if flexible_integer(left) && flexible_integer(right) {
        // Nothing says what they are, so they are the smallest type that holds them both.
        let ty = larger_integer(natural_integer(left), natural_integer(right));
        type_literals(left, &ty, errors);
        type_literals(right, &ty, errors);
        return (Some(ty.clone()), Some(ty));
    }
    let literal = |expression: &Expr| flexible_integer(expression) || flexible_float(expression);
    if literal(left) && !literal(right) {
        let right_type = expr(right, names, signatures, layouts, errors);
        let left_type = expect_type(left, right_type.as_ref(), names, signatures, layouts, errors);
        (left_type, right_type)
    } else {
        let left_type = expr(left, names, signatures, layouts, errors);
        let right_type = expect_type(right, left_type.as_ref(), names, signatures, layouts, errors);
        (left_type, right_type)
    }
}

/// Call `visit` on each statement's own expressions, such as a condition or
/// an assigned value, but not on the expressions inside them.
pub(crate) fn visit_statement_roots_mut(statements: &mut [Stmt], visit: &mut dyn FnMut(&mut Expr)) {
    let mut roots = Vec::new();
    statement_roots_mut(statements, &mut roots);
    for root in roots {
        visit(root);
    }
}

fn statement_roots_mut<'a>(statements: &'a mut [Stmt], roots: &mut Vec<&'a mut Expr>) {
    for statement in statements {
        match statement {
            Stmt::While { condition, body } => {
                roots.push(condition);
                statement_roots_mut(body, roots);
            }
            Stmt::For {
                init,
                condition,
                step,
                body,
            } => {
                statement_roots_mut(std::slice::from_mut(&mut **init), roots);
                roots.push(condition);
                statement_roots_mut(std::slice::from_mut(&mut **step), roots);
                statement_roots_mut(body, roots);
            }
            Stmt::ForIn { iterable, body, .. } => {
                roots.push(iterable);
                statement_roots_mut(body, roots);
            }
            Stmt::If {
                condition,
                then_body,
                else_body,
            } => {
                roots.push(condition);
                statement_roots_mut(then_body, roots);
                statement_roots_mut(else_body, roots);
            }
            Stmt::Let { value, .. }
            | Stmt::Assign { value, .. }
            | Stmt::Return(value)
            | Stmt::Expr(value)
            | Stmt::Panic { value, .. } => roots.push(value),
            Stmt::IndexAssign { base, index, value } => {
                roots.push(base);
                roots.push(index);
                roots.push(value);
            }
            Stmt::FieldAssign { target, value } => {
                roots.push(target);
                roots.push(value);
            }
            Stmt::TryCatch {
                body, catch_body, ..
            } => {
                statement_roots_mut(body, roots);
                statement_roots_mut(catch_body, roots);
            }
            Stmt::Stop | Stmt::Skip => {}
        }
    }
}

/// Call `visit` on every expression in `statements`, each after its
/// children. Rewrites that move a node out of its place, such as turning `+`
/// into a call, must run this way, so every node they move has already been
/// rewritten at its own address.
pub(crate) fn visit_exprs_post_mut(statements: &mut [Stmt], visit: &mut dyn FnMut(&mut Expr)) {
    visit_statement_roots_mut(statements, &mut |root| visit_expr_post_mut(root, visit));
}

pub(crate) fn visit_expr_post_mut(expression: &mut Expr, visit: &mut dyn FnMut(&mut Expr)) {
    for child in children_mut(expression) {
        visit_expr_post_mut(child, visit);
    }
    visit(expression);
}

/// The expressions directly inside `expression`.
pub(super) fn children_mut(expression: &mut Expr) -> Vec<&mut Expr> {
    match expression {
        Expr::Located(inner, _) | Expr::Neg(inner) | Expr::Not(inner) => vec![&mut **inner],
        Expr::Conditional { condition, then, otherwise } => vec![&mut **condition, &mut **then, &mut **otherwise],
        Expr::Field { base, .. } => vec![&mut **base],
        Expr::Closure { body, .. } => vec![&mut **body],
        Expr::Block(statements) => {
            let mut roots = Vec::new();
            statement_roots_mut(statements, &mut roots);
            roots
        }
        Expr::Interpolated(parts, _) => parts
            .iter_mut()
            .filter_map(|part| match part {
                InterpolationPart::Expr(inner) => Some(inner),
                InterpolationPart::Text(_) => None,
            })
            .collect(),
        Expr::Call { arguments, .. }
        | Expr::Tuple(arguments)
        | Expr::List(arguments, _)
        | Expr::EnumVariant { arguments, .. } => arguments.iter_mut().collect(),
        Expr::Map(items, _) => items
            .iter_mut()
            .flat_map(|(key, value)| [key, value])
            .collect(),
        Expr::Match { subject, arms } => std::iter::once(&mut **subject)
            .chain(arms.iter_mut().flat_map(|arm| arm.values.iter_mut().chain(std::iter::once(&mut *arm.body))))
            .collect(),
        Expr::StructLiteral { fields, .. } => fields.iter_mut().map(|(_, value)| value).collect(),
        Expr::Index { base, index, .. } => vec![&mut **base, &mut **index],
        Expr::Logical(left, _, right)
        | Expr::Compare(left, _, right)
        | Expr::Binary(left, _, right, _) => vec![&mut **left, &mut **right],
        _ => Vec::new(),
    }
}

/// Add each field default to the struct literals in `expression` that leave
/// the field out, including literals inside the defaults it adds. `chain`
/// holds the structs being filled, so a struct whose default contains itself,
/// as `struct Node { kids: list<Node> = [Node {}] }` would, stops instead of
/// expanding forever. Returns whether that happened.
fn fill_struct_defaults(
    expression: &mut Expr,
    defaults: &HashMap<String, Vec<(String, Expr)>>,
    chain: &mut Vec<String>,
) -> bool {
    if let Expr::StructLiteral { name, fields } = expression {
        if chain.contains(name) {
            return defaults
                .get(name)
                .into_iter()
                .flatten()
                .any(|(field, _)| !fields.iter().any(|(given, _)| given == field));
        }
        let given = fields.len();
        for (field, default) in defaults.get(name).into_iter().flatten() {
            if !fields.iter().any(|(given, _)| given == field) {
                fields.push((field.clone(), default.clone()));
            }
        }
        // Only an inserted default can expand forever, so only defaults join
        // the chain; a nested literal the program wrote, such as a Node in a
        // Node's kids, is filled like any other.
        let mut recursive = false;
        for (index, (_, value)) in fields.iter_mut().enumerate() {
            if index < given {
                recursive |= fill_struct_defaults(value, defaults, chain);
            } else {
                chain.push(name.clone());
                recursive |= fill_struct_defaults(value, defaults, chain);
                chain.pop();
            }
        }
        return recursive;
    }
    let mut recursive = false;
    for child in children_mut(expression) {
        recursive |= fill_struct_defaults(child, defaults, chain);
    }
    recursive
}

/// A field default must be a constant: it is evaluated wherever the struct
/// is built, so it cannot depend on names in scope there.
/// `variants` holds the enum variant names no function shares, which a
/// default may use bare, as in `None` or `Some(1)`.
fn constant_default(expression: &Expr, variants: &HashSet<String>) -> bool {
    let constant = |expression: &Expr| constant_default(expression, variants);
    match unlocated(expression) {
        Expr::Int(..) | Expr::Float(..) | Expr::Bool(_) | Expr::String(_) | Expr::Null => true,
        Expr::Name(name) => variants.contains(name),
        Expr::Call { name, arguments, .. } => {
            variants.contains(name) && arguments.iter().all(constant)
        }
        Expr::Neg(inner) => constant(inner),
        Expr::Binary(left, _, right, _) => constant(left) && constant(right),
        Expr::EnumVariant { arguments, .. } | Expr::List(arguments, _) | Expr::Tuple(arguments) => {
            arguments.iter().all(constant)
        }
        Expr::Map(pairs, _) => pairs.iter().all(|(key, value)| constant(key) && constant(value)),
        Expr::StructLiteral { fields, .. } => fields.iter().all(|(_, value)| constant(value)),
        _ => false,
    }
}

/// Type a struct field's value, or default, against the field's type. An
/// empty list or map takes the field's collection type.
fn field_value_type(
    value: &Expr,
    field_type: Option<&Type>,
    names: &HashMap<String, (Type, bool)>,
    signatures: &HashMap<String, FunctionSignature>,
    layouts: &HashMap<String, StructLayout>,
    errors: &mut Vec<Diagnostic>,
) -> Option<Type> {
    match (field_type, unlocated(value)) {
        (Some(Type::List(_)), Expr::List(items, _)) if items.is_empty() => field_type.cloned(),
        (Some(Type::Map(..)), Expr::Map(pairs, _)) if pairs.is_empty() => field_type.cloned(),
        _ => expect_type(value, field_type, names, signatures, layouts, errors),
    }
}

thread_local! {
    /// `serialize(value)` calls the checker accepted, by node address, with
    /// the type each one encodes. check_with_stats generates an encoder for
    /// each type and points the calls at them.
    static JSON_ENCODE_CALLS: std::cell::RefCell<HashMap<usize, Type>> =
        std::cell::RefCell::new(HashMap::new());
    /// The same for `deserialize<T>(text)`, with the type that each one makes.
    static JSON_DECODE_CALLS: std::cell::RefCell<HashMap<usize, Type>> =
        std::cell::RefCell::new(HashMap::new());
    /// The same for `fields_decode<T>(fields)`.
    static FIELDS_DECODE_CALLS: std::cell::RefCell<HashMap<usize, Type>> =
        std::cell::RefCell::new(HashMap::new());
}

/// Whether a value of `ty` has a JSON form, and if not, why.
fn json_encodable(
    ty: &Type,
    layouts: &HashMap<String, StructLayout>,
    visiting: &mut Vec<String>,
) -> Result<(), String> {
    match ty {
        Type::Bool | Type::Null | Type::String | Type::Char => Ok(()),
        ty if ty.is_number() => Ok(()),
        Type::I8 | Type::I16 | Type::I32 | Type::I64 | Type::I128 => unreachable!("a number"),
        Type::U8 | Type::U16 | Type::U32 | Type::U64 | Type::U128 | Type::F32 | Type::F64 => unreachable!("a number"),
        Type::Bytes => Err("bytes have no JSON form".into()),
        Type::Function(_, _) => Err("functions have no JSON form".into()),
        Type::Task(_) => Err("a task has no JSON form: `await` its result first".into()),
        Type::Generic(name) => Err(format!("`{name}` is not a concrete type")),
        Type::List(element) => json_encodable(element, layouts, visiting),
        Type::Map(key, value) => {
            if **key != Type::String {
                return Err(format!(
                    "JSON object keys are strings, not `{}`",
                    super::analyzer::display_type(key)
                ));
            }
            json_encodable(value, layouts, visiting)
        }
        Type::Tuple(items) => items
            .iter()
            .try_for_each(|item| json_encodable(item, layouts, visiting)),
        Type::Named(name) if text_type(name).is_some() => Ok(()),
        Type::Named(name) => {
            if visiting.contains(name) {
                return Ok(());
            }
            let layout = layouts
                .get(name)
                .ok_or_else(|| format!("`{name}` is not a known type"))?;
            visiting.push(name.clone());
            let result = match &layout.variants {
                Some(variants) => variants.iter().try_for_each(|(variant, payload)| match payload.as_slice() {
                    [] => Ok(()),
                    [inner] => json_encodable(inner, layouts, visiting),
                    _ => Err(format!("variant `{variant}` holds several values")),
                }),
                None => layout
                    .fields
                    .iter()
                    .try_for_each(|(_, field)| json_encodable(field, layouts, visiting)),
            };
            visiting.pop();
            result
        }
    }
}

/// What `fields_decode` takes: every value that each field has.
fn fields_type() -> Type {
    Type::Map(Box::new(Type::String), Box::new(Type::List(Box::new(Type::String))))
}

/// Whether `ty` is a struct of values that a text can be, and if not, why.
fn fields_decodable(ty: &Type, layouts: &HashMap<String, StructLayout>) -> Result<(), String> {
    fn one(ty: &Type, layouts: &HashMap<String, StructLayout>) -> bool {
        match ty {
            Type::Bool | Type::String | Type::Char => true,
            ty if ty.is_number() => true,
            Type::Named(name) => layouts
                .get(name)
                .and_then(|layout| layout.variants.as_ref())
                .is_some_and(|variants| variants.iter().all(|(_, payload)| payload.is_empty())),
            _ => false,
        }
    }
    let layout = match ty {
        Type::Named(name) => layouts.get(name).filter(|layout| layout.variants.is_none()),
        _ => None,
    };
    let Some(layout) = layout else {
        return Err("it isn't a struct".into());
    };
    for (field, field_type) in &layout.fields {
        let value = match field_type {
            Type::List(element) => element,
            _ => optional_payload(field_type, layouts).unwrap_or(field_type),
        };
        if !one(value, layouts) {
            return Err(format!(
                "`{field}` is a `{}`, and a field holds text, a number, a bool, a name of an enum, or an `Option` or list of those",
                super::analyzer::display_type(field_type)
            ));
        }
    }
    Ok(())
}

/// The payload type of an `Option`-shaped enum: variants `Some(T)` and `None`.
fn optional_payload<'a>(ty: &Type, layouts: &'a HashMap<String, StructLayout>) -> Option<&'a Type> {
    let Type::Named(name) = ty else {
        return None;
    };
    let variants = layouts.get(name)?.variants.as_ref()?;
    let mut some = None;
    let mut none = false;
    for (variant, payload) in variants {
        match (variant.as_str(), payload.as_slice()) {
            ("Some", [inner]) => some = Some(inner),
            ("None", []) => none = true,
            _ => return None,
        }
    }
    some.filter(|_| none)
}

thread_local! {
    /// The structs and enums with `to_text` and `from_text`, and the names of both.
    static TEXT_TYPES: std::cell::RefCell<HashMap<String, (String, String)>> = std::cell::RefCell::default();
    /// Operators and values in `{}` that call a function of their type, by node address.
    static TYPE_CALLS: std::cell::RefCell<HashMap<usize, String>> = std::cell::RefCell::default();
}

/// Finds the types that say what they are as a text. In JSON they are that text.
fn remember_text_types(
    layouts: &HashMap<String, StructLayout>,
    signatures: &HashMap<String, FunctionSignature>,
) {
    let found = layouts.keys().filter_map(|name| {
        let ty = Type::Named(name.clone());
        let to_text = function_of_type(&ty, "to_text", std::slice::from_ref(&ty), &Type::String, signatures)?;
        let option = Type::Named(generics::applied("Option", std::slice::from_ref(&ty)));
        let from_text = function_of_type(&ty, "from_text", &[Type::String], &option, signatures)?;
        Some((name.clone(), (to_text, from_text)))
    });
    let found = found.collect();
    TEXT_TYPES.with(|types| *types.borrow_mut() = found);
}

fn text_type(name: &str) -> Option<(String, String)> {
    TEXT_TYPES.with(|types| types.borrow().get(name).cloned())
}

/// The helpers above are only parsed, and `Uuid::to_text(...)` looks like an enum's variant.
fn call_text_function(expression: &mut Expr, signatures: &HashMap<String, FunctionSignature>) {
    let Expr::EnumVariant { enum_name, variant, arguments, called: true } = expression else { return };
    let name = format!("{enum_name}::{variant}");
    if signatures.contains_key(&name) {
        *expression = Expr::Call {
            name,
            method: false,
            type_arguments: Vec::new(),
            arguments: std::mem::take(arguments),
            span: Span::new(0, 0),
        };
    }
}

/// The function `Type::name` that takes and returns exactly these types.
fn function_of_type(
    ty: &Type,
    name: &str,
    parameters: &[Type],
    result: &Type,
    signatures: &HashMap<String, FunctionSignature>,
) -> Option<String> {
    names::of_type(ty, name).into_iter().find(|name| {
        signatures.get(name).is_some_and(|known| known.parameters == parameters && known.result == *result)
    })
}

/// The function that an operator between two values of the type `ty` calls, and its result.
fn operator_function(
    ty: &Type,
    operator: &str,
    signatures: &HashMap<String, FunctionSignature>,
) -> Option<(String, Type)> {
    let (name, result) = match operator {
        "+" => ("add", ty.clone()),
        "-" => ("subtract", ty.clone()),
        "*" => ("multiply", ty.clone()),
        "/" => ("divide", ty.clone()),
        _ => ("compare", Type::I32),
    };
    Some((function_of_type(ty, name, &[ty.clone(), ty.clone()], &result, signatures)?, result))
}

fn remember_type_call(expression: &Expr, function: String) {
    TYPE_CALLS.with(|calls| calls.borrow_mut().insert(expression as *const Expr as usize, function));
}

/// Turns an operator into a call of the function for it, and a value in `{}` into its text.
fn call_type_function(expression: &mut Expr, function: &str) {
    let take = |value: &mut Expr| std::mem::replace(value, Expr::Null);
    let call = |arguments, span| Expr::Call {
        name: function.into(),
        method: false,
        type_arguments: Vec::new(),
        arguments,
        span,
    };
    *expression = match &mut *expression {
        Expr::Binary(left, _, right, span) => {
            let span = *span;
            call(vec![take(left), take(right)], span)
        }
        Expr::Compare(left, operator, right) => {
            let order = call(vec![take(left), take(right)], Span::new(0, 0));
            Expr::Compare(Box::new(order), operator.clone(), Box::new(Expr::Int(0, Type::I32, true)))
        }
        value => {
            let span = expression_span(value).unwrap_or(Span::new(0, 0));
            call(vec![take(value)], span)
        }
    };
}

fn encoder_name(ty: &Type) -> String {
    format!("__json_encode_{}", type_key(ty))
}

/// Type syntax that parses back to `ty`.
fn type_source(ty: &Type) -> String {
    match ty {
        ty if ty.scalar_name().is_some() => ty.scalar_name().unwrap_or_default().into(),
        Type::I8 | Type::I16 | Type::I32 | Type::I64 | Type::I128 => unreachable!("a number has a name"),
        Type::U8 | Type::U16 | Type::U32 | Type::U64 | Type::U128 => unreachable!("a number has a name"),
        Type::F32 | Type::F64 | Type::Char => unreachable!("a number has a name"),
        Type::Bool => "bool".into(),
        Type::Null => "null".into(),
        Type::String => "string".into(),
        Type::Bytes => "bytes".into(),
        Type::List(element) => format!("list<{}>", type_source(element)),
        Type::Task(result) => format!("Task<{}>", type_source(result)),
        Type::Map(key, value) => format!("map<{}, {}>", type_source(key), type_source(value)),
        Type::Tuple(items) => format!(
            "tuple<{}>",
            items.iter().map(type_source).collect::<Vec<_>>().join(", ")
        ),
        Type::Named(name) | Type::Generic(name) => name.clone(),
        Type::Function(parameters, result) => format!(
            "fn({}) -> {}",
            parameters.iter().map(type_source).collect::<Vec<_>>().join(", "),
            type_source(result)
        ),
    }
}

/// Xenith source for an encoder of `ty`, written in the language itself so
/// the compiler checks and compiles it like any other function. Literal
/// braces are doubled, since a single one starts an interpolation.
fn encoder_source(ty: &Type, layouts: &HashMap<String, StructLayout>) -> String {
    let name = encoder_name(ty);
    let parameter = type_source(ty);
    let body = match ty {
        Type::Bool => "    return \"{__value}\";".to_string(),
        ty if ty.is_number() => "    return \"{__value}\";".to_string(),
        Type::I8 | Type::I16 | Type::I32 | Type::I64 | Type::I128 => unreachable!("a number"),
        Type::U8 | Type::U16 | Type::U32 | Type::U64 | Type::U128 | Type::F32 | Type::F64 => unreachable!("a number"),
        Type::Null => "    return \"null\";".to_string(),
        Type::String => "    return json_escape(__value);".to_string(),
        Type::Char => "    return json_escape(\"{__value}\");".to_string(),
        Type::List(element) => format!(
            "    let mut __out: string = \"[\";\n    for (__item in __value) __out = __out + (len(__out) == 1 ? \"\" : \",\") + {}(__item);\n    __out = __out + \"]\";\n    return __out;",
            encoder_name(element)
        ),
        Type::Map(_, value) => format!(
            "    let mut __out: string = \"{{{{\";\n    for (__key in __value) __out = __out + (len(__out) == 1 ? \"\" : \",\") + json_escape(__key) + \":\" + {}(__value[__key]);\n    __out = __out + \"}}}}\";\n    return __out;",
            encoder_name(value)
        ),
        Type::Tuple(items) => {
            let parts: Vec<String> = items
                .iter()
                .enumerate()
                .map(|(index, item)| format!("{}(__value[{index}])", encoder_name(item)))
                .collect();
            format!("    return \"[\" + {} + \"]\";", parts.join(" + \",\" + "))
        }
        Type::Named(type_name) if text_type(type_name).is_some() => {
            let (to_text, _) = text_type(type_name).unwrap_or_default();
            format!("    return json_escape({to_text}(__value));")
        }
        Type::Named(type_name) => {
            let layout = &layouts[type_name];
            match (&layout.variants, optional_payload(ty, layouts)) {
                (Some(_), Some(inner)) => format!(
                    "    return match __value {{\n        Some(__inner) => {}(__inner)\n        None => \"null\"\n    }};",
                    encoder_name(inner)
                ),
                (Some(variants), None) => {
                    let arms: Vec<String> = variants
                        .iter()
                        .map(|(variant, payload)| match payload.first() {
                            None => format!("        {type_name}::{variant} => \"\\\"{variant}\\\"\""),
                            Some(inner) => format!(
                                "        {type_name}::{variant}(__inner) => \"{{{{\\\"{variant}\\\":\" + {}(__inner) + \"}}}}\"",
                                encoder_name(inner)
                            ),
                        })
                        .collect();
                    format!("    return match __value {{\n{}\n    }};", arms.join("\n"))
                }
                (None, _) => {
                    // Fields next to each other are written together. A comma comes before
                    // each but the first, which is only unknown after optional ones.
                    let fields = layout.fields.iter().filter(|(field, _)| !names::is_constant_field(type_name, field));
                    let mut lines = Vec::new();
                    let mut pieces = vec!["\"{{\"".to_string()];
                    let mut comma = Some("");
                    let write = |pieces: &mut Vec<String>, lines: &mut Vec<String>| {
                        let start = if lines.is_empty() { "let mut __out: string = " } else { "__out = __out + " };
                        if !pieces.is_empty() {
                            lines.push(format!("    {start}{};", pieces.join(" + ")));
                            pieces.clear();
                        }
                    };
                    for (field, field_type) in fields {
                        let key = match comma {
                            Some(comma) => format!("\"{comma}\\\"{field}\\\":\""),
                            None => format!("(len(__out) == 1 ? \"\" : \",\") + \"\\\"{field}\\\":\""),
                        };
                        match optional_payload(field_type, layouts) {
                            // An unset optional field is left out.
                            Some(inner) => {
                                write(&mut pieces, &mut lines);
                                lines.push(format!(
                                    "    let __json_{field}: string = match __value.{field} {{\n        Some(__inner) => {}(__inner)\n        None => \"\"\n    }};",
                                    encoder_name(inner)
                                ));
                                lines.push(format!(
                                    "    if (len(__json_{field}) > 0) __out = __out + {key} + __json_{field};"
                                ));
                                if comma == Some("") {
                                    comma = None;
                                }
                            }
                            None => {
                                if comma.is_none() {
                                    write(&mut pieces, &mut lines);
                                }
                                pieces.push(format!("{key} + {}(__value.{field})", encoder_name(field_type)));
                                comma = Some(",");
                            }
                        }
                    }
                    pieces.push("\"}}\"".to_string());
                    if lines.is_empty() {
                        lines.push(format!("    return {};", pieces.join(" + ")));
                    } else {
                        write(&mut pieces, &mut lines);
                        lines.push("    return __out;".to_string());
                    }
                    lines.join("\n")
                }
            }
        }
        Type::Bytes | Type::Function(_, _) | Type::Task(_) | Type::Generic(_) => {
            unreachable!("json_encodable rejects {ty:?}")
        }
    };
    format!("function {name}(__value: {parameter}) -> string {{\n{body}\n}}\n")
}

fn decoder_name(ty: &Type) -> String {
    format!("__json_decode_{}", type_key(ty))
}

/// The function that reads a `ty` at a place in a text.
fn reader_name(ty: &Type) -> String {
    format!("__json_read_{}", type_key(ty))
}

fn decoder_root_source(ty: &Type) -> String {
    format!(
        "function {}(__text: string) -> {} {{ return {}(__text, host_json_index(__text), 0i64); }}\n",
        decoder_name(ty),
        type_source(ty),
        reader_name(ty)
    )
}

fn fields_decoder_name(ty: &Type) -> String {
    format!("__fields_decode_{}", type_key(ty))
}

fn fields_decoder_root_source(ty: &Type) -> String {
    format!(
        "function {}(__fields: {}) -> {} {{\n    let __text = {}(__fields);\n    return {}(__text, host_fields_index(__text), 0i64);\n}}\n",
        fields_decoder_name(ty),
        type_source(&fields_type()),
        type_source(ty),
        encoder_name(&fields_type()),
        reader_name(ty)
    )
}

/// Xenith source for the reader of `ty`, the other way around from `encoder_source`. What
/// doesn't fit raises an error in the runtime, which says where in the text that is.
fn decoder_source(
    ty: &Type,
    layouts: &HashMap<String, StructLayout>,
    defaults: &HashMap<String, Vec<(String, Expr)>>,
) -> String {
    let shown = type_source(ty);
    let read = |ty: &Type, place: &str| format!("{}(__text, __index, {place})", reader_name(ty));
    let scalar = |name: &str| format!("    return host_json_{name}(__text, __index, __at);");
    let body = match ty {
        Type::I32 => scalar("i32"),
        Type::I64 => scalar("i64"),
        Type::F64 => scalar("float"),
        // A number that is too large for an `f32` is read as infinity, as a literal is.
        Type::F32 => "    return f32(host_json_float(__text, __index, __at));".to_string(),
        Type::I128 => scalar("i128"),
        Type::U128 => scalar("u128"),
        // An `i128` holds every value of the smaller ones, so it is read as one and then narrowed.
        Type::I8 | Type::I16 | Type::U8 | Type::U16 | Type::U32 | Type::U64 => {
            let (least, most) = ty.limits().expect("an integer");
            let article = if ty.is_signed() { "an" } else { "a" };
            format!(
                "    let __number = host_json_i128(__text, __index, __at);\n    if (__number < {least}i128 || __number > {most}i128) host_json_outside(__text, __index, __at, \"{article} {shown}\");\n    return {shown}(__number);"
            )
        }
        Type::Char => "    let __one = host_text_chars(host_json_text(__text, __index, __at));\n    if (len(__one) != 1) host_json_misfit(__text, __index, __at, \"single character\");\n    return __one[0];".to_string(),
        Type::Bool => scalar("bool"),
        Type::String => scalar("text"),
        Type::Null => scalar("null"),
        Type::List(element) => format!(
            "    let __end = host_json_list(__text, __index, __at, -1i64);\n    let mut __out: {shown} = [];\n    let mut __item = __at + 1i64;\n    while (__item < __end) {{\n        __out = append(__out, {});\n        __item = host_json_next(__index, __item);\n    }}\n    return __out;",
            read(element, "__item")
        ),
        Type::Map(_, value) => format!(
            "    let __end = host_json_object(__text, __index, __at);\n    let mut __out: {shown} = {{}};\n    let mut __key = __at + 1i64;\n    while (__key < __end) {{\n        __out[host_json_text(__text, __index, __key)] = {};\n        __key = host_json_next(__index, __key + 1i64);\n    }}\n    return __out;",
            read(value, "__key + 1i64")
        ),
        Type::Tuple(items) => {
            let mut lines = vec![
                format!("    host_json_list(__text, __index, __at, {}i64);", items.len()),
                "    let mut __item = __at + 1i64;".to_string(),
            ];
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    lines.push("    __item = host_json_next(__index, __item);".into());
                }
                lines.push(format!("    let __item{index}: {} = {};", type_source(item), read(item, "__item")));
            }
            let names: Vec<_> = (0..items.len()).map(|index| format!("__item{index}")).collect();
            lines.push(format!("    return ({});", names.join(", ")));
            lines.join("\n")
        }
        Type::Named(name) if text_type(name).is_some() => {
            let (_, from_text) = text_type(name).unwrap_or_default();
            let known = names::plain(name);
            format!(
                "    let __values: list<{shown}> = match {from_text}(host_json_word(__text, __index, __at)) {{\n        Some(__value) => [__value]\n        None => []\n    }};\n    if (len(__values) == 0) host_json_misfit(__text, __index, __at, \"{known}\");\n    return __values[0];"
            )
        }
        Type::Named(name) => {
            let layout = &layouts[name];
            match (&layout.variants, optional_payload(ty, layouts)) {
                (Some(_), Some(inner)) => format!(
                    "    if (host_json_is_null(__index, __at)) return {name}::None;\n    return {name}::Some({});",
                    read(inner, "__at")
                ),
                (Some(variants), None) => {
                    let names: Vec<_> = variants.iter().map(|(variant, _)| variant.as_str()).collect();
                    let mut lines = vec![
                        "    let __name = host_json_variant(__text, __index, __at);".to_string(),
                        "    let __inner = host_json_payload(__index, __at);".to_string(),
                    ];
                    for (index, (variant, payload)) in variants.iter().enumerate() {
                        let (matches, value) = match payload.first() {
                            None => ("< 0i64", format!("{name}::{variant}")),
                            Some(inner) => (">= 0i64", format!("{name}::{variant}({})", read(inner, "__inner"))),
                        };
                        let found = format!("__name == \"{variant}\" && __inner {matches}");
                        if index + 1 == variants.len() {
                            lines.push(format!(
                                "    if (!({found})) host_json_unknown(__text, __index, __at, \"{}\");",
                                names.join(", ")
                            ));
                            lines.push(format!("    return {value};"));
                        } else {
                            lines.push(format!("    if ({found}) return {value};"));
                        }
                    }
                    lines.join("\n")
                }
                (None, _) => {
                    let mut lines = vec!["    host_json_object(__text, __index, __at);".to_string()];
                    let mut given = Vec::new();
                    let mut later = Vec::new();
                    let in_json = |field: &str| !names::is_constant_field(name, field);
                    for (field, field_type) in layout.fields.iter().filter(|(field, _)| in_json(field)) {
                        let has_default = defaults
                            .get(name)
                            .is_some_and(|defaults| defaults.iter().any(|(known, _)| known == field));
                        let optional = has_default || optional_payload(field_type, layouts).is_some();
                        lines.push(format!(
                            "    let __at_{field} = host_json_field(__text, __index, __at, \"{field}\", {});",
                            !optional
                        ));
                        let value = read(field_type, &format!("__at_{field}"));
                        if has_default {
                            later.push(format!("    if (__at_{field} >= 0i64) __out.{field} = {value};"));
                            continue;
                        }
                        if optional {
                            let ty = type_source(field_type);
                            lines.push(format!("    let mut __field_{field}: {ty} = {ty}::None;"));
                            lines.push(format!("    if (__at_{field} >= 0i64) __field_{field} = {value};"));
                        } else {
                            lines.push(format!("    let __field_{field}: {} = {value};", type_source(field_type)));
                        }
                        given.push(format!("{field}: __field_{field}"));
                    }
                    lines.push(format!("    let mut __out: {name} = {name} {{ {} }};", given.join(", ")));
                    lines.extend(later);
                    lines.push("    return __out;".into());
                    lines.join("\n")
                }
            }
        }
        Type::Bytes | Type::Function(_, _) | Type::Task(_) | Type::Generic(_) => {
            unreachable!("json_encodable rejects {ty:?}")
        }
    };
    format!(
        "function {}(__text: string, __index: bytes, __at: i64) -> {shown} {{\n{body}\n}}\n",
        reader_name(ty)
    )
}

/// Every type an encoder for `ty` needs, `ty` included. An encoder writes an optional field
/// through its payload, if `unwraps`; a decoder reads the optional value itself.
fn encoder_types(ty: &Type, layouts: &HashMap<String, StructLayout>, unwraps: bool, out: &mut Vec<Type>) {
    if out.contains(ty) {
        return;
    }
    out.push(ty.clone());
    match ty {
        Type::List(element) => encoder_types(element, layouts, unwraps, out),
        Type::Map(_, value) => encoder_types(value, layouts, unwraps, out),
        Type::Tuple(items) => items.iter().for_each(|item| encoder_types(item, layouts, unwraps, out)),
        Type::Named(name) if text_type(name).is_some() => {}
        Type::Named(name) => {
            let Some(layout) = layouts.get(name) else {
                return;
            };
            match &layout.variants {
                Some(variants) => {
                    for (_, payload) in variants {
                        payload.iter().for_each(|inner| encoder_types(inner, layouts, unwraps, out));
                    }
                }
                None => {
                    for (_, field) in &layout.fields {
                        match optional_payload(field, layouts).filter(|_| unwraps) {
                            Some(inner) => encoder_types(inner, layouts, unwraps, out),
                            None => encoder_types(field, layouts, unwraps, out),
                        }
                    }
                }
            }
        }
        _ => {}
    }
}

/// What checking decided about individual nodes, by address: literals that
/// became i64, bare enum variants, unnamed struct literals, and indexes into tuples.
struct Rewrites {
    typed: HashMap<usize, Type>,
    variants: HashMap<usize, String>,
    anonymous: HashMap<usize, String>,
    constants: HashMap<usize, String>,
    empty: HashMap<usize, Type>,
    tuple_indexes: HashSet<usize>,
    direct_awaits: HashMap<usize, String>,
    ordinary: HashMap<usize, Option<String>>,
}

impl Rewrites {
    fn take() -> Self {
        Self {
            typed: TYPED_LITERALS.with(|typed| std::mem::take(&mut *typed.borrow_mut())),
            variants: CONTEXTUAL_VARIANTS.with(|variants| std::mem::take(&mut *variants.borrow_mut())),
            anonymous: ANONYMOUS_STRUCTS.with(|structs| std::mem::take(&mut *structs.borrow_mut())),
            constants: CONSTANT_USES.with(|uses| std::mem::take(&mut *uses.borrow_mut())),
            empty: EMPTY_LITERALS.with(|literals| std::mem::take(&mut *literals.borrow_mut())),
            tuple_indexes: TUPLE_INDEXES.with(|indexes| std::mem::take(&mut *indexes.borrow_mut())),
            direct_awaits: DIRECT_AWAITS.with(|awaits| std::mem::take(&mut *awaits.borrow_mut())),
            ordinary: ORDINARY.with(|functions| std::mem::take(&mut *functions.borrow_mut())),
        }
    }
}

/// What an empty list or map literal becomes a call of, with its type as the type argument.
pub(super) const EMPTY_LITERAL: &str = "__empty_literal";

/// Write one checked decision into its node. An unnamed struct literal gets
/// its struct's name and, from `defaults`, the fields it left out.
fn apply_rewrite(expression: &mut Expr, rewrites: &Rewrites, defaults: &HashMap<String, Vec<(String, Expr)>>) {
    let address = expression as *const Expr as usize;
    if let Some(name) = rewrites.constants.get(&address)
        && let Some(value) = CONSTANTS.with(|constants| constants.borrow().get(name).map(|(_, value)| value.clone()))
    {
        *expression = value;
        return;
    }
    if let Some(ty) = rewrites.empty.get(&address)
        && let Expr::List(_, span) | Expr::Map(_, span) = expression
    {
        *expression = Expr::Call {
            name: EMPTY_LITERAL.into(),
            method: false,
            type_arguments: vec![ty.clone()],
            arguments: Vec::new(),
            span: *span,
        };
        return;
    }
    if let Some(function) = rewrites.direct_awaits.get(&address)
        && let Expr::Call { arguments, .. } = expression
        && let Some(mut call) = arguments.pop()
    {
        if let Expr::Call { name, .. } = unlocated_mut(&mut call) {
            name.clone_from(function);
        }
        *expression = call;
        return;
    }
    if let Some(function) = rewrites.ordinary.get(&address) {
        match (function, &mut *expression) {
            (Some(function), Expr::Name(name)) => name.clone_from(function),
            _ => make_ordinary(expression),
        }
        return;
    }
    if let Expr::Int(_, ty, _) | Expr::Float(_, ty, _) = expression
        && let Some(typed) = rewrites.typed.get(&address)
    {
        ty.clone_from(typed);
    }
    if let Some(enum_name) = rewrites.variants.get(&address) {
        let rewritten = match expression {
            Expr::Call { name, arguments, .. } => Expr::EnumVariant {
                enum_name: enum_name.clone(),
                variant: std::mem::take(name),
                arguments: std::mem::take(arguments),
                called: true,
            },
            Expr::Name(name) => Expr::EnumVariant {
                enum_name: enum_name.clone(),
                variant: std::mem::take(name),
                arguments: Vec::new(),
                called: false,
            },
            _ => return,
        };
        *expression = rewritten;
    }
    if let Some(struct_name) = rewrites.anonymous.get(&address)
        && let Expr::Map(pairs, _) = expression
        && let Some(named) = named_literal(struct_name, std::mem::take(pairs))
    {
        *expression = named;
        let _ = fill_struct_defaults(expression, defaults, &mut Vec::new());
    }
}

/// A call with a callback for each item of a list, which is written as a loop in Xenith.
/// `map`, `filter` and `find` are this for types that the runtime has no quicker way for.
#[derive(PartialEq)]
struct ListCall {
    function: &'static str,
    element: Type,
    /// What the callback gives.
    result: Type,
}

fn remember_list_call(expression: &Expr, function: &'static str, element: &Type, result: &Type) {
    let call = ListCall { function, element: element.clone(), result: result.clone() };
    LIST_CALLS.with(|calls| calls.borrow_mut().insert(expression as *const Expr as usize, call));
}

impl ListCall {
    fn name(&self) -> String {
        format!("__{}_{}_{}", self.function, type_key(&self.element), type_key(&self.result))
    }

    fn source(&self) -> String {
        let element = type_source(&self.element);
        let result = type_source(&self.result);
        let (made, start, step, end) = match self.function {
            "flat_map" => (
                result.clone(),
                "[]",
                "for (__part in __callback(__item)) {\n            __out = append(__out, __part);\n        }",
                "__out",
            ),
            "map" => (format!("list<{result}>"), "[]", "__out = append(__out, __callback(__item));", "__out"),
            "filter" => {
                (format!("list<{element}>"), "[]", "if (__callback(__item)) __out = append(__out, __item);", "__out")
            }
            _ => ("i32".into(), "0", "if (__callback(__item)) return __out;\n        __out = __out + 1;", "-1"),
        };
        if self.function == "reduce" {
            return format!(
                "function {}(__items: list<{element}>, __start: {result}, __callback: fn({result}, {element}) -> {result}) -> {result} {{\n    let mut __out: {result} = __start;\n    for (__item in __items) {{\n        __out = __callback(__out, __item);\n    }}\n    return __out;\n}}\n",
                self.name(),
            );
        }
        format!(
            "function {}(__items: list<{element}>, __callback: fn({element}) -> {result}) -> {made} {{\n    let mut __out: {made} = {start};\n    for (__item in __items) {{\n        {step}\n    }}\n    return {end};\n}}\n",
            self.name(),
        )
    }
}

fn await_all_name(result: &Type) -> String {
    format!("__await_all_{}", type_key(result))
}

/// `await tasks` for a list of them, in Xenith.
fn await_all_source(result: &Type) -> String {
    let result_type = type_source(result);
    format!(
        "function {}(__tasks: list<Task<{result_type}>>) -> list<{result_type}> {{\n    let mut __out: list<{result_type}> = [];\n    for (__task in __tasks) {{\n        __out = append(__out, await __task);\n    }}\n    return __out;\n}}\n",
        await_all_name(result),
    )
}

fn concat_name(element: &Type) -> String {
    format!("__list_concat_{}", type_key(element))
}

/// `left + right` for lists, in Xenith. append copies, so neither operand
/// changes.
fn concat_source(element: &Type) -> String {
    let list = format!("list<{}>", type_source(element));
    format!(
        "function {}(__left: {list}, __right: {list}) -> {list} {{\n    let mut __out: {list} = __left;\n    for (__item in __right) {{\n        __out = append(__out, __item);\n    }}\n    return __out;\n}}\n",
        concat_name(element)
    )
}

fn typed_literal(
    value: &Expr,
    annotation: &Option<Type>,
    names: &HashMap<String, (Type, bool)>,
    signatures: &HashMap<String, FunctionSignature>,
    layouts: &HashMap<String, StructLayout>,
    errors: &mut Vec<Diagnostic>,
) -> Option<Type> {
    match (annotation, unlocated(value)) {
        (Some(annotation), _) if takes_type(value, annotation) => {
            type_literals(value, annotation, errors);
            Some(annotation.clone())
        }
        (Some(Type::List(element)), Expr::List(elements, _)) if elements.is_empty() => {
            Some(Type::List(element.clone()))
        }
        (Some(Type::Map(key, value)), Expr::Map(pairs, _)) if pairs.is_empty() => {
            Some(Type::Map(key.clone(), value.clone()))
        }
        _ => expect_type(value, annotation.as_ref(), names, signatures, layouts, errors),
    }
}

fn check_field_assignment(
    target: &Expr,
    value: &Expr,
    names: &HashMap<String, (Type, bool)>,
    signatures: &HashMap<String, FunctionSignature>,
    layouts: &HashMap<String, StructLayout>,
    errors: &mut Vec<Diagnostic>,
) {
    let expected = expr(target, names, signatures, layouts, errors);
    let span = expression_span(target).or_else(|| expression_span(value));
    let root = place_root(target).expect("the parser only accepts places");
    if names.get(root).is_some_and(|(_, mutable)| !mutable) {
        errors.push(Diagnostic {
            message: format!("immutable binding `{root}`"),
            span,
        });
    }
    let mut place = unlocated(target);
    while let Expr::Field { base, name } = place {
        let base_type = expr(base, names, signatures, layouts, &mut Vec::new());
        if let Some(Type::Named(structure)) = base_type
            && names::is_constant_field(&structure, name)
        {
            errors.push(Diagnostic {
                message: names::constant_field(&structure, name),
                span,
            });
        }
        place = unlocated(base);
    }
    if let Expr::Index { base, .. } = place {
        let base_type = expr(base, names, signatures, layouts, &mut Vec::new());
        if matches!(base_type, Some(Type::Tuple(_))) {
            errors.push(Diagnostic {
                message: "tuple elements cannot be changed".into(),
                span,
            });
        }
    }
    let Some(expected) = expected else { return };
    let actual = expect_type(value, Some(&expected), names, signatures, layouts, errors);
    if actual.as_ref() != Some(&expected) {
        let Expr::Field { name, .. } = unlocated(target) else {
            unreachable!("the target is a field")
        };
        errors.push(Diagnostic {
            message: format!(
                "type mismatch for `{name}`: expected `{}`, found `{}`",
                super::analyzer::display_type(&expected),
                display_optional_type(actual.as_ref()),
            ),
            span: expression_span(value),
        });
    }
}

fn root_name(expression: &Expr) -> Option<&str> {
    match unlocated(expression) {
        Expr::Name(name) => Some(name),
        Expr::Index { base, .. } => root_name(base),
        _ => None,
    }
}

fn collect_expr_names(expression: &Expr, names: &mut HashSet<String>) {
    match unlocated(expression) {
        Expr::Name(name) => {
            names.insert(name.clone());
        }
        Expr::Closure { params, body, .. } => {
            let mut inside = HashSet::new();
            match &**body {
                Expr::Block(statements) => collect_statement_names(statements, &mut inside),
                body => collect_expr_names(body, &mut inside),
            }
            for parameter in params {
                inside.remove(&parameter.name);
            }
            names.extend(inside);
        }
        Expr::Call { name, arguments, .. } => {
            // A closure in a variable.
            names.insert(name.clone());
            for argument in arguments {
                collect_expr_names(argument, names);
            }
        }
        Expr::Tuple(arguments) | Expr::List(arguments, _) => {
            for argument in arguments {
                collect_expr_names(argument, names);
            }
        }
        Expr::Map(pairs, _) => {
            for (key, value) in pairs {
                collect_expr_names(key, names);
                collect_expr_names(value, names);
            }
        }
        Expr::EnumVariant { arguments, .. } => {
            for argument in arguments {
                collect_expr_names(argument, names);
            }
        }
        Expr::Match { subject, arms } => {
            collect_expr_names(subject, names);
            for arm in arms {
                collect_expr_names(&arm.body, names);
            }
        }
        Expr::StructLiteral { fields, .. } => {
            for (_, value) in fields {
                collect_expr_names(value, names);
            }
        }
        Expr::Field { base, .. } => collect_expr_names(base, names),
        Expr::Index { base, index, .. } => {
            collect_expr_names(base, names);
            collect_expr_names(index, names);
        }
        Expr::Conditional { condition, then, otherwise } => {
            collect_expr_names(condition, names);
            collect_expr_names(then, names);
            collect_expr_names(otherwise, names);
        }
        Expr::Neg(value) | Expr::Not(value) => collect_expr_names(value, names),
        Expr::Interpolated(parts, _) => {
            for part in parts {
                if let InterpolationPart::Expr(inner) = part {
                    collect_expr_names(inner, names);
                }
            }
        }
        Expr::Logical(left, _, right)
        | Expr::Compare(left, _, right)
        | Expr::Binary(left, _, right, _) => {
            collect_expr_names(left, names);
            collect_expr_names(right, names);
        }
        _ => {}
    }
}

/// The names that statements use from outside: not those they declare before the use.
fn collect_statement_names(statements: &[Stmt], names: &mut HashSet<String>) {
    let mut declared: HashSet<&String> = HashSet::new();
    for statement in statements {
        let mut used = HashSet::new();
        let nested = |body: &[Stmt], bound: &[&String]| {
            let mut inside = HashSet::new();
            collect_statement_names(body, &mut inside);
            for name in bound {
                inside.remove(*name);
            }
            inside
        };
        match statement {
            Stmt::Stop | Stmt::Skip => {}
            Stmt::Let { value, .. }
            | Stmt::Return(value)
            | Stmt::Expr(value)
            | Stmt::Panic { value, .. } => collect_expr_names(value, &mut used),
            Stmt::Assign { name, value, .. } => {
                used.insert(name.clone());
                collect_expr_names(value, &mut used);
            }
            Stmt::IndexAssign { base, index, value } => {
                for part in [base, index, value] {
                    collect_expr_names(part, &mut used);
                }
            }
            Stmt::FieldAssign { target, value } => {
                collect_expr_names(target, &mut used);
                collect_expr_names(value, &mut used);
            }
            Stmt::While { condition, body } => {
                collect_expr_names(condition, &mut used);
                used.extend(nested(body, &[]));
            }
            Stmt::If { condition, then_body, else_body } => {
                collect_expr_names(condition, &mut used);
                used.extend(nested(then_body, &[]));
                used.extend(nested(else_body, &[]));
            }
            Stmt::For { init, condition, step, body } => {
                let mut inside = nested(body, &[]);
                collect_expr_names(condition, &mut inside);
                collect_statement_names(std::slice::from_ref(step), &mut inside);
                if let Stmt::Let { name, .. } = &**init {
                    inside.remove(name);
                }
                collect_statement_names(std::slice::from_ref(init), &mut used);
                used.extend(inside);
            }
            Stmt::ForIn { names: bindings, iterable, body, .. } => {
                collect_expr_names(iterable, &mut used);
                used.extend(nested(body, &bindings.iter().collect::<Vec<_>>()));
            }
            Stmt::TryCatch { body, binding, catch_body } => {
                used.extend(nested(body, &[]));
                used.extend(nested(catch_body, &[binding]));
            }
        }
        names.extend(used.into_iter().filter(|name| !declared.contains(name)));
        if let Stmt::Let { name, .. } = statement {
            declared.insert(name);
        }
    }
}

/// Checks a closure whose body is a block, like the function it is.
fn check_closure_body(
    closure: &Expr,
    names: HashMap<String, (Type, bool)>,
    signatures: &HashMap<String, FunctionSignature>,
    layouts: &HashMap<String, StructLayout>,
    errors: &mut Vec<Diagnostic>,
) {
    let Expr::Closure { params, result, body, span } = closure else {
        unreachable!("called with a closure")
    };
    let Expr::Block(statements) = &**body else {
        unreachable!("called with a block")
    };
    let function = Function {
        name: "closure".into(),
        file: String::new(),
        source: "".into(),
        span: *span,
        exported: false,
        external: false,
        asynchronous: false,
        type_params: Vec::new(),
        params: params.clone(),
        result: result.clone(),
        body: Vec::new(),
    };
    // What the checker decides about an expression is kept by its address, so these are
    // the closure's own statements, not a copy in the function.
    check_body(&function, statements, names, signatures, layouts, errors);
}

fn constant_arithmetic_overflows(
    left: &Expr,
    operator: char,
    right: &Expr,
    ty: Option<&Type>,
) -> bool {
    let (Expr::Int(left, ..), Expr::Int(right, ..)) = (unlocated(left), unlocated(right)) else {
        return false;
    };
    // What a `u128` above the largest `i128` does is found when the program runs.
    let Some(ty) = ty.filter(|ty| ty.is_integer() && **ty != Type::U128) else {
        return false;
    };
    let fits = |value: i128| literal_fits(value, &Type::I128, ty);
    if !fits(*left) || !fits(*right) {
        return true;
    }
    let result = match operator {
        '+' => left.checked_add(*right),
        '-' => left.checked_sub(*right),
        '*' => left.checked_mul(*right),
        '/' => left.checked_div(*right),
        _ => Some(*left),
    };
    !result.is_some_and(fits)
}

fn constant_negation_overflows(value: &Expr, ty: Option<&Type>) -> bool {
    let Expr::Int(value, ..) = unlocated(value) else {
        return false;
    };
    let Some(ty) = ty.filter(|ty| ty.is_integer() && **ty != Type::U128) else {
        return false;
    };
    !value.checked_neg().is_some_and(|negated| literal_fits(negated, &Type::I128, ty))
}

/// A position written in the source, or none for code the compiler made up, which sits
/// at no position.
fn located(span: Span) -> Option<Span> {
    (span.end > span.start).then_some(span)
}


#[cfg(test)]
mod incremental_tests {
    use super::{check, check_incremental_with_files, check_with_stats};
    use crate::native::syntax;
    use std::path::Path;

    #[test]
    fn incremental_check_rechecks_the_changed_function_only() {
        let original =
            "function helper() -> i64 { return 1i64; }\nfunction main() -> i32 { return 0; }";
        let changed =
            "function helper() -> i64 { return 2i64; }\nfunction main() -> i32 { return 0; }";
        let path = Path::new("main.xen");
        let first_program = syntax::parse(path, original).unwrap();
        let previous = check(&first_program).unwrap();
        let changed_program = syntax::parse(path, changed).unwrap();
        let (_, reused) = check_with_stats(&changed_program, Some(&previous)).unwrap();
        assert_eq!(reused, 1);
    }

    #[test]
    fn checker_type_errors_point_to_the_wrong_argument_and_return_value() {
        let source = concat!(
            "function add(value: i32) -> i32 { return value; }\n",
            "function main() -> i32 { let result: i32 = add(\"not an integer\"); return \"not an integer\"; }",
        );
        let program = syntax::parse(Path::new("main.xen"), source).unwrap();
        let errors = check_incremental_with_files(&program, None).unwrap_err();
        let argument_error = errors
            .iter()
            .find(|error| error.diagnostic.message.starts_with("argument 1 to `add`"))
            .unwrap();
        let argument_span = argument_error.diagnostic.span.unwrap();
        assert_eq!(
            &source[argument_span.start..argument_span.end],
            "\"not an integer\""
        );

        let return_error = errors
            .iter()
            .find(|error| {
                error
                    .diagnostic
                    .message
                    .starts_with("return type mismatch in `main`")
            })
            .unwrap();
        let return_span = return_error.diagnostic.span.unwrap();
        assert_eq!(
            &source[return_span.start..return_span.end],
            "\"not an integer\""
        );
    }
}
