use super::{
    check::{StructLayout, TypedProgram, children_mut},
    checks,
    compile::Compiler,
    error::NativeError,
    interface,
    syntax::{AWAIT, FINISH_TASK, NEW_TASK, RUN_TASK, Expr, Function, InterpolationPart, MatchArm, Span, Stmt, Type, unlocated},
};
use cranelift_codegen::{
    Context,
    ir::{
        AbiParam, AliasRegion, ArgumentPurpose, Block, InstBuilder, MemFlags, Signature, StackSlotData,
        StackSlotKind, TrapCode, Type as ClifType, Value,
        condcodes::{FloatCC, IntCC},
        types,
    },
    settings,
};
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext};
use cranelift_module::{DataDescription, DataId, FuncId, Linkage, Module, default_libcall_names};
use cranelift_object::{ObjectBuilder, ObjectModule};
use std::{
    collections::{HashMap, HashSet},
    fs,
    hash::{Hash, Hasher},
    path::Path,
    process::Command,
    sync::atomic::{AtomicUsize, Ordering},
};

static STRING_ID: AtomicUsize = AtomicUsize::new(0);

/// Stack for the code generation thread. Every nesting level of an expression
/// is a recursive call into `lower`, one match several thousand lines long
/// whose debug-build frame is around 100 KB, so the caller's stack is not a
/// safe place for it: an 8 MB main thread overflowed on a 60-term condition and
/// a 2 MB test thread on a 10-term one. The reservation is virtual; only the
/// pages a compilation touches are ever committed.
const CODEGEN_STACK_BYTES: usize = 256 * 1024 * 1024;

pub fn emit_object(program: &TypedProgram, output: &Path) -> Result<(), NativeError> {
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .name("xenith-codegen".into())
            .stack_size(CODEGEN_STACK_BYTES)
            .spawn_scoped(scope, || emit_object_on_this_thread(program, output))
            .map_err(NativeError::io)?
            .join()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
    })
}

fn emit_object_on_this_thread(program: &TypedProgram, output: &Path) -> Result<(), NativeError> {
    let library = interface::is_library(&program.0);
    let external_numbers: HashMap<String, i64> = interface::externals(&program.0)
        .zip(0..)
        .map(|(function, number)| (function.name.clone(), number))
        .collect();
    let description = library.then(|| {
        interface::describe(program, |ty| {
            let (size, lanes) = return_layout(ty, &program.2);
            let lanes = lanes.into_iter();
            (size, lanes.map(|(lane, offset)| (offset, lane.bytes())).collect())
        })
    });
    let original_results: HashMap<String, Type> = program
        .0
        .functions
        .iter()
        .map(|function| (function.name.clone(), function.result.clone()))
        .collect();
    let mut program = program.clone();
    super::shadow::separate_names(&mut program.0);
    super::mutation::write_back(&mut program);
    let program = &program;
    // Position-independent code: macOS refuses text relocations outright, and
    // Linux toolchains link position-independent executables by default.
    use cranelift_codegen::settings::Configurable;
    let mut flags = settings::builder();
    flags
        .set("is_pic", "true")
        .and_then(|()| flags.set("opt_level", "speed"))
        // Checks the compiler itself, so only its own debug builds need it.
        .and_then(|()| {
            let verify = if cfg!(debug_assertions) { "true" } else { "false" };
            flags.set("enable_verifier", verify)
        })
        .map_err(|e| NativeError::not_implemented(e.to_string()))?;
    let mut isa = cranelift_native::builder()
        .map_err(|e| NativeError::not_implemented(e.to_string()))?;
    // Cranelift signs return addresses on processors that can. C compilers don't unless
    // they are told to, and it makes every call slower. Other processors have no such flag.
    let _ = isa.set("sign_return_address", "false");
    let isa = isa
        .finish(settings::Flags::new(flags))
        .map_err(|e| NativeError::not_implemented(e.to_string()))?;
    let mut module = ObjectModule::new(
        ObjectBuilder::new(isa.clone(), "xenith", default_libcall_names())
            .map_err(|e| NativeError::not_implemented(e.to_string()))?,
    );
    let mut compiler = Compiler::new(isa, CODEGEN_STACK_BYTES);
    ERROR_SOURCES.with(|sources| sources.borrow_mut().clear());
    ERROR_SITES.with(|sites| sites.borrow_mut().clear());
    NEVER_FAIL.with(|functions| functions.borrow_mut().clear());
    DESCRIPTORS.with(|descriptors| descriptors.borrow_mut().clear());
    EMPTY_LISTS.with(|lists| lists.borrow_mut().clear());
    CLOSURES.with(|closures| closures.take());
    let all_functions = &program.0.functions;
    let mut ids = HashMap::new();
    for f in all_functions {
        let id = module
            .declare_function(
                &f.name,
                if f.name == "main" {
                    Linkage::Export
                } else {
                    Linkage::Local
                },
                &signature(&module, f, &program.2),
            )
            .map_err(|e| NativeError::not_implemented(e.to_string()))?;
        ids.insert(f.name.clone(), (id, f.result.clone()));
    }
    FUNCTION_PARAMETERS.with(|parameters| {
        *parameters.borrow_mut() = all_functions
            .iter()
            .map(|f| (f.name.clone(), f.params.iter().map(|param| param.ty.clone()).collect()))
            .collect();
    });
    let mut error_functions = HashMap::new();
    let mut inlined = HashMap::new();
    for f in all_functions {
        let function = error_function(&mut module, &f.source, &f.file, &f.name)?;
        error_functions.insert(f.name.clone(), function);
        // The runtime calls closures, and a library's host its external functions.
        let called = f.name != "main" && !f.name.starts_with("__closure_") && !f.external;
        if let Some(function) = called.then(|| Inlined::new(f)).flatten() {
            inlined.insert(f.name.clone(), std::rc::Rc::new(function));
        }
    }
    ERROR_FUNCTIONS.with(|functions| functions.replace(error_functions));
    // A call to a name that is also a variable somewhere might call what the variable holds.
    let variables = variable_names(all_functions);
    let mut keeping: HashSet<String> =
        ["len", "append", "contains", "range", "echo", "char"]
            .into_iter()
            .chain(super::syntax::NUMBER_TYPES.iter().map(|(name, _)| *name))
            .filter(|name| !variables.contains(*name))
            .map(String::from)
            .collect();
    // Functions can call each other in circles. So all that replace no element themselves
    // are in, until one turns out to call a function that isn't.
    let mut candidates: Vec<(&str, HashSet<String>)> = callees_first(all_functions)
        .into_iter()
        .filter(|f| !f.external && !variables.contains(&f.name))
        .filter_map(|f| Some((f.name.as_str(), calls_if_keeping(&f.body)?)))
        .collect();
    keeping.extend(candidates.iter().map(|(name, _)| name.to_string()));
    loop {
        let before = candidates.len();
        candidates.retain(|(name, calls)| {
            let keeps = calls.is_subset(&keeping);
            if !keeps {
                keeping.remove(*name);
            }
            keeps
        });
        if candidates.len() == before {
            break;
        }
    }
    KEEPING.with(|functions| functions.replace(keeping));
    INLINED.with(|functions| functions.replace(inlined));
    for f in callees_first(all_functions) {
        if let Some(number) = external_numbers.get(&f.name) {
            let result = &original_results[&f.name];
            let context = emit_external(&mut module, f, *number, result, &program.2)?;
            compiler.add(ids[&f.name].0, context);
            continue;
        }
        compiler.add(ids[&f.name].0, emit(&mut module, f, &ids, &program.2, &[]));
    }
    // Closures are found in the functions around them, and can have closures in them.
    while let Some(closure) = CLOSURES.with(|closures| closures.borrow_mut().pending.pop()) {
        let Closure { function, id, captures } = closure;
        compiler.add(id, emit(&mut module, &function, &ids, &program.2, &captures));
    }
    if let Some(description) = description {
        for f in interface::exports(&program.0) {
            let result = &original_results[&f.name];
            let (id, context) = emit_export(&mut module, f, result, &ids, &program.2)?;
            compiler.add(id, context);
        }
        let mut data = DataDescription::new();
        data.define([description.as_bytes(), b"\0"].concat().into());
        module
            .declare_data("xenith_interface", Linkage::Export, false, false)
            .and_then(|id| module.define_data(id, &data))
            .map_err(|e| NativeError::not_implemented(e.to_string()))?;
    }
    compiler.finish(&mut module).map_err(NativeError::not_implemented)?;
    fs::write(
        output,
        module
            .finish()
            .emit()
            .map_err(|e| NativeError::not_implemented(e.to_string()))?,
    )
    .map_err(NativeError::io)
}

/// A function made from a closure. What it captures comes in through its environment.
struct Closure {
    function: Function,
    id: FuncId,
    captures: Vec<(String, Type)>,
}

#[derive(Default)]
struct Closures {
    known: HashMap<String, FuncId>,
    /// Those that are declared, but not compiled yet.
    pending: Vec<Closure>,
}

thread_local! {
    static CLOSURES: std::cell::RefCell<Closures> = std::cell::RefCell::new(Closures::default());
}

/// The function of a closure. The same closure can be lowered more than once, with an
/// inlined function or for different types.
fn closure_function(
    m: &mut ObjectModule,
    expression: &Expr,
    captures: Vec<(String, Type)>,
    layouts: &HashMap<String, StructLayout>,
) -> FuncId {
    let Expr::Closure { params, result, body, span } = expression else {
        unreachable!()
    };
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    format!("{expression:?} {captures:?}").hash(&mut hasher);
    let name = format!("__closure_{:x}", hasher.finish());
    let known = CLOSURES.with(|closures| closures.borrow().known.get(&name).copied());
    known.unwrap_or_else(|| {
        // Errors in the closure are in the file of the function around it.
        let (file, source) = CURRENT_SOURCE.with(|current| current.borrow().clone());
        let function = Function {
            name: name.clone(),
            file,
            source,
            span: *span,
            exported: false,
            external: false,
            asynchronous: false,
            type_params: Vec::new(),
            params: params.clone(),
            result: result.clone(),
            body: match &**body {
                Expr::Block(statements) => statements.clone(),
                value => vec![Stmt::Return(value.clone())],
            },
        };
        let id = m
            .declare_function(&name, Linkage::Local, &signature(m, &function, layouts))
            .expect("closure declaration");
        let error =
            error_function(m, &function.source, &function.file, "closure").expect("closure name");
        ERROR_FUNCTIONS.with(|functions| functions.borrow_mut().insert(name.clone(), error));
        CLOSURES.with(|closures| {
            let mut closures = closures.borrow_mut();
            closures.known.insert(name, id);
            closures.pending.push(Closure { function, id, captures });
        });
        id
    })
}

fn restore_capture_lanes(
    b: &mut FunctionBuilder,
    lanes: &[Value],
    ty: &Type,
    layouts: &HashMap<String, StructLayout>,
) -> Vec<Value> {
    flat(ty, layouts)
        .into_iter()
        .zip(lanes.iter().copied())
        .map(|(lane, value)| match lane {
            lane if lane == types::I8 => b.ins().ireduce(types::I8, value),
            lane if lane == types::I32 => b.ins().ireduce(types::I32, value),
            lane if lane == types::F64 => b.ins().bitcast(types::F64, MemFlags::new(), value),
            _ => value,
        })
        .collect()
}

fn collect_names(expression: &Expr, names: &mut HashSet<String>) {
    match unlocated(expression) {
        Expr::Block(statements) => visit_expressions(statements, &mut |expression| {
            if let Expr::Name(_) | Expr::Call { .. } = expression {
                collect_names(expression, names);
            }
        }),
        Expr::Name(name) => {
            names.insert(name.clone());
        }
        Expr::Interpolated(parts, _) => {
            for part in parts {
                if let InterpolationPart::Expr(inner) = part {
                    collect_names(inner, names);
                }
            }
        }
        Expr::Closure { body, .. } => collect_names(body, names),
        Expr::Call { name, arguments, .. } => {
            // A closure in a variable.
            names.insert(name.clone());
            for argument in arguments {
                collect_names(argument, names);
            }
        }
        Expr::Tuple(arguments) | Expr::List(arguments, _) => {
            for argument in arguments {
                collect_names(argument, names);
            }
        }
        Expr::Map(pairs, _) => {
            for (key, value) in pairs {
                collect_names(key, names);
                collect_names(value, names);
            }
        }
        Expr::EnumVariant { arguments, .. } => {
            for argument in arguments {
                collect_names(argument, names);
            }
        }
        Expr::Match { subject, arms } => {
            collect_names(subject, names);
            for arm in arms {
                collect_names(&arm.body, names);
            }
        }
        Expr::StructLiteral { fields, .. } => {
            for (_, value) in fields {
                collect_names(value, names);
            }
        }
        Expr::Field { base, .. } => collect_names(base, names),
        Expr::Index { base, index, .. } => {
            collect_names(base, names);
            collect_names(index, names);
        }
        Expr::Conditional { condition, then, otherwise } => {
            collect_names(condition, names);
            collect_names(then, names);
            collect_names(otherwise, names);
        }
        Expr::Neg(value) | Expr::Not(value) => collect_names(value, names),
        Expr::Logical(left, _, right)
        | Expr::Compare(left, _, right)
        | Expr::Binary(left, _, right, _) => {
            collect_names(left, names);
            collect_names(right, names);
        }
        _ => {}
    }
}
fn flat(ty: &Type, layouts: &HashMap<String, StructLayout>) -> Vec<cranelift_codegen::ir::Type> {
    match ty {
        Type::I8 | Type::U8 => vec![types::I8],
        Type::I16 | Type::U16 => vec![types::I16],
        Type::I32 | Type::U32 | Type::Char => vec![types::I32],
        Type::I64 | Type::U64 => vec![types::I64],
        // The low half, then the high half.
        Type::I128 | Type::U128 => vec![types::I64, types::I64],
        Type::F32 => vec![types::F32],
        Type::F64 => vec![types::F64],
        Type::Bool => vec![types::I8],
        Type::Null => vec![types::I8],
        Type::String => vec![types::I64, types::I64],
        Type::Bytes | Type::List(_) | Type::Map(_, _) | Type::Task(_) => vec![types::I64],
        Type::Tuple(elements) => elements
            .iter()
            .flat_map(|element| flat(element, layouts))
            .collect(),
        Type::Function(_, _) => vec![types::I64, types::I64],
        Type::Named(n) => layouts[n]
            .fields
            .iter()
            .flat_map(|(_, t)| flat(t, layouts))
            .collect(),
        Type::Generic(_) => panic!("unresolved generic type reached native code generation"),
    }
}

fn indirect_return(ty: &Type, layouts: &HashMap<String, StructLayout>) -> bool {
    flat(ty, layouts).len() > 2 || matches!(ty, Type::String | Type::Named(_))
}

fn return_layout(
    ty: &Type,
    layouts: &HashMap<String, StructLayout>,
) -> (u32, Vec<(ClifType, i32)>) {
    let mut size = 0;
    let mut lanes = Vec::new();
    for lane in flat(ty, layouts) {
        let alignment = lane.bytes().min(8);
        size = (size + alignment - 1) / alignment * alignment;
        lanes.push((lane, size as i32));
        size += lane.bytes();
    }
    (size, lanes)
}

fn signature(m: &ObjectModule, f: &Function, l: &HashMap<String, StructLayout>) -> Signature {
    let mut s = m.make_signature();
    if indirect_return(&f.result, l) {
        s.params.push(AbiParam::special(
            m.target_config().pointer_type(),
            ArgumentPurpose::StructReturn,
        ));
    }
    if f.name != "main" {
        s.params.push(AbiParam::new(types::I64));
    }
    for p in &f.params {
        s.params
            .extend(flat(&p.ty, l).into_iter().map(AbiParam::new));
    }
    if !indirect_return(&f.result, l) {
        s.returns
            .extend(flat(&f.result, l).into_iter().map(AbiParam::new));
    }
    s
}
/// Emits a function that the program which loaded this library provides. It gets a
/// pointer to each argument and one to the place for the result, and owns the lists, maps
/// and texts it is given. The texts it gives back are copied.
fn emit_external(
    m: &mut ObjectModule,
    f: &Function,
    number: i64,
    result: &Type,
    l: &HashMap<String, StructLayout>,
) -> Result<Context, NativeError> {
    let mut c = m.make_context();
    c.func.signature = signature(m, f, l);
    let mut bc = FunctionBuilderContext::new();
    let mut b = FunctionBuilder::new(&mut c.func, &mut bc);
    let block = b.create_block();
    b.append_block_params_for_function_params(block);
    b.switch_to_block(block);
    b.seal_block(block);
    ERROR_SITES.with(|sites| sites.borrow_mut().clear());
    let function = error_function(m, &f.source, &f.file, &f.name)?;
    ERROR_FUNCTION.with(|current| current.set(Some(function)));
    locate_errors(f.span);
    let incoming = b.block_params(block).to_vec();
    let return_area = indirect_return(&f.result, l).then(|| incoming[0]);
    FUNCTION_EXIT.with(|exit| {
        *exit.borrow_mut() = Some(FunctionExit {
            is_main: false,
            return_area,
            result: f.result.clone(),
            inlined: None,
            replaces: None,
        })
    });
    let slot = |b: &mut FunctionBuilder, size: u32| {
        let data = StackSlotData::new(StackSlotKind::ExplicitSlot, size.max(8), 3);
        let slot = b.create_sized_stack_slot(data);
        b.ins().stack_addr(types::I64, slot, 0)
    };
    let mut lanes = incoming[usize::from(return_area.is_some()) + 1..].iter();
    let arguments = slot(&mut b, f.params.len() as u32 * 8);
    let mut changed = Vec::new();
    for (index, parameter) in f.params.iter().enumerate() {
        let (size, layout) = return_layout(&parameter.ty, l);
        let place = slot(&mut b, size);
        for (_, offset) in &layout {
            let value = *lanes.next().expect("a value for each lane");
            b.ins().store(MemFlags::new(), value, place, *offset);
        }
        b.ins().store(MemFlags::new(), place, arguments, index as i32 * 8);
        if parameter.mutable {
            let before = holds_text(&parameter.ty, l).then(|| {
                let before = slot(&mut b, size);
                copy_lanes(&mut b, place, before, &layout);
                before
            });
            changed.push((place, layout, before, &parameter.ty));
        }
    }
    let (size, layout) = return_layout(result, l);
    let place = slot(&mut b, size);
    for (ty, offset) in &layout {
        let zero = zero_lane(&mut b, *ty);
        b.ins().store(MemFlags::new(), zero, place, *offset);
    }
    let number = b.ins().iconst(types::I64, number);
    runtime_call(
        &mut b,
        m,
        "xenith_host_call",
        vec![AbiParam::new(types::I64); 3],
        vec![],
        &[number, arguments, place],
    );
    emit_error_check(&mut b, &HashMap::new(), None, m, l);
    let mut results = Vec::new();
    if *result != Type::Null {
        results.push((place, layout, None, result));
    }
    results.extend(changed);
    for (place, _, before, ty) in &results {
        if holds_text(ty, l) {
            let before = before.unwrap_or_else(|| b.ins().iconst(types::I64, 0));
            adopt_texts(&mut b, m, *place, before, ty, l);
        }
    }
    emit_error_check(&mut b, &HashMap::new(), None, m, l);
    let values: Vec<Value> = if f.result == Type::Null {
        vec![zero_lane(&mut b, flat(&Type::Null, l)[0])]
    } else {
        results
            .into_iter()
            .flat_map(|(place, layout, _, _)| layout.into_iter().map(move |lane| (place, lane)))
            .map(|(place, (ty, offset))| b.ins().load(ty, MemFlags::new(), place, offset))
            .collect()
    };
    if let Some(area) = return_area {
        for (value, (_, offset)) in values.into_iter().zip(return_layout(&f.result, l).1) {
            b.ins().store(MemFlags::new(), value, area, offset);
        }
        b.ins().return_(&[]);
    } else {
        b.ins().return_(&values);
    }
    FUNCTION_EXIT.with(|exit| exit.borrow_mut().take());
    b.finalize();
    Ok(c)
}

fn holds_text(ty: &Type, layouts: &HashMap<String, StructLayout>) -> bool {
    fn any(references: &[Reference]) -> bool {
        references.iter().any(|reference| match reference {
            Reference::Text(_) => true,
            Reference::Object(_) => false,
            Reference::Tagged(_, _, held) => any(held),
        })
    }
    any(&references(ty, layouts))
}

fn copy_lanes(b: &mut FunctionBuilder, from: Value, to: Value, lanes: &[(ClifType, i32)]) {
    for (ty, offset) in lanes {
        let value = b.ins().load(*ty, MemFlags::new(), from, *offset);
        b.ins().store(MemFlags::new(), value, to, *offset);
    }
}

/// Copies the texts in a value that comes from a library's host, which can be anywhere in
/// memory, except for those that the value `before` has too.
fn adopt_texts(
    b: &mut FunctionBuilder,
    m: &mut ObjectModule,
    place: Value,
    before: Value,
    ty: &Type,
    layouts: &HashMap<String, StructLayout>,
) {
    let descriptor = type_descriptor(b, m, ty, layouts);
    let _ = runtime_call(
        b,
        m,
        "xenith_adopt_texts",
        vec![AbiParam::new(types::I64); 3],
        vec![],
        &[place, before, descriptor],
    );
}

/// Emits `int64_t xenith_export_name(int64_t count, void **arguments, const int64_t
/// *strides, void *result)`, which other programs can call. It runs the function `count`
/// times, moving on by each argument's stride, and writes `mut` parameters back in place.
/// It returns how often the function ran without an error.
fn emit_export(
    m: &mut ObjectModule,
    f: &Function,
    result: &Type,
    ids: &HashMap<String, (FuncId, Type)>,
    l: &HashMap<String, StructLayout>,
) -> Result<(FuncId, Context), NativeError> {
    let mut c = m.make_context();
    c.func.signature.params = vec![AbiParam::new(types::I64); 4];
    c.func.signature.returns = vec![AbiParam::new(types::I64)];
    c.func.signature.call_conv = m.target_config().default_call_conv;
    let id = m
        .declare_function(&interface::export_symbol(&f.name), Linkage::Export, &c.func.signature)
        .map_err(|e| NativeError::not_implemented(e.to_string()))?;
    let mut bc = FunctionBuilderContext::new();
    let mut b = FunctionBuilder::new(&mut c.func, &mut bc);
    let [entry, header, body, failed, next, done] = std::array::from_fn(|_| b.create_block());
    b.append_block_params_for_function_params(entry);
    b.switch_to_block(entry);
    let [count, arguments, strides, result_place] =
        std::array::from_fn(|index| b.block_params(entry)[index]);
    let load = |b: &mut FunctionBuilder, from: Value, index: usize| {
        b.ins().load(types::I64, MemFlags::new(), from, index as i32 * 8)
    };
    let mut start = vec![b.ins().iconst(types::I64, 0)];
    let mut steps = vec![b.ins().iconst(types::I64, 1)];
    for index in 0..f.params.len() {
        start.push(load(&mut b, arguments, index));
        steps.push(load(&mut b, strides, index));
    }
    for _ in &start {
        b.append_block_param(header, types::I64);
    }
    b.ins().jump(header, &start);

    b.switch_to_block(header);
    let current = b.block_params(header).to_vec();
    let more = b.ins().icmp(IntCC::SignedLessThan, current[0], count);
    b.ins().brif(more, body, &[], done, &[]);

    b.switch_to_block(body);
    let mut values = vec![b.ins().iconst(types::I64, 0)];
    let mut old = Vec::new();
    for (parameter, place) in f.params.iter().zip(&current[1..]) {
        let (size, layout) = return_layout(&parameter.ty, l);
        // The function gets its own copies of the host's texts.
        let passed = if holds_text(&parameter.ty, l) {
            let slot = StackSlotData::new(StackSlotKind::ExplicitSlot, size, 3);
            let slot = b.create_sized_stack_slot(slot);
            let copy = b.ins().stack_addr(types::I64, slot, 0);
            copy_lanes(&mut b, *place, copy, &layout);
            let none = b.ins().iconst(types::I64, 0);
            adopt_texts(&mut b, m, copy, none, &parameter.ty, l);
            copy
        } else {
            *place
        };
        let lanes: Vec<Value> = layout
            .into_iter()
            .map(|(ty, offset)| b.ins().load(ty, MemFlags::new(), passed, offset))
            .collect();
        // The function releases its parameters.
        let held = references(&parameter.ty, l);
        adjust_references(&mut b, &lanes, &held, true, Which::Objects, m);
        values.extend(&lanes);
        if parameter.mutable {
            // These have to exist until they are compared with what comes back.
            adjust_references(&mut b, &lanes, &held, true, Which::Texts, m);
            old.push((*place, passed, lanes, &parameter.ty));
        }
    }
    let returned = return_layout(&f.result, l);
    let area = indirect_return(&f.result, l).then(|| {
        let data = StackSlotData::new(StackSlotKind::ExplicitSlot, returned.0, 3);
        let slot = b.create_sized_stack_slot(data);
        let area = b.ins().stack_addr(types::I64, slot, 0);
        values.insert(0, area);
        area
    });
    let callee = m.declare_func_in_func(ids[&f.name].0, b.func);
    let call = b.ins().call(callee, &values);
    let direct = b.inst_results(call).to_vec();
    let error = runtime_data(&mut b, m, "xenith_error");
    let pending = b.ins().load(types::I8, MemFlags::new(), error, 0);
    b.set_cold_block(failed);
    b.ins().brif(pending, failed, &[], next, &[]);

    b.switch_to_block(failed);
    for (_, _, lanes, ty) in &old {
        adjust_references(&mut b, lanes, &references(ty, l), false, Which::Texts, m);
    }
    b.ins().return_(&[current[0]]);

    b.switch_to_block(next);
    let mut values = match area {
        Some(area) => returned
            .1
            .into_iter()
            .map(|(ty, offset)| b.ins().load(ty, MemFlags::new(), area, offset))
            .collect(),
        None => direct,
    }
    .into_iter();
    if *result != Type::Null {
        for (_, offset) in return_layout(result, l).1 {
            let value = values.next().expect("a value for each lane");
            b.ins().store(MemFlags::new(), value, result_place, offset);
        }
    }
    for (place, passed, lanes, ty) in old {
        adjust_references(&mut b, &lanes, &references(ty, l), false, Which::Objects, m);
        let (size, layout) = return_layout(ty, l);
        let texts = holds_text(ty, l);
        let returned = if texts {
            let slot = StackSlotData::new(StackSlotKind::ExplicitSlot, size, 3);
            let slot = b.create_sized_stack_slot(slot);
            b.ins().stack_addr(types::I64, slot, 0)
        } else {
            place
        };
        for (_, offset) in &layout {
            let value = values.next().expect("a value for each lane");
            b.ins().store(MemFlags::new(), value, returned, *offset);
        }
        if texts {
            // The host keeps its own texts where the function didn't change them.
            let descriptor = type_descriptor(&mut b, m, ty, l);
            let _ = runtime_call(
                &mut b,
                m,
                "xenith_return_texts",
                vec![AbiParam::new(types::I64); 4],
                vec![],
                &[returned, passed, place, descriptor],
            );
            copy_lanes(&mut b, returned, place, &layout);
            adjust_references(&mut b, &lanes, &references(ty, l), false, Which::Texts, m);
        }
    }
    let after: Vec<Value> = current
        .iter()
        .zip(&steps)
        .map(|(value, step)| b.ins().iadd(*value, *step))
        .collect();
    b.ins().jump(header, &after);

    b.switch_to_block(done);
    b.ins().return_(&[count]);
    b.seal_all_blocks();
    b.finalize();
    Ok((id, c))
}

fn emit(
    m: &mut ObjectModule,
    f: &Function,
    ids: &HashMap<String, (FuncId, Type)>,
    l: &HashMap<String, StructLayout>,
    captures: &[(String, Type)],
) -> Context {
    let mut c = m.make_context();
    c.func.signature = signature(m, f, l);
    let mut bc = FunctionBuilderContext::new();
    {
        let mut b = FunctionBuilder::new(&mut c.func, &mut bc);
        debug_assert!(
            !inside_try(),
            "a try target leaked out of the previous function"
        );
        let block = b.create_block();
        b.append_block_params_for_function_params(block);
        b.switch_to_block(block);
        b.seal_block(block);
        ERROR_FUNCTION.with(|current| current.set(error_function_of(&f.name)));
        CURRENT_SOURCE.with(|current| current.replace((f.file.clone(), f.source.clone())));
        locate_errors(f.span);
        let incoming = b.block_params(block).to_vec();
        let return_area = indirect_return(&f.result, l).then(|| incoming[0]);
        FUNCTION_EXIT.with(|exit| {
            *exit.borrow_mut() = Some(FunctionExit {
                is_main: f.name == "main",
                return_area,
                result: f.result.clone(),
                inlined: None,
                replaces: None,
            })
        });
        CAN_FAIL.with(|can| can.set(false));
        UNCHECKED_RAISES.with(|raises| raises.set(0));
        INLINING.with(|inlining| inlining.replace((vec![f.name.clone()], 0)));
        let mut at = usize::from(return_area.is_some());
        let mut vals = HashMap::new();
        let env = if f.name != "main" {
            let value = incoming[at];
            at += 1;
            if f.name.starts_with("__closure_") {
                Some(value)
            } else {
                None
            }
        } else {
            None
        };
        if let Some(env) = env {
            let mut slot_index = 0;
            for (name, ty) in captures {
                let width = flat(ty, l).len();
                let mut lanes = Vec::new();
                for _ in 0..width {
                    let raw = b.ins().load(types::I64, MemFlags::trusted(), env, slot_index * 8);
                    lanes.push(raw);
                    slot_index += 1;
                }
                let values = restore_capture_lanes(&mut b, &lanes, ty, l);
                // The closure keeps its captures for the next call, but returning
                // releases every local.
                adjust_managed_value(&mut b, &values, ty, true, m, l);
                vals.insert(name.clone(), (values, ty.clone()));
            }
        }
        for p in &f.params {
            let n = flat(&p.ty, l).len();
            vals.insert(
                p.name.clone(),
                (incoming[at..at + n].to_vec(), p.ty.clone()),
            );
            at += n;
        }
        let mut loops = Vec::new();
        for s in &f.body {
            let raises = unchecked_raises();
            match s {
                Stmt::Stop | Stmt::Skip => {
                    unreachable!("loop control is checked before native lowering")
                }
                Stmt::While { condition, body } => {
                    if lower_while(
                        &mut b,
                        condition,
                        body,
                        &mut vals,
                        ids,
                        m,
                        l,
                        return_area,
                        &mut loops,
                        &HashSet::new(),
                        None,
                    ) == LowerFlow::Returns
                    {
                        break;
                    }
                }
                Stmt::For {
                    init,
                    condition,
                    step,
                    body,
                } => {
                    let _ = lower_for(
                        &mut b,
                        init,
                        condition,
                        &mut vals,
                        ids,
                        m,
                        l,
                        return_area,
                        &mut loops,
                        &HashSet::new(),
                        step,
                        body,
                    );
                }
                Stmt::ForIn {
                    names,
                    iterable,
                    body,
                    ..
                } => {
                    let _ = lower_for_in(
                        &mut b,
                        names,
                        iterable,
                        body,
                        &mut vals,
                        ids,
                        m,
                        l,
                        return_area,
                        &mut loops,
                        &HashSet::new(),
                    );
                }
                Stmt::If {
                    condition,
                    then_body,
                    else_body,
                } => {
                    if lower_if(
                        &mut b,
                        condition,
                        then_body,
                        else_body,
                        &mut vals,
                        ids,
                        m,
                        l,
                        return_area,
                        &mut loops,
                        &HashSet::new(),
                    ) == LowerFlow::Returns
                    {
                        break;
                    }
                }
                Stmt::Let {
                    name, ty, value, ..
                } => {
                    let v = lower_binding(&mut b, value, ty.as_ref(), &vals, ids, m, l);
                    emit_retain_borrowed(&mut b, value, &v.0, &v.1, m, l);
                    vals.insert(name.clone(), v);
                }
                Stmt::Assign { name, value, .. } if appends_to(name, value, ids) => {
                    let v = lower_append(&mut b, value, true, &vals, ids, m, l);
                    vals.insert(name.clone(), v);
                }
                Stmt::Assign { name, value, .. } if extends_text(name, value, &vals) => {
                    let v = lower_text_append(&mut b, value, &vals, ids, m, l);
                    vals.insert(name.clone(), v);
                }
                Stmt::Assign { name, value, .. } => {
                    let v = lower_replacement(&mut b, value, &vals[name], &vals, ids, m, l);
                    vals.insert(name.clone(), v);
                }
                Stmt::IndexAssign { base, index, value } => {
                    lower_index_assignment(&mut b, base, index, value, &vals, ids, m, l)
                }
                Stmt::FieldAssign { target, value } => {
                    if let Some((name, lanes)) =
                        lower_field_assignment(&mut b, target, value, &vals, ids, m, l)
                    {
                        vals.get_mut(&name).expect("checked name").0 = lanes;
                    }
                }
                Stmt::Expr(value) => {
                    let lowered = lower(&mut b, value, &vals, ids, m, l);
                    if is_owned(value) {
                        emit_release_one(&mut b, &lowered.0, &lowered.1, m, l);
                    }
                }
                Stmt::Panic { value, span } => {
                    emit_panic(&mut b, value, &vals, ids, m, l, *span);
                    break;
                }
                Stmt::TryCatch {
                    body,
                    binding,
                    catch_body,
                } => {
                    let flow = lower_try_catch(
                        &mut b,
                        body,
                        binding,
                        catch_body,
                        &mut vals,
                        ids,
                        m,
                        l,
                        return_area,
                        &mut loops,
                        &HashSet::new(),
                    );
                    if flow != LowerFlow::FallsThrough {
                        break;
                    }
                }
                Stmt::Return(v) => {
                    emit_return_checked(&mut b, v, &vals, ids, m, l, return_area);
                    break;
                }
            }
            emit_needed_error_check(&mut b, &vals, raises, m, l);
        }
        FUNCTION_EXIT.with(|exit| exit.borrow_mut().take());
        b.finalize();
    }
    if !CAN_FAIL.with(|can| can.get()) {
        NEVER_FAIL.with(|functions| functions.borrow_mut().insert(f.name.clone()));
    }
    c
}
type Values = HashMap<String, (Vec<Value>, Type)>;

// Errors are located when they happen, not before. Every place that can raise
// has a constant `XenithErrorSite` in the program's data, and the generated code
// only points the runtime at it. The runtime works out the line and column if an
// error is raised.

thread_local! {
    /// The source and file data of each module in the object, by file name.
    static ERROR_SOURCES: std::cell::RefCell<HashMap<String, (DataId, DataId)>> =
        std::cell::RefCell::new(HashMap::new());
    /// The `XenithErrorFunction` of the function being lowered.
    static ERROR_FUNCTION: std::cell::Cell<Option<DataId>> = const { std::cell::Cell::new(None) };
    /// The file and source of the function being lowered.
    static CURRENT_SOURCE: std::cell::RefCell<(String, std::sync::Arc<str>)> =
        std::cell::RefCell::new((String::new(), "".into()));
    /// The `XenithErrorSite`s in the object, by function and offset.
    static ERROR_SITES: std::cell::RefCell<HashMap<(DataId, usize), DataId>> =
        std::cell::RefCell::new(HashMap::new());
    /// The `XenithErrorFunction`s of all functions, by name.
    static ERROR_FUNCTIONS: std::cell::RefCell<HashMap<String, DataId>> =
        std::cell::RefCell::new(HashMap::new());
    /// The functions compiled so far that never leave an error behind. Their callers
    /// don't check for one.
    static NEVER_FAIL: std::cell::RefCell<HashSet<String>> =
        std::cell::RefCell::new(HashSet::new());
    /// Whether the function being lowered can raise an error.
    static CAN_FAIL: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// The source offset that an error raised by the code being lowered has.
    static ERROR_OFFSET: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// How many operations that can raise were lowered without a check after them.
    static UNCHECKED_RAISES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Errors raised from here on belong to `span`. `lower` restores the previous
/// location, so an operand doesn't affect the location of its operator.
fn locate_errors(span: Span) {
    // Statements the compiler writes itself have no location of their own.
    if span.end > 0 {
        ERROR_OFFSET.with(|offset| offset.set(span.start));
    }
}

fn note_raise() {
    CAN_FAIL.with(|can| can.set(true));
    UNCHECKED_RAISES.with(|raises| raises.set(raises.get() + 1));
}

fn constant_data(
    m: &mut ObjectModule,
    kind: &str,
    define: impl FnOnce(&mut ObjectModule, &mut DataDescription),
) -> Result<DataId, NativeError> {
    let name = format!("xenith_{kind}_{}", STRING_ID.fetch_add(1, Ordering::Relaxed));
    let id = m
        .declare_data(&name, Linkage::Local, false, false)
        .map_err(|e| NativeError::not_implemented(e.to_string()))?;
    let mut data = DataDescription::new();
    define(m, &mut data);
    m.define_data(id, &data)
        .map_err(|e| NativeError::not_implemented(e.to_string()))?;
    Ok(id)
}

/// Writes a `XenithErrorFunction`: the source, file and function name, each as a
/// pointer and a length.
fn error_function(
    m: &mut ObjectModule,
    source: &str,
    file: &str,
    name: &str,
) -> Result<DataId, NativeError> {
    let text = |m: &mut ObjectModule, kind: &str, text: &str| {
        // An object file can't hold empty data.
        let bytes = if text.is_empty() { "\0" } else { text };
        constant_data(m, kind, |_, data| data.define(bytes.as_bytes().into()))
    };
    let known = ERROR_SOURCES.with(|sources| sources.borrow().get(file).copied());
    let (source_data, file_data) = match known {
        Some(known) => known,
        None => {
            let data = (text(m, "source", source)?, text(m, "file", file)?);
            ERROR_SOURCES.with(|sources| sources.borrow_mut().insert(file.into(), data));
            data
        }
    };
    let name = super::names::display(name);
    let name_data = text(m, "function", &name)?;
    constant_data(m, "error_function", |m, data| {
        let mut bytes = [0; 48];
        for (index, length) in [source.len(), file.len(), name.len()].into_iter().enumerate() {
            bytes[index * 16 + 8..][..8].copy_from_slice(&(length as u64).to_ne_bytes());
        }
        data.define(bytes.into());
        data.set_align(8);
        for (index, text) in [source_data, file_data, name_data].into_iter().enumerate() {
            let text = m.declare_data_in_data(text, data);
            data.write_data_addr(index as u32 * 16, text, 0);
        }
    })
}

/// Whether check.rs wrote this function for `deserialize` or `fields_decode`. An error in one happens where the
/// program called that, not in source that nobody can see.
fn is_decoder(name: &str) -> bool {
    ["__json_decode_", "__json_read_", "__fields_decode_"].iter().any(|start| name.starts_with(start))
}

/// What errors in a function report as their place, unless its caller has said that.
fn error_function_of(name: &str) -> Option<DataId> {
    (!is_decoder(name)).then(|| ERROR_FUNCTIONS.with(|functions| functions.borrow()[name]))
}

/// Tells the runtime where the next error happens, if there is one.
fn emit_error_site(b: &mut FunctionBuilder, m: &mut ObjectModule) {
    let Some(function) = ERROR_FUNCTION.with(|function| function.get()) else {
        return;
    };
    let offset = ERROR_OFFSET.with(|offset| offset.get());
    let known = ERROR_SITES.with(|sites| sites.borrow().get(&(function, offset)).copied());
    let site = known.unwrap_or_else(|| {
        let site = constant_data(m, "error_site", |m, data| {
            let mut bytes = [0; 16];
            bytes[8..].copy_from_slice(&(offset as u64).to_ne_bytes());
            data.define(bytes.into());
            data.set_align(8);
            let function = m.declare_data_in_data(function, data);
            data.write_data_addr(0, function, 0);
        })
        .expect("error site definition");
        ERROR_SITES.with(|sites| sites.borrow_mut().insert((function, offset), site));
        site
    });
    let pointer = m.target_config().pointer_type();
    let site = m.declare_data_in_func(site, b.func);
    let site = b.ins().symbol_value(pointer, site);
    let current = runtime_data(b, m, "xenith_error_site");
    b.ins().store(own_flags(), site, current, 0);
}

/// Whether `name = value` adds to the end of the same list.
fn appends_to(name: &str, value: &Expr, ids: &HashMap<String, (FuncId, Type)>) -> bool {
    matches!(
        unlocated(value),
        Expr::Call { name: function, arguments, .. }
            if function == "append" && !ids.contains_key(function)
                && matches!(unlocated(&arguments[0]), Expr::Name(list) if list == name)
    )
}

/// Lowers a call to `append`. With `replaces`, the result takes the place of the
/// list, which then only needs to be copied if something else still uses it.
fn lower_append(
    b: &mut FunctionBuilder,
    call: &Expr,
    replaces: bool,
    v: &Values,
    ids: &HashMap<String, (FuncId, Type)>,
    m: &mut ObjectModule,
    l: &HashMap<String, StructLayout>,
) -> (Vec<Value>, Type) {
    let Expr::Call {
        arguments, span, ..
    } = unlocated(call)
    else {
        unreachable!()
    };
    let operands = held();
    let (list, Type::List(element)) = lower_operand(b, &arguments[0], v, ids, m, l) else {
        unreachable!()
    };
    let (value, _) = lower_operand(b, &arguments[1], v, ids, m, l);
    locate_errors(*span);
    let (width, lanes) = return_layout(&element, l);
    // A list that nothing else uses, and that has room, takes the element in place.
    let done = replaces.then(|| {
        let [fast, slow, done] = std::array::from_fn(|_| b.create_block());
        b.append_block_param(done, types::I64);
        b.set_cold_block(slow);
        let length = list_length(b, list[0]);
        let header = |field: i64| (field - TEXT_HEADER) as i32;
        let count = b.ins().load(types::I64, own_flags(), list[0], header(8));
        let capacity = b.ins().load(types::I64, own_flags(), list[0], header(24));
        let is_only = b.ins().icmp_imm(IntCC::Equal, count, 1);
        let has_room = b.ins().icmp(IntCC::SignedLessThan, length, capacity);
        let in_place = b.ins().band(is_only, has_room);
        b.ins().brif(in_place, fast, &[], slow, &[]);
        b.switch_to_block(fast);
        b.seal_block(fast);
        let offset = b.ins().imul_imm(length, i64::from(width));
        let place = b.ins().iadd(list[0], offset);
        for (item, (_, offset)) in value.iter().copied().zip(&lanes) {
            b.ins().store(MemFlags::new(), item, place, LIST_DATA as i32 + *offset);
        }
        emit_retain_borrowed(b, &arguments[1], &value, &element, m, l);
        // The list has this length under the pointer value that `done` gives it.
        let longer = b.ins().iadd_imm(length, 1);
        b.ins().store(checks::length_flags(), longer, list[0], 0);
        b.ins().jump(done, &[list[0]]);
        b.switch_to_block(slow);
        b.seal_block(slow);
        done
    });
    let slot = b.create_sized_stack_slot(StackSlotData::new(
        StackSlotKind::ExplicitSlot,
        width,
        3,
    ));
    let pointer = b
        .ins()
        .stack_addr(m.target_config().pointer_type(), slot, 0);
    for (item, (_, offset)) in value.iter().copied().zip(lanes) {
        b.ins().store(MemFlags::new(), item, pointer, offset);
    }
    let width_value = b.ins().iconst(types::I64, width as i64);
    let descriptor = type_descriptor(b, m, &element, l);
    let raises = unchecked_raises();
    let mut result = runtime_call(
        b,
        m,
        if replaces {
            "xenith_list_push"
        } else {
            "xenith_list_append"
        },
        vec![AbiParam::new(types::I64); 4],
        vec![AbiParam::new(types::I64)],
        &[list[0], width_value, pointer, descriptor],
    );
    if let Some(done) = done {
        // Only this path can fail. The variable then still has its list.
        emit_error_check(b, v, None, m, l);
        UNCHECKED_RAISES.with(|unchecked| unchecked.set(raises));
        release_operands(b, operands, m, l);
        b.ins().jump(done, &result);
        b.switch_to_block(done);
        b.seal_block(done);
        result = b.block_params(done).to_vec();
    } else {
        release_operands(b, operands, m, l);
    }
    (result, Type::List(element))
}

/// The operands of `a + b + c`, from left to right.
fn sum_operands(value: &Expr) -> Vec<&Expr> {
    let mut operands = Vec::new();
    let mut rest = unlocated(value);
    while let Expr::Binary(left, '+', right, _) = rest {
        operands.push(&**right);
        rest = unlocated(left);
    }
    operands.push(rest);
    operands.reverse();
    operands
}

/// Whether `name = value` adds to the end of the same text, as in `name = name + "a" + b`.
fn extends_text(name: &str, value: &Expr, values: &Values) -> bool {
    let operands = sum_operands(value);
    operands.len() > 1
        && matches!(operands[0], Expr::Name(text) if text == name)
        && values.get(name).is_some_and(|(_, ty)| *ty == Type::String)
}

/// Stores the pointer and length of each text next to each other, and gives where that is.
fn store_pieces(b: &mut FunctionBuilder, pieces: &[Vec<Value>]) -> Value {
    let size = (pieces.len() as u32 * 16).max(16);
    let slot = b.create_sized_stack_slot(StackSlotData::new(StackSlotKind::ExplicitSlot, size, 3));
    let place = b.ins().stack_addr(types::I64, slot, 0);
    for (index, piece) in pieces.iter().enumerate() {
        let offset = index as i32 * 16;
        b.ins().store(MemFlags::new(), piece[0], place, offset);
        b.ins().store(MemFlags::new(), piece[1], place, offset + 8);
    }
    place
}

/// One text out of several.
fn join_pieces(b: &mut FunctionBuilder, pieces: &[Vec<Value>], m: &mut ObjectModule) -> Vec<Value> {
    let place = store_pieces(b, pieces);
    let count = b.ins().iconst(types::I64, pieces.len() as i64);
    let out = b.create_sized_stack_slot(StackSlotData::new(StackSlotKind::ExplicitSlot, 16, 3));
    let [pointer, length] = [0, 8].map(|offset| b.ins().stack_addr(types::I64, out, offset));
    runtime_call(
        b,
        m,
        "xenith_string_join",
        vec![AbiParam::new(types::I64); 4],
        vec![],
        &[place, count, pointer, length],
    );
    [pointer, length].map(|lane| b.ins().load(types::I64, MemFlags::new(), lane, 0)).to_vec()
}

/// Lowers `name = name + a + b`. The text only needs to be copied if something else still
/// uses it, or if it has no room. If there is an error, the variable keeps what it had.
fn lower_text_append(
    b: &mut FunctionBuilder,
    value: &Expr,
    v: &Values,
    ids: &HashMap<String, (FuncId, Type)>,
    m: &mut ObjectModule,
    l: &HashMap<String, StructLayout>,
) -> (Vec<Value>, Type) {
    let operands = held();
    let pieces: Vec<_> =
        sum_operands(value).into_iter().map(|part| lower_operand(b, part, v, ids, m, l).0).collect();
    // The runtime puts the new text in the place of the first piece.
    let place = store_pieces(b, &pieces);
    let count = b.ins().iconst(types::I64, pieces.len() as i64);
    let parameters = vec![AbiParam::new(types::I64); 2];
    runtime_call(b, m, "xenith_string_append", parameters, vec![], &[place, count]);
    let lanes = [0, 8].map(|offset| b.ins().load(types::I64, MemFlags::new(), place, offset));
    release_operands(b, operands, m, l);
    (lanes.to_vec(), Type::String)
}

/// The address of a global variable in the runtime.
fn runtime_data(b: &mut FunctionBuilder, m: &mut ObjectModule, name: &str) -> Value {
    let data = m
        .declare_data(name, Linkage::Import, true, false)
        .expect("runtime data declaration");
    let data = m.declare_data_in_func(data, b.func);
    b.ins().symbol_value(m.target_config().pointer_type(), data)
}

thread_local! {
    /// The parameter types of each function being compiled, for lowering a
    /// function named as a value, as in `map(items, describe)`, to the full
    /// callback type that `map`, `filter` and calls through it rely on.
    static FUNCTION_PARAMETERS: std::cell::RefCell<HashMap<String, Vec<Type>>> =
        std::cell::RefCell::new(HashMap::new());
}

thread_local! {
    /// Values that the statement being lowered owns, but that no variable has.
    static IN_FLIGHT: std::cell::RefCell<Vec<(Vec<Value>, Type)>> = const { std::cell::RefCell::new(Vec::new()) };
}

thread_local! {
    /// The functions that calls can be replaced by.
    static INLINED: std::cell::RefCell<HashMap<String, std::rc::Rc<Inlined>>> =
        std::cell::RefCell::new(HashMap::new());
    /// The function being lowered with those inlined around the current place, and the
    /// weight of everything inlined into it so far.
    static INLINING: std::cell::RefCell<(Vec<String>, usize)> = const { std::cell::RefCell::new((Vec::new(), 0)) };
    /// The functions, also built-in ones, that never replace an element of a list or map.
    static KEEPING: std::cell::RefCell<HashSet<String>> = std::cell::RefCell::new(HashSet::new());
    /// Variables whose value something else keeps for as long as they exist: parameters of
    /// the function being inlined, by a variable of the caller, and loop variables, by the
    /// list.
    static BORROWED: std::cell::RefCell<HashSet<String>> = std::cell::RefCell::new(HashSet::new());
    /// Whether the code being lowered only runs after an error, and should be small.
    static COLD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// A function that is small enough to put in the place of a call.
struct Inlined {
    params: Vec<(String, Type)>,
    /// The parameters that the body assigns.
    assigned: Vec<String>,
    result: Type,
    body: Vec<Stmt>,
    span: Span,
    /// The file it is in, and what is written there.
    source: (String, std::sync::Arc<str>),
    weight: usize,
}

/// The most that a function can weigh to be inlined, in expressions and statements. Higher
/// limits made no benchmark faster, and builds of large programs several times slower.
const INLINE_WEIGHT: usize = 30;
/// The most that is inlined into one function.
const INLINE_TOTAL: usize = 1500;
const INLINE_DEPTH: usize = 3;

impl Inlined {
    fn new(f: &Function) -> Option<Self> {
        let weight = weight(&f.body);
        if weight > INLINE_WEIGHT {
            return None;
        }
        let parameters: Values = f
            .params
            .iter()
            .map(|parameter| (parameter.name.clone(), (Vec::new(), parameter.ty.clone())))
            .collect();
        Some(Self {
            params: f.params.iter().map(|p| (p.name.clone(), p.ty.clone())).collect(),
            assigned: assigned_names(&f.body, &parameters),
            result: f.result.clone(),
            body: f.body.clone(),
            span: f.span,
            source: (f.file.clone(), f.source.clone()),
            weight,
        })
    }
}

/// Calls `visit` with every expression in the statements, from the outside in.
fn visit_expressions(statements: &[Stmt], visit: &mut dyn FnMut(&Expr)) {
    fn each(value: &mut Expr, visit: &mut dyn FnMut(&Expr)) {
        visit(value);
        for child in children_mut(value) {
            each(child, visit);
        }
    }
    // Nothing is changed, but there is only a way to reach the parts to change them.
    fn expression(value: &Expr, visit: &mut dyn FnMut(&Expr)) {
        each(&mut value.clone(), visit);
    }
    for statement in statements {
        match statement {
            Stmt::Stop | Stmt::Skip => {}
            Stmt::Let { value, .. }
            | Stmt::Assign { value, .. }
            | Stmt::Return(value)
            | Stmt::Panic { value, .. }
            | Stmt::Expr(value) => expression(value, visit),
            Stmt::IndexAssign { base, index, value } => {
                for part in [base, index, value] {
                    expression(part, visit);
                }
            }
            Stmt::FieldAssign { target, value } => {
                expression(target, visit);
                expression(value, visit);
            }
            Stmt::If { condition, then_body, else_body } => {
                expression(condition, visit);
                visit_expressions(then_body, visit);
                visit_expressions(else_body, visit);
            }
            Stmt::While { condition, body } => {
                expression(condition, visit);
                visit_expressions(body, visit);
            }
            Stmt::For { init, condition, step, body } => {
                visit_expressions(std::slice::from_ref(init), visit);
                expression(condition, visit);
                visit_expressions(std::slice::from_ref(step), visit);
                visit_expressions(body, visit);
            }
            Stmt::ForIn { iterable, body, .. } => {
                expression(iterable, visit);
                visit_expressions(body, visit);
            }
            Stmt::TryCatch { body, catch_body, .. } => {
                visit_expressions(body, visit);
                visit_expressions(catch_body, visit);
            }
        }
    }
}

/// About how much code the statements are.
fn weight(statements: &[Stmt]) -> usize {
    let mut weight = statements.len();
    visit_expressions(statements, &mut |expression| {
        weight += match expression {
            Expr::Located(..) => 0,
            Expr::Call { .. } => 3,
            Expr::Interpolated(..) | Expr::List(..) | Expr::Map(..) | Expr::Closure { .. } => 10,
            _ => 1,
        };
    });
    weight
}

/// The names of all variables and parameters that can hold a closure.
fn variable_names(functions: &[Function]) -> HashSet<String> {
    fn bound(statements: &[Stmt], names: &mut HashSet<String>) {
        for statement in statements {
            match statement {
                Stmt::Let { name, .. } => {
                    names.insert(name.clone());
                }
                Stmt::If { then_body, else_body, .. } => {
                    bound(then_body, names);
                    bound(else_body, names);
                }
                Stmt::While { body, .. } => bound(body, names),
                Stmt::For { init, body, .. } => {
                    bound(std::slice::from_ref(init), names);
                    bound(body, names);
                }
                Stmt::ForIn { names: bindings, body, .. } => {
                    names.extend(bindings.iter().cloned());
                    bound(body, names);
                }
                Stmt::TryCatch { body, catch_body, .. } => {
                    bound(body, names);
                    bound(catch_body, names);
                }
                _ => {}
            }
        }
    }
    let mut names = HashSet::new();
    for function in functions {
        names.extend(function.params.iter().map(|parameter| parameter.name.clone()));
        bound(&function.body, &mut names);
        visit_expressions(&function.body, &mut |expression| match expression {
            Expr::Closure { params, .. } => {
                names.extend(params.iter().map(|parameter| parameter.name.clone()));
            }
            Expr::Match { arms, .. } => {
                names.extend(arms.iter().filter_map(|arm| arm.binding.clone()));
            }
            _ => {}
        });
    }
    names
}

/// Whether running the statements leaves all elements of lists and maps in their place.
/// `known` are the functions that do.
fn keeps_elements(statements: &[Stmt], known: &HashSet<String>) -> bool {
    calls_if_keeping(statements).is_some_and(|calls| calls.is_subset(known))
}

/// The functions that the statements call, unless they replace an element themselves.
fn calls_if_keeping(statements: &[Stmt]) -> Option<HashSet<String>> {
    fn assigns(statements: &[Stmt]) -> bool {
        statements.iter().any(|statement| match statement {
            Stmt::IndexAssign { .. } => true,
            Stmt::FieldAssign { target, .. } => !is_variable(target),
            Stmt::If { then_body, else_body, .. } => assigns(then_body) || assigns(else_body),
            Stmt::While { body, .. } | Stmt::ForIn { body, .. } => assigns(body),
            Stmt::For { init, step, body, .. } => {
                assigns(std::slice::from_ref(init))
                    || assigns(std::slice::from_ref(step))
                    || assigns(body)
            }
            Stmt::TryCatch { body, catch_body, .. } => assigns(body) || assigns(catch_body),
            _ => false,
        })
    }
    if assigns(statements) {
        return None;
    }
    let mut calls = HashSet::new();
    visit_expressions(statements, &mut |expression| {
        if let Expr::Call { name, .. } = expression {
            calls.insert(name.clone());
        }
    });
    Some(calls)
}

/// The functions in an order where, as far as possible, each comes after those it calls.
fn callees_first(functions: &[Function]) -> Vec<&Function> {
    let positions: HashMap<&str, usize> = functions
        .iter()
        .enumerate()
        .map(|(position, function)| (function.name.as_str(), position))
        .collect();
    let calls = |function: &Function| {
        let mut callees = Vec::new();
        visit_expressions(&function.body, &mut |expression| {
            if let Expr::Call { name, .. } = expression {
                callees.extend(positions.get(name.as_str()));
            }
        });
        callees
    };
    let mut order = Vec::new();
    let mut started = vec![false; functions.len()];
    for first in 0..functions.len() {
        if std::mem::replace(&mut started[first], true) {
            continue;
        }
        let mut path = vec![(first, calls(&functions[first]))];
        while let Some((position, callees)) = path.last_mut() {
            match callees.pop() {
                Some(callee) if !std::mem::replace(&mut started[callee], true) => {
                    path.push((callee, calls(&functions[callee])));
                }
                Some(_) => {}
                None => {
                    order.push(&functions[*position]);
                    path.pop();
                }
            }
        }
    }
    order
}

/// The function to put in the place of a call, if there is one.
fn inlined_callee(name: &str) -> Option<std::rc::Rc<Inlined>> {
    let function = INLINED.with(|functions| functions.borrow().get(name).cloned())?;
    let fits = INLINING.with(|inlining| {
        let (names, total) = &*inlining.borrow();
        let around = names.iter().filter(|around| *around == name).count();
        // A function that calls itself is inlined into itself once.
        around <= 1
            && names.len() <= INLINE_DEPTH
            && total + function.weight <= INLINE_TOTAL
    });
    // An error is no reason to make the code that handles it larger.
    (fits && !COLD.with(|cold| cold.get())).then_some(function)
}

/// Lowers the body of a function in the place of a call to it. The body has variables of
/// its own, and nothing it does can reach those of the caller.
fn lower_inlined(
    b: &mut FunctionBuilder,
    name: &str,
    function: &Inlined,
    arguments: &[&Expr],
    replaces: Option<&(Vec<Value>, Type)>,
    values: &Values,
    ids: &HashMap<String, (FuncId, Type)>,
    m: &mut ObjectModule,
    layouts: &HashMap<String, StructLayout>,
) -> Vec<Value> {
    let operands = held();
    let mut parameters = Values::new();
    let mut borrowed = HashSet::new();
    for (argument, (parameter, ty)) in arguments.iter().zip(&function.params) {
        // The variable keeps its value during the call. An element of a list might not.
        let lanes = if is_variable(argument) && !function.assigned.contains(parameter) {
            borrowed.insert(parameter.clone());
            lower(b, argument, values, ids, m, layouts).0
        } else {
            lower_part(b, argument, values, ids, m, layouts).0
        };
        parameters.insert(parameter.clone(), (lanes, ty.clone()));
    }
    take_held(operands);

    let returned = b.create_block();
    for lane in flat(&function.result, layouts) {
        b.append_block_param(returned, lane);
    }
    let raised = b.create_block();
    b.set_cold_block(raised);
    let exit = FunctionExit {
        is_main: false,
        return_area: None,
        result: function.result.clone(),
        inlined: Some(InlinedExit { returned, raised, raises: false }),
        replaces: replaces.cloned(),
    };
    let outer_exit = FUNCTION_EXIT.with(|current| current.replace(Some(exit)));
    let outer_targets = TRY_TARGETS.with(|targets| targets.take());
    let outer_held = IN_FLIGHT.with(|values| values.take());
    let outer_borrowed = BORROWED.with(|names| names.replace(borrowed));
    if is_decoder(name) {
        emit_error_site(b, m);
    }
    let outer_function = ERROR_FUNCTION.with(|current| current.replace(error_function_of(name)));
    let outer_source = CURRENT_SOURCE.with(|current| current.replace(function.source.clone()));
    let outer_offset = ERROR_OFFSET.with(|offset| offset.get());
    let outer_raises = UNCHECKED_RAISES.with(|raises| raises.replace(0));
    INLINING.with(|inlining| {
        let (names, total) = &mut *inlining.borrow_mut();
        names.push(name.into());
        *total += function.weight;
    });

    locate_errors(function.span);
    let flow = lower_branch(
        b,
        &function.body,
        &mut parameters,
        ids,
        m,
        layouts,
        None,
        &mut Vec::new(),
        &mut HashSet::new(),
    );
    debug_assert!(flow == LowerFlow::Returns, "a function returns or panics");

    INLINING.with(|inlining| inlining.borrow_mut().0.pop());
    UNCHECKED_RAISES.with(|raises| raises.set(outer_raises));
    ERROR_OFFSET.with(|offset| offset.set(outer_offset));
    ERROR_FUNCTION.with(|current| current.set(outer_function));
    CURRENT_SOURCE.with(|current| current.replace(outer_source));
    BORROWED.with(|names| names.replace(outer_borrowed));
    IN_FLIGHT.with(|values| values.replace(outer_held));
    TRY_TARGETS.with(|targets| targets.replace(outer_targets));
    let exit = FUNCTION_EXIT.with(|current| current.replace(outer_exit));
    if exit.is_some_and(|exit| exit.inlined.is_some_and(|inlined| inlined.raises)) {
        b.switch_to_block(raised);
        b.seal_block(raised);
        emit_error_exit(b, values, None, m, layouts);
    }
    b.switch_to_block(returned);
    b.seal_block(returned);
    b.block_params(returned).to_vec()
}

/// Whether an expression is a variable, or a field of one.
fn is_variable(expression: &Expr) -> bool {
    match unlocated(expression) {
        Expr::Name(_) => true,
        Expr::Field { base, .. } => is_variable(base),
        _ => false,
    }
}

/// The variable that an expression is, or is a field of.
fn variable_of(expression: &Expr) -> Option<&str> {
    match unlocated(expression) {
        Expr::Name(name) => Some(name),
        Expr::Field { base, .. } => variable_of(base),
        _ => None,
    }
}

#[derive(Clone)]
struct LoopTarget {
    continue_to: Block,
    exit: Block,
    names: Vec<String>,
    carried: HashMap<String, Vec<Value>>,
    protected: HashSet<String>,
    keep: HashSet<String>,
    has_stop: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LowerFlow {
    FallsThrough,
    Returns,
    LoopJump,
}

fn loop_args(target: &LoopTarget) -> Vec<Value> {
    target
        .names
        .iter()
        .flat_map(|name| target.carried[name].iter().copied())
        .collect()
}

fn record_assignment(loops: &mut [LoopTarget], name: &str, value: &[Value]) {
    for target in loops {
        if !target.protected.contains(name) {
            if let Some(carried) = target.carried.get_mut(name) {
                *carried = value.to_vec();
            }
        }
    }
}

fn sync_loop_values(loops: &mut [LoopTarget], values: &Values, shadowed: &HashSet<String>) {
    for target in loops {
        for name in &target.names {
            if !shadowed.contains(name) && !target.protected.contains(name) {
                if let Some((value, _)) = values.get(name) {
                    target.carried.insert(name.clone(), value.clone());
                }
            }
        }
    }
}

/// Where a value holds references, by lane.
enum Reference {
    Text(usize),
    Object(usize),
    /// The payload of an enum, which holds these only if the lane has this tag.
    Tagged(usize, i64, Vec<Reference>),
}

fn references(ty: &Type, layouts: &HashMap<String, StructLayout>) -> Vec<Reference> {
    fn collect(
        ty: &Type,
        layouts: &HashMap<String, StructLayout>,
        lane: usize,
        out: &mut Vec<Reference>,
    ) {
        let all = |types: &mut dyn Iterator<Item = &Type>, mut lane, out: &mut Vec<Reference>| {
            for ty in types {
                collect(ty, layouts, lane, out);
                lane += flat(ty, layouts).len();
            }
        };
        match ty {
            Type::String => out.push(Reference::Text(lane)),
            Type::List(_) | Type::Map(_, _) | Type::Bytes | Type::Task(_) => {
                out.push(Reference::Object(lane));
            }
            Type::Function(_, _) => out.push(Reference::Object(lane + 1)),
            Type::Tuple(elements) => all(&mut elements.iter(), lane, out),
            Type::Named(name) => match &layouts[name].variants {
                None => all(
                    &mut layouts[name].fields.iter().map(|(_, ty)| ty),
                    lane,
                    out,
                ),
                Some(variants) => {
                    for (tag, (_, payload)) in variants.iter().enumerate() {
                        let mut held = Vec::new();
                        all(&mut payload.iter(), lane + 1, &mut held);
                        if !held.is_empty() {
                            out.push(Reference::Tagged(lane, tag as i64, held));
                        }
                    }
                }
            },
            _ => {}
        }
    }
    let mut out = Vec::new();
    collect(ty, layouts, 0, &mut out);
    out
}

thread_local! {
    /// The `XenithDescriptor`s in the object, by their steps.
    static DESCRIPTORS: std::cell::RefCell<HashMap<Vec<i64>, DataId>> =
        std::cell::RefCell::new(HashMap::new());
}

thread_local! {
    /// The empty lists in the object, by the width of their elements.
    static EMPTY_LISTS: std::cell::RefCell<HashMap<u32, DataId>> =
        std::cell::RefCell::new(HashMap::new());
}

/// A constant `XenithDescriptor`, which tells the runtime where these references are, or
/// null if there are none. `offsets` has the place of each lane in memory.
fn descriptor(
    b: &mut FunctionBuilder,
    m: &mut ObjectModule,
    references: &[Reference],
    offsets: &[i32],
) -> Value {
    fn write(references: &[Reference], offsets: &[i32], steps: &mut Vec<i64>) {
        for reference in references {
            match reference {
                Reference::Text(lane) => steps.extend([1, i64::from(offsets[*lane]), 0, 0]),
                Reference::Object(lane) => steps.extend([2, i64::from(offsets[*lane]), 0, 0]),
                Reference::Tagged(lane, tag, held) => {
                    let start = steps.len();
                    steps.extend([3, i64::from(offsets[*lane]), *tag, 0]);
                    write(held, offsets, steps);
                    steps[start + 3] = (steps.len() - start) as i64 / 4 - 1;
                }
            }
        }
    }
    if references.is_empty() {
        return b.ins().iconst(types::I64, 0);
    }
    let mut steps = Vec::new();
    write(references, offsets, &mut steps);
    let known = DESCRIPTORS.with(|descriptors| descriptors.borrow().get(&steps).copied());
    let data = known.unwrap_or_else(|| {
        let id = constant_data(m, "descriptor", |_, data| {
            let words = std::iter::once(steps.len() as i64 / 4).chain(steps.iter().copied());
            data.define(words.flat_map(i64::to_ne_bytes).collect());
            data.set_align(8);
        })
        .expect("descriptor definition");
        DESCRIPTORS.with(|descriptors| descriptors.borrow_mut().insert(steps, id));
        id
    });
    let data = m.declare_data_in_func(data, b.func);
    b.ins().symbol_value(m.target_config().pointer_type(), data)
}

/// The descriptor of a type's values in memory.
fn type_descriptor(
    b: &mut FunctionBuilder,
    m: &mut ObjectModule,
    ty: &Type,
    layouts: &HashMap<String, StructLayout>,
) -> Value {
    let (_, lanes) = return_layout(ty, layouts);
    let offsets: Vec<i32> = lanes.into_iter().map(|(_, offset)| offset).collect();
    descriptor(b, m, &references(ty, layouts), &offsets)
}

/// Tells a new list or map what its elements hold.
fn describe_elements(
    b: &mut FunctionBuilder,
    m: &mut ObjectModule,
    collection: Value,
    element: &Type,
    layouts: &HashMap<String, StructLayout>,
) {
    if references(element, layouts).is_empty() {
        return;
    }
    let descriptor = type_descriptor(b, m, element, layouts);
    let _ = runtime_call(
        b,
        m,
        "xenith_set_descriptor",
        vec![AbiParam::new(types::I64); 2],
        vec![],
        &[collection, descriptor],
    );
}

fn emit_release_values(
    b: &mut FunctionBuilder,
    values: &Values,
    m: &mut ObjectModule,
    layouts: &HashMap<String, StructLayout>,
) {
    let borrowed = BORROWED.with(|names| names.borrow().clone());
    for (name, (lanes, ty)) in values {
        if !borrowed.contains(name) {
            adjust_managed_value(b, lanes, ty, false, m, layouts);
        }
    }
}

fn adjust_managed_value(
    b: &mut FunctionBuilder,
    lanes: &[Value],
    ty: &Type,
    retain: bool,
    m: &mut ObjectModule,
    layouts: &HashMap<String, StructLayout>,
) {
    adjust_references(b, lanes, &references(ty, layouts), retain, Which::All, m);
}

#[derive(Clone, Copy, PartialEq)]
enum Which {
    All,
    Texts,
    Objects,
}

/// Retains or releases what a value holds.
fn adjust_references(
    b: &mut FunctionBuilder,
    lanes: &[Value],
    references: &[Reference],
    retain: bool,
    which: Which,
    m: &mut ObjectModule,
) {
    for reference in references {
        match reference {
            Reference::Text(_) if which == Which::Objects => {}
            Reference::Object(_) if which == Which::Texts => {}
            Reference::Text(lane) | Reference::Object(lane) => {
                adjust_reference(b, lanes[*lane], retain, m);
            }
            Reference::Tagged(lane, tag, held) => {
                let holds = b.create_block();
                let next = b.create_block();
                let is_variant = b.ins().icmp_imm(IntCC::Equal, lanes[*lane], *tag);
                b.ins().brif(is_variant, holds, &[], next, &[]);
                b.switch_to_block(holds);
                b.seal_block(holds);
                adjust_references(b, lanes, held, retain, which, m);
                b.ins().jump(next, &[]);
                b.switch_to_block(next);
                b.seal_block(next);
            }
        }
    }
}

/// What only the runtime and the code generator use: no value of the program is there.
fn own_flags() -> MemFlags {
    MemFlags::trusted().with_alias_region(Some(AliasRegion::Vmctx))
}

/// `xenith_retain` and `xenith_release` in place. Only freeing is a call.
fn adjust_reference(b: &mut FunctionBuilder, object: Value, retain: bool, m: &mut ObjectModule) {
    let call = |b: &mut FunctionBuilder, m: &mut ObjectModule, name| {
        let _ = runtime_call(b, m, name, vec![AbiParam::new(types::I64)], vec![], &[object]);
    };
    if COLD.with(|cold| cold.get()) {
        return call(b, m, if retain { "xenith_retain" } else { "xenith_release" });
    }
    let [present, counted, next] = std::array::from_fn(|_| b.create_block());
    let enter = |b: &mut FunctionBuilder, block| {
        b.switch_to_block(block);
        b.seal_block(block);
    };
    b.ins().brif(object, present, &[], next, &[]);
    enter(b, present);
    let magic = b.ins().load(types::I32, own_flags(), object, -(TEXT_HEADER as i32));
    let is_counted = b.ins().icmp_imm(IntCC::Equal, magic, RC_MAGIC);
    b.ins().brif(is_counted, counted, &[], next, &[]);
    enter(b, counted);
    let place = 8 - TEXT_HEADER as i32;
    let count = b.ins().load(types::I64, own_flags(), object, place);
    let count = b.ins().iadd_imm(count, if retain { 1 } else { -1 });
    b.ins().store(own_flags(), count, object, place);
    if retain {
        b.ins().jump(next, &[]);
    } else {
        let unused = b.create_block();
        b.ins().brif(count, next, &[], unused, &[]);
        enter(b, unused);
        call(b, m, "xenith_free");
        b.ins().jump(next, &[]);
    }
    enter(b, next);
}

/// Every value has an owner that releases it. A name, and a part of one, only borrows
/// from the variable. Any other expression gives a value that whoever uses it owns.
fn is_owned(expression: &Expr) -> bool {
    match unlocated(expression) {
        Expr::Index { base, .. } | Expr::Field { base, .. } => is_owned(base),
        Expr::Name(_) => false,
        _ => true,
    }
}

/// Makes the value of an expression one that can be kept.
fn emit_retain_borrowed(
    b: &mut FunctionBuilder,
    expression: &Expr,
    lowered: &[Value],
    ty: &Type,
    m: &mut ObjectModule,
    layouts: &HashMap<String, StructLayout>,
) {
    if !is_owned(expression) {
        adjust_managed_value(b, lowered, ty, true, m, layouts);
    }
}

fn emit_release_one(
    b: &mut FunctionBuilder,
    lanes: &[Value],
    ty: &Type,
    m: &mut ObjectModule,
    layouts: &HashMap<String, StructLayout>,
) {
    adjust_managed_value(b, lanes, ty, false, m, layouts);
}

fn emit_release_extras(
    b: &mut FunctionBuilder,
    values: &Values,
    keep: &HashSet<String>,
    m: &mut ObjectModule,
    layouts: &HashMap<String, StructLayout>,
) {
    let borrowed = BORROWED.with(|names| names.borrow().clone());
    for (name, (lanes, ty)) in values {
        if !keep.contains(name) && !borrowed.contains(name) {
            emit_release_one(b, lanes, ty, m, layouts);
        }
    }
}

/// Lowers an expression that is only read, like the operand of an operator. If nothing
/// else owns its value, it is held until `release_operands`, which `lower` calls after
/// the expression that this is a part of. An error releases it too.
fn lower_operand(
    b: &mut FunctionBuilder,
    expression: &Expr,
    values: &Values,
    ids: &HashMap<String, (FuncId, Type)>,
    m: &mut ObjectModule,
    layouts: &HashMap<String, StructLayout>,
) -> (Vec<Value>, Type) {
    let lowered = lower(b, expression, values, ids, m, layouts);
    // A text in the source is never freed.
    if is_owned(expression) && !matches!(unlocated(expression), Expr::String(_)) {
        hold(&lowered, layouts);
    }
    lowered
}

/// Makes an error release this value, until the caller removes it.
fn hold((lanes, ty): &(Vec<Value>, Type), layouts: &HashMap<String, StructLayout>) {
    if !references(ty, layouts).is_empty() {
        IN_FLIGHT.with(|values| values.borrow_mut().push((lanes.clone(), ty.clone())));
    }
}

fn held() -> usize {
    IN_FLIGHT.with(|values| values.borrow().len())
}

/// Removes the values that were held since there were `count`, without releasing them.
fn take_held(count: usize) -> Vec<(Vec<Value>, Type)> {
    IN_FLIGHT.with(|values| values.borrow_mut().split_off(count))
}

fn release_operands(
    b: &mut FunctionBuilder,
    count: usize,
    m: &mut ObjectModule,
    layouts: &HashMap<String, StructLayout>,
) {
    for (lanes, ty) in take_held(count) {
        emit_release_one(b, &lanes, &ty, m, layouts);
    }
}

/// Lowers the new value of a variable, and releases `old`, the one it had. Where the
/// variable keeps its value, as in `best = better(user, best)`, nothing is counted.
fn lower_replacement(
    b: &mut FunctionBuilder,
    value: &Expr,
    old: &(Vec<Value>, Type),
    values: &Values,
    ids: &HashMap<String, (FuncId, Type)>,
    m: &mut ObjectModule,
    layouts: &HashMap<String, StructLayout>,
) -> (Vec<Value>, Type) {
    let is_counted = !references(&old.1, layouts).is_empty();
    match unlocated(value) {
        Expr::Conditional { condition, then, otherwise } if is_counted => {
            let condition = lower_condition(b, condition, values, ids, m, layouts);
            let [yes, no, merge] = std::array::from_fn(|_| b.create_block());
            for lane in flat(&old.1, layouts) {
                b.append_block_param(merge, lane);
            }
            b.ins().brif(condition, yes, &[], no, &[]);
            for (block, branch) in [(yes, then), (no, otherwise)] {
                b.switch_to_block(block);
                b.seal_block(block);
                let lanes = lower_replacement(b, branch, old, values, ids, m, layouts).0;
                b.ins().jump(merge, &lanes);
            }
            b.switch_to_block(merge);
            b.seal_block(merge);
            return (b.block_params(merge).to_vec(), old.1.clone());
        }
        Expr::Call { name, arguments, .. }
            if is_counted
                && ids.contains_key(name)
                && !values.contains_key(name)
                && arguments.iter().all(is_variable) =>
        {
            if let Some(function) = inlined_callee(name) {
                let arguments: Vec<&Expr> = arguments.iter().collect();
                let lanes = lower_inlined(
                    b, name, &function, &arguments, Some(old), values, ids, m, layouts,
                );
                return (lanes, old.1.clone());
            }
        }
        _ => {}
    }
    let raises = unchecked_raises();
    let lowered = lower(b, value, values, ids, m, layouts);
    if lowered.0 == old.0 && !is_owned(value) {
        return lowered;
    }
    emit_retain_borrowed(b, value, &lowered.0, &lowered.1, m, layouts);
    // The variable still has the old value if this leaves with an error.
    if unchecked_raises() != raises {
        emit_error_check(b, values, Some((&lowered.0, &lowered.1)), m, layouts);
        UNCHECKED_RAISES.with(|unchecked| unchecked.set(raises));
    }
    emit_release_one(b, &old.0, &old.1, m, layouts);
    lowered
}


fn assigned_names(statements: &[Stmt], values: &Values) -> Vec<String> {
    assigned_names_in_scope(statements, values, &HashSet::new())
}

fn assigned_names_in_scope(
    statements: &[Stmt],
    values: &Values,
    shadowed: &HashSet<String>,
) -> Vec<String> {
    let mut names = Vec::new();
    let mut shadowed = shadowed.clone();
    for statement in statements {
        match statement {
            Stmt::Let { name, .. } => {
                shadowed.insert(name.clone());
            }
            Stmt::Assign { name, .. }
                if values.contains_key(name)
                    && !shadowed.contains(name)
                    && !names.contains(name) =>
            {
                names.push(name.clone())
            }
            Stmt::FieldAssign { target, .. } => {
                if let (Expr::Name(name), _) = field_path(target) {
                    if values.contains_key(name)
                        && !shadowed.contains(name)
                        && !names.contains(name)
                    {
                        names.push(name.clone())
                    }
                }
            }
            Stmt::If {
                then_body,
                else_body,
                ..
            } => {
                for name in assigned_names_in_scope(then_body, values, &shadowed)
                    .into_iter()
                    .chain(assigned_names_in_scope(else_body, values, &shadowed))
                {
                    if !names.contains(&name) {
                        names.push(name);
                    }
                }
            }
            Stmt::While { body, .. } => {
                for name in assigned_names_in_scope(body, values, &shadowed) {
                    if !names.contains(&name) {
                        names.push(name);
                    }
                }
            }
            Stmt::For {
                init, step, body, ..
            } => {
                let mut for_shadowed = shadowed.clone();
                if let Stmt::Let { name, .. } = init.as_ref() {
                    for_shadowed.insert(name.clone());
                }
                for name in assigned_names_in_scope(body, values, &for_shadowed)
                    .into_iter()
                    .chain(assigned_names_in_scope(
                        std::slice::from_ref(step.as_ref()),
                        values,
                        &for_shadowed,
                    ))
                {
                    if !names.contains(&name) {
                        names.push(name);
                    }
                }
            }
            // Assignments in a nested `for … in` or `try` reach the
            // enclosing loop, so they are carried through it too.
            Stmt::ForIn { names: bound, body, .. } => {
                let mut loop_shadowed = shadowed.clone();
                loop_shadowed.extend(bound.iter().cloned());
                for name in assigned_names_in_scope(body, values, &loop_shadowed) {
                    if !names.contains(&name) {
                        names.push(name);
                    }
                }
            }
            Stmt::TryCatch {
                body,
                binding,
                catch_body,
            } => {
                let mut catch_shadowed = shadowed.clone();
                catch_shadowed.insert(binding.clone());
                for name in assigned_names_in_scope(body, values, &shadowed)
                    .into_iter()
                    .chain(assigned_names_in_scope(catch_body, values, &catch_shadowed))
                {
                    if !names.contains(&name) {
                        names.push(name);
                    }
                }
            }
            _ => {}
        }
    }
    names
}

/// Raises an error and leaves, so nothing can be lowered after it in the same block.
fn emit_panic(
    b: &mut FunctionBuilder,
    value: &Expr,
    values: &Values,
    ids: &HashMap<String, (FuncId, Type)>,
    m: &mut ObjectModule,
    layouts: &HashMap<String, StructLayout>,
    span: Span,
) {
    locate_errors(span);
    let operands = held();
    let (message, _) = lower_operand(b, value, values, ids, m, layouts);
    let code = lower(b, &Expr::String("XEN300".into()), values, ids, m, layouts).0;
    let name = lower(b, &Expr::String("Panic".into()), values, ids, m, layouts).0;
    let _ = runtime_call(
        b,
        m,
        "xenith_error_raise",
        vec![
            AbiParam::new(types::I64),
            AbiParam::new(types::I64),
            AbiParam::new(types::I64),
            AbiParam::new(types::I64),
            AbiParam::new(types::I64),
            AbiParam::new(types::I64),
        ],
        vec![],
        &[message[0], message[1], code[0], code[1], name[0], name[1]],
    );
    release_operands(b, operands, m, layouts);
    emit_error_exit(b, values, None, m, layouts);
    UNCHECKED_RAISES.with(|raises| raises.set(0));
}

/// Where control goes when a statement inside a `try` body leaves an error
/// pending. Errors are a flag in the runtime, not an unwind, so the body has to
/// check for one after every statement and leave by hand.
struct TryTarget {
    catch: Block,
    /// Bindings from outside the `try` that the body assigns. The catch block
    /// takes their values at the point of the raise as block parameters.
    names: Vec<String>,
    /// Bindings in scope at the `try`. Anything else in `values` at a check
    /// point was declared inside the body and is released on the way out.
    keep: HashSet<String>,
}

thread_local! {
    /// Innermost last. Pushed while a `try` body is lowered and popped before
    /// its catch body, so an error raised in a catch reaches the enclosing
    /// `try`. Functions are lowered one at a time, and every push is matched
    /// by a pop in the same function, so it is empty between functions.
    static TRY_TARGETS: std::cell::RefCell<Vec<TryTarget>> = const { std::cell::RefCell::new(Vec::new()) };
}

fn inside_try() -> bool {
    TRY_TARGETS.with(|targets| !targets.borrow().is_empty())
}

/// How the function being lowered leaves when an error is pending and no
/// `try` in it can catch it: `main` ends the program, anything else returns
/// at once with the error still pending, for its caller to handle.
struct FunctionExit {
    is_main: bool,
    return_area: Option<Value>,
    result: Type,
    /// Set while a call is replaced by the body of the function.
    inlined: Option<InlinedExit>,
    /// The value of the variable that the inlined function's result is assigned to.
    replaces: Option<(Vec<Value>, Type)>,
}

/// Where the body of an inlined function goes instead of returning.
#[derive(Clone, Copy)]
struct InlinedExit {
    returned: Block,
    raised: Block,
    /// Whether anything goes to `raised`.
    raises: bool,
}

thread_local! {
    /// Set for the duration of each function's lowering.
    static FUNCTION_EXIT: std::cell::RefCell<Option<FunctionExit>> = const { std::cell::RefCell::new(None) };
}

fn zero_lane(b: &mut FunctionBuilder, ty: ClifType) -> Value {
    if ty == types::F64 {
        b.ins().f64const(0.0)
    } else if ty == types::F32 {
        b.ins().f32const(0.0)
    } else {
        b.ins().iconst(ty, 0)
    }
}

/// Branch away when an error is pending: to the innermost catch inside a
/// `try` body, and otherwise out of the function. Errors are a flag rather
/// than an unwind, so this runs after every statement and after every call
/// into generated code, whose results are not valid when it returned early.
/// `in_flight` holds lanes the current statement owns that are not in
/// `values` yet, such as a retained return value; they are released too.
fn emit_error_check(
    b: &mut FunctionBuilder,
    values: &Values,
    in_flight: Option<(&[Value], &Type)>,
    m: &mut ObjectModule,
    layouts: &HashMap<String, StructLayout>,
) {
    // `pending` is the first field of the runtime's error.
    let error = runtime_data(b, m, "xenith_error");
    let pending = b.ins().uload8(types::I32, own_flags(), error, 0);
    let raised = b.create_block();
    let next = b.create_block();
    b.set_cold_block(raised);
    b.ins().brif(pending, raised, &[], next, &[]);
    b.switch_to_block(raised);
    b.seal_block(raised);
    emit_error_exit(b, values, in_flight, m, layouts);
    b.switch_to_block(next);
    b.seal_block(next);
}

/// Checks for an error only if something since `raises` can have raised one that
/// nothing has checked for yet.
fn emit_needed_error_check(
    b: &mut FunctionBuilder,
    values: &Values,
    raises: usize,
    m: &mut ObjectModule,
    layouts: &HashMap<String, StructLayout>,
) {
    if unchecked_raises() != raises {
        emit_error_check(b, values, None, m, layouts);
        UNCHECKED_RAISES.with(|unchecked| unchecked.set(raises));
    }
}

fn unchecked_raises() -> usize {
    UNCHECKED_RAISES.with(|raises| raises.get())
}

/// Lowers a condition. An error in it must not decide which way to go.
fn lower_condition(
    b: &mut FunctionBuilder,
    condition: &Expr,
    values: &Values,
    ids: &HashMap<String, (FuncId, Type)>,
    m: &mut ObjectModule,
    layouts: &HashMap<String, StructLayout>,
) -> Value {
    let raises = unchecked_raises();
    let condition = lower(b, condition, values, ids, m, layouts).0[0];
    emit_needed_error_check(b, values, raises, m, layouts);
    condition
}

/// Leaves with an error that is certainly pending. Ends the current block.
fn emit_error_exit(
    b: &mut FunctionBuilder,
    values: &Values,
    in_flight: Option<(&[Value], &Type)>,
    m: &mut ObjectModule,
    layouts: &HashMap<String, StructLayout>,
) {
    let target = TRY_TARGETS.with(|targets| {
        targets
            .borrow()
            .last()
            .map(|target| (target.catch, target.names.clone(), target.keep.clone()))
    });
    let exit = FUNCTION_EXIT.with(|exit| {
        exit.borrow()
            .as_ref()
            .map(|exit| (exit.is_main, exit.return_area, exit.result.clone()))
    });
    let inlined = FUNCTION_EXIT.with(|exit| {
        let mut exit = exit.borrow_mut();
        let inlined = exit.as_mut()?.inlined.as_mut()?;
        inlined.raises |= target.is_none();
        Some(inlined.raised)
    });
    let cold = COLD.with(|cold| cold.replace(true));
    if let Some((lanes, ty)) = in_flight {
        emit_release_one(b, lanes, ty, m, layouts);
    }
    let held = IN_FLIGHT.with(|values| values.borrow().clone());
    for (lanes, ty) in held.iter().rev() {
        emit_release_one(b, lanes, ty, m, layouts);
    }
    if let Some((catch, names, keep)) = target {
        emit_release_extras(b, values, &keep, m, layouts);
        let args: Vec<Value> = names
            .iter()
            .flat_map(|name| values[name].0.iter().copied())
            .collect();
        b.ins().jump(catch, &args);
    } else if let Some(raised) = inlined {
        emit_release_values(b, values, m, layouts);
        b.ins().jump(raised, &[]);
    } else if let Some((is_main, return_area, result)) = exit {
        emit_release_values(b, values, m, layouts);
        if is_main {
            // Prints the error and ends the process.
            let _ = runtime_call(b, m, "xenith_error_abort_if_pending", vec![], vec![], &[]);
            let status: Vec<Value> = flat(&result, layouts)
                .into_iter()
                .map(|ty| {
                    if ty == types::F64 || ty == types::F32 {
                        zero_lane(b, ty)
                    } else {
                        b.ins().iconst(ty, 1)
                    }
                })
                .collect();
            b.ins().return_(&status);
        } else if let Some(area) = return_area {
            // C code that called this function may read the result before it
            // looks at the error, so leave defined zeros rather than garbage.
            for (ty, offset) in return_layout(&result, layouts).1 {
                let zero = zero_lane(b, ty);
                b.ins().store(MemFlags::new(), zero, area, offset);
            }
            b.ins().return_(&[]);
        } else {
            let zeros: Vec<Value> = flat(&result, layouts)
                .into_iter()
                .map(|ty| zero_lane(b, ty))
                .collect();
            b.ins().return_(&zeros);
        }
    } else {
        unreachable!("errors are only checked inside functions")
    }
    COLD.with(|flag| flag.set(cold));
}

/// A `return`. An error raised while evaluating the returned expression goes
/// to the enclosing catch, or out of the function, before anything is
/// returned.
fn emit_return_checked(
    b: &mut FunctionBuilder,
    expression: &Expr,
    values: &Values,
    ids: &HashMap<String, (FuncId, Type)>,
    m: &mut ObjectModule,
    layouts: &HashMap<String, StructLayout>,
    return_area: Option<Value>,
) {
    let replaces = FUNCTION_EXIT.with(|exit| exit.borrow().as_ref()?.replaces.clone());
    let (returned, ty) = if let Some(old) = &replaces {
        lower_replacement(b, expression, old, values, ids, m, layouts)
    } else {
        let lowered = lower(b, expression, values, ids, m, layouts);
        emit_retain_borrowed(b, expression, &lowered.0, &lowered.1, m, layouts);
        lowered
    };
    if unchecked_raises() > 0 {
        emit_error_check(b, values, Some((&returned, &ty)), m, layouts);
        UNCHECKED_RAISES.with(|raises| raises.set(0));
    }
    emit_release_values(b, values, m, layouts);
    let inlined = FUNCTION_EXIT.with(|exit| exit.borrow().as_ref()?.inlined);
    if let Some(exit) = inlined {
        b.ins().jump(exit.returned, &returned);
    } else if let Some(area) = return_area {
        for (value, (_, offset)) in returned
            .into_iter()
            .zip(return_layout(&ty, layouts).1.into_iter())
        {
            b.ins().store(MemFlags::new(), value, area, offset);
        }
        b.ins().return_(&[]);
    } else {
        b.ins().return_(&returned);
    }
}

/// Takes the pending error out of the runtime, as the lanes of the `Error` that a catch
/// binds.
fn emit_error_lanes(b: &mut FunctionBuilder, m: &mut ObjectModule) -> Vec<Value> {
    const LANES: i32 = 15;
    let slot = StackSlotData::new(StackSlotKind::ExplicitSlot, LANES as u32 * 8, 3);
    let slot = b.create_sized_stack_slot(slot);
    let place = b.ins().stack_addr(types::I64, slot, 0);
    let parameters = vec![AbiParam::new(types::I64)];
    let _ = runtime_call(b, m, "xenith_error_catch", parameters, vec![], &[place]);
    (0..LANES)
        .map(|lane| b.ins().load(types::I64, MemFlags::new(), place, lane * 8))
        .collect()
}

fn append_params_for(
    b: &mut FunctionBuilder,
    block: Block,
    names: &[String],
    values: &Values,
    layouts: &HashMap<String, StructLayout>,
) {
    for name in names {
        for ty in flat(&values[name].1, layouts) {
            b.append_block_param(block, ty);
        }
    }
}

fn bind_params(block_values: &[Value], names: &[String], values: &mut Values) {
    let mut offset = 0;
    for name in names {
        let count = values[name].0.len();
        let ty = values[name].1.clone();
        values.insert(
            name.clone(),
            (block_values[offset..offset + count].to_vec(), ty),
        );
        offset += count;
    }
}

fn lower_try_catch(
    b: &mut FunctionBuilder,
    body: &[Stmt],
    binding: &str,
    catch_body: &[Stmt],
    values: &mut Values,
    ids: &HashMap<String, (FuncId, Type)>,
    m: &mut ObjectModule,
    layouts: &HashMap<String, StructLayout>,
    return_area: Option<Value>,
    loops: &mut Vec<LoopTarget>,
    inherited_shadows: &HashSet<String>,
) -> LowerFlow {
    let body_names = assigned_names(body, values);
    let merge_names = body_names
        .iter()
        .cloned()
        .chain(assigned_names(catch_body, values))
        .fold(Vec::new(), |mut names, name| {
            if !names.contains(&name) {
                names.push(name);
            }
            names
        });
    let catch_block = b.create_block();
    append_params_for(b, catch_block, &body_names, values, layouts);
    let merge = b.create_block();
    append_params_for(b, merge, &merge_names, values, layouts);
    let in_scope: HashSet<String> = values.keys().cloned().collect();
    let keep_at_merge: HashSet<String> = in_scope
        .iter()
        .cloned()
        .chain(merge_names.iter().cloned())
        .collect();

    // The body. lower_branch checks for a pending error after each statement,
    // at every depth, and branches to catch_block when there is one.
    TRY_TARGETS.with(|targets| {
        targets.borrow_mut().push(TryTarget {
            catch: catch_block,
            names: body_names.clone(),
            keep: in_scope.clone(),
        })
    });
    let mut body_values = values.clone();
    let mut body_loops = loops.clone();
    let mut body_shadows = inherited_shadows.clone();
    let body_flow = lower_branch(
        b,
        body,
        &mut body_values,
        ids,
        m,
        layouts,
        return_area,
        &mut body_loops,
        &mut body_shadows,
    );
    TRY_TARGETS.with(|targets| targets.borrow_mut().pop());
    for (target, body_target) in loops.iter_mut().zip(body_loops) {
        target.has_stop |= body_target.has_stop;
    }
    if body_flow == LowerFlow::FallsThrough {
        // The check after the body's last statement ran, so nothing is pending.
        emit_release_extras(b, &body_values, &keep_at_merge, m, layouts);
        let args: Vec<Value> = merge_names
            .iter()
            .flat_map(|name| body_values[name].0.iter().copied())
            .collect();
        b.ins().jump(merge, &args);
    }

    // The catch. Every check point in the body has been emitted, so all of
    // catch_block's predecessors are known.
    b.switch_to_block(catch_block);
    b.seal_block(catch_block);
    let mut catch_values = values.clone();
    let raised_at = b.block_params(catch_block).to_vec();
    bind_params(&raised_at, &body_names, &mut catch_values);
    let error_lanes = emit_error_lanes(b, m);
    catch_values.insert(
        binding.to_string(),
        (error_lanes, Type::Named("Error".into())),
    );
    let mut catch_loops = loops.clone();
    let mut catch_shadows = inherited_shadows.clone();
    let catch_flow = lower_branch(
        b,
        catch_body,
        &mut catch_values,
        ids,
        m,
        layouts,
        return_area,
        &mut catch_loops,
        &mut catch_shadows,
    );
    for (target, catch_target) in loops.iter_mut().zip(catch_loops) {
        target.has_stop |= catch_target.has_stop;
    }
    if catch_flow == LowerFlow::FallsThrough {
        // An error raised in the catch body stays pending for the enclosing
        // `try`, or for the abort at the next return when there is none.
        emit_release_extras(b, &catch_values, &keep_at_merge, m, layouts);
        let args: Vec<Value> = merge_names
            .iter()
            .flat_map(|name| catch_values[name].0.iter().copied())
            .collect();
        b.ins().jump(merge, &args);
    }

    b.switch_to_block(merge);
    b.seal_block(merge);
    if body_flow != LowerFlow::FallsThrough && catch_flow != LowerFlow::FallsThrough {
        b.ins().trap(TrapCode::unwrap_user(1));
        if body_flow == LowerFlow::Returns && catch_flow == LowerFlow::Returns {
            return LowerFlow::Returns;
        }
        return LowerFlow::LoopJump;
    }
    let merged = b.block_params(merge).to_vec();
    bind_params(&merged, &merge_names, values);
    sync_loop_values(loops, values, inherited_shadows);
    LowerFlow::FallsThrough
}

fn lower_branch(
    b: &mut FunctionBuilder,
    statements: &[Stmt],
    values: &mut Values,
    ids: &HashMap<String, (FuncId, Type)>,
    m: &mut ObjectModule,
    layouts: &HashMap<String, StructLayout>,
    return_area: Option<Value>,
    loops: &mut Vec<LoopTarget>,
    shadowed: &mut HashSet<String>,
) -> LowerFlow {
    for statement in statements {
        let raises = unchecked_raises();
        match statement {
            Stmt::Stop => {
                let target = loops.last_mut().expect("checked loop control has a target");
                target.has_stop = true;
                let keep = target.keep.clone();
                emit_release_extras(b, values, &keep, m, layouts);
                let args = loop_args(target);
                b.ins().jump(target.exit, &args);
                return LowerFlow::LoopJump;
            }
            Stmt::Skip => {
                let target = loops.last().expect("checked loop control has a target");
                let keep = target.keep.clone();
                emit_release_extras(b, values, &keep, m, layouts);
                let args = loop_args(target);
                b.ins().jump(target.continue_to, &args);
                return LowerFlow::LoopJump;
            }
            Stmt::Let {
                name, ty, value, ..
            } => {
                let lowered = lower_binding(b, value, ty.as_ref(), values, ids, m, layouts);
                if !BORROWED.with(|names| names.borrow().contains(name)) {
                    emit_retain_borrowed(b, value, &lowered.0, &lowered.1, m, layouts);
                }
                values.insert(name.clone(), lowered);
                shadowed.insert(name.clone());
                for target in &mut *loops {
                    target.protected.insert(name.clone());
                }
            }
            Stmt::Assign { name, value, .. } if appends_to(name, value, ids) => {
                let lowered = lower_append(b, value, true, values, ids, m, layouts);
                if !shadowed.contains(name) {
                    record_assignment(loops, name, &lowered.0);
                }
                values.insert(name.clone(), lowered);
            }
            Stmt::Assign { name, value, .. } if extends_text(name, value, values) => {
                let lowered = lower_text_append(b, value, values, ids, m, layouts);
                if !shadowed.contains(name) {
                    record_assignment(loops, name, &lowered.0);
                }
                values.insert(name.clone(), lowered);
            }
            Stmt::Assign { name, value, .. } => {
                let lowered =
                    lower_replacement(b, value, &values[name], values, ids, m, layouts);
                if !shadowed.contains(name) {
                    record_assignment(loops, name, &lowered.0);
                }
                values.insert(name.clone(), lowered);
            }
            Stmt::IndexAssign { base, index, value } => {
                lower_index_assignment(b, base, index, value, values, ids, m, layouts)
            }
            Stmt::FieldAssign { target, value } => {
                if let Some((name, lanes)) =
                    lower_field_assignment(b, target, value, values, ids, m, layouts)
                {
                    if !shadowed.contains(&name) {
                        record_assignment(loops, &name, &lanes);
                    }
                    values.get_mut(&name).expect("checked name").0 = lanes;
                }
            }
            Stmt::Expr(value) => {
                let lowered = lower(b, value, values, ids, m, layouts);
                if is_owned(value) {
                    emit_release_one(b, &lowered.0, &lowered.1, m, layouts);
                }
            }
            Stmt::Panic { value, span } => {
                emit_panic(b, value, values, ids, m, layouts, *span);
                return LowerFlow::Returns;
            }
            Stmt::TryCatch {
                body,
                binding,
                catch_body,
            } => {
                let flow = lower_try_catch(
                    b,
                    body,
                    binding,
                    catch_body,
                    values,
                    ids,
                    m,
                    layouts,
                    return_area,
                    loops,
                    shadowed,
                );
                if flow != LowerFlow::FallsThrough {
                    return flow;
                }
            }
            Stmt::If {
                condition,
                then_body,
                else_body,
            } => {
                let flow = lower_if(
                    b,
                    condition,
                    then_body,
                    else_body,
                    values,
                    ids,
                    m,
                    layouts,
                    return_area,
                    loops,
                    shadowed,
                );
                if flow != LowerFlow::FallsThrough {
                    return flow;
                }
            }
            Stmt::ForIn {
                names,
                iterable,
                body,
                ..
            } => {
                let flow = lower_for_in(
                    b,
                    names,
                    iterable,
                    body,
                    values,
                    ids,
                    m,
                    layouts,
                    return_area,
                    loops,
                    shadowed,
                );
                if flow != LowerFlow::FallsThrough {
                    return flow;
                }
            }
            Stmt::For {
                init,
                condition,
                step,
                body,
            } => {
                let flow = lower_for(
                    b,
                    init,
                    condition,
                    values,
                    ids,
                    m,
                    layouts,
                    return_area,
                    loops,
                    shadowed,
                    step,
                    body,
                );
                if flow != LowerFlow::FallsThrough {
                    return flow;
                }
            }
            Stmt::Return(value) => {
                emit_return_checked(b, value, values, ids, m, layouts, return_area);
                return LowerFlow::Returns;
            }
            Stmt::While { condition, body } => {
                let flow = lower_while(
                    b,
                    condition,
                    body,
                    values,
                    ids,
                    m,
                    layouts,
                    return_area,
                    loops,
                    shadowed,
                    None,
                );
                if flow != LowerFlow::FallsThrough {
                    return flow;
                }
            }
        }
        emit_needed_error_check(b, values, raises, m, layouts);
    }
    LowerFlow::FallsThrough
}

/// An operator that only the compiler writes: adding to a loop counter that is
/// known to be below its end.
const UNCHECKED_ADD: char = '\u{2295}';

/// `for (i in range(start, end))` counts without making the list.
fn lower_for_range(
    b: &mut FunctionBuilder,
    binding: &str,
    bounds: [&Expr; 2],
    body: &[Stmt],
    values: &mut Values,
    ids: &HashMap<String, (FuncId, Type)>,
    m: &mut ObjectModule,
    layouts: &HashMap<String, StructLayout>,
    return_area: Option<Value>,
    loops: &mut Vec<LoopTarget>,
    shadowed: &HashSet<String>,
) -> LowerFlow {
    let raises = unchecked_raises();
    let (start, ty) = lower(b, bounds[0], values, ids, m, layouts);
    let end = lower(b, bounds[1], values, ids, m, layouts).0;
    emit_needed_error_check(b, values, raises, m, layouts);
    // Named by nesting depth, so an inner loop leaves its enclosing loop's alone.
    let depth = values
        .keys()
        .filter(|name| name.starts_with("__xenith_count"))
        .count();
    let count_name = format!("__xenith_count{depth}");
    let end_name = format!("__xenith_end{depth}");
    values.insert(count_name.clone(), (start, ty.clone()));
    values.insert(end_name.clone(), (end, ty.clone()));
    let count = || Box::new(Expr::Name(count_name.clone()));
    let condition = Expr::Compare(count(), "<".into(), Box::new(Expr::Name(end_name.clone())));
    let step = Stmt::Assign {
        span: Span::new(0, 0),
        name: count_name.clone(),
        value: Expr::Binary(
            count(),
            UNCHECKED_ADD,
            Box::new(Expr::Int(1, ty.clone(), true)),
            Span::new(0, 0),
        ),
    };
    let mut lowered_body = vec![Stmt::Let {
        name: binding.into(),
        mutable: false,
        ty: Some(ty),
        value: *count(),
        span: Span::new(0, 0),
    }];
    lowered_body.extend_from_slice(body);
    let flow = lower_while(
        b,
        &condition,
        &lowered_body,
        values,
        ids,
        m,
        layouts,
        return_area,
        loops,
        shadowed,
        Some(&step),
    );
    values.remove(&count_name);
    values.remove(&end_name);
    flow
}

fn lower_for_in(
    b: &mut FunctionBuilder,
    names: &[String],
    iterable: &Expr,
    body: &[Stmt],
    values: &mut Values,
    ids: &HashMap<String, (FuncId, Type)>,
    m: &mut ObjectModule,
    layouts: &HashMap<String, StructLayout>,
    return_area: Option<Value>,
    loops: &mut Vec<LoopTarget>,
    shadowed: &HashSet<String>,
) -> LowerFlow {
    if let Expr::Call {
        name, arguments, ..
    } = unlocated(iterable)
    {
        if name == "range" && !ids.contains_key(name) {
            return lower_for_range(
                b,
                &names[0],
                [&arguments[0], &arguments[1]],
                body,
                values,
                ids,
                m,
                layouts,
                return_area,
                loops,
                shadowed,
            );
        }
    }
    let (iter_values, iterable_type) = lower(b, iterable, values, ids, m, layouts);
    // A variable that the body doesn't change keeps its list, and the list its elements.
    let keeps_list = matches!(iterable_type, Type::List(_))
        && KEEPING.with(|functions| keeps_elements(body, &functions.borrow()))
        && {
            let assigned = assigned_names(body, values);
            variable_of(iterable).is_some_and(|name| !assigned.iter().any(|other| other == name))
        };
    if !keeps_list {
        emit_retain_borrowed(b, iterable, &iter_values, &iterable_type, m, layouts);
    }
    // Each loop's hidden iterator and index are named by nesting depth, so an
    // inner loop neither overwrites nor removes its enclosing loop's.
    let depth = values.keys().filter(|name| name.starts_with("__xenith_iter")).count();
    let iter_name = format!("__xenith_iter{depth}");
    let index_name = format!("__xenith_index{depth}");
    let (binding_type, binding_expr) = match iterable_type.clone() {
        Type::List(element) => (
            *element,
            Expr::Index {
                base: Box::new(Expr::Name(iter_name.clone())),
                index: Box::new(Expr::Name(index_name.clone())),
                span: Span::new(0, 0),
            },
        ),
        Type::Map(_, _) => (
            Type::String,
            Expr::Call {
                type_arguments: Vec::new(),
                name: "__xenith_map_key".into(),
                method: false,
                arguments: vec![
                    Expr::Name(iter_name.clone()),
                    Expr::Name(index_name.clone()),
                ],
                span: Span::new(0, 0),
            },
        ),
        _ => return LowerFlow::FallsThrough,
    };
    let value_type = match &iterable_type {
        Type::Map(_, value) => Some((**value).clone()),
        _ => None,
    };
    let original_names: Vec<String> = values.keys().cloned().collect();
    if keeps_list {
        BORROWED.with(|borrowed| borrowed.borrow_mut().insert(iter_name.clone()));
    }
    values.insert(iter_name.clone(), (iter_values, iterable_type));
    values.insert(
        index_name.clone(),
        (vec![b.ins().iconst(types::I32, 0)], Type::I32),
    );
    let below = |end: Expr| {
        Expr::Compare(Box::new(Expr::Name(index_name.clone())), "<".into(), Box::new(end))
    };
    let length = Expr::Call {
                type_arguments: Vec::new(),
        name: "len".into(),
        method: false,
        arguments: vec![Expr::Name(iter_name.clone())],
        span: Span::new(0, 0),
    };
    // The body can add keys to the map, at its end. The loop stops before those, or it
    // could go on forever.
    let limit_name = format!("__xenith_limit{depth}");
    let condition = if value_type.is_some() {
        let limit = lower(b, &length, values, ids, m, layouts);
        values.insert(limit_name.clone(), limit);
        Expr::Logical(
            Box::new(below(length)),
            "&&".into(),
            Box::new(below(Expr::Name(limit_name.clone()))),
        )
    } else {
        below(length)
    };
    let step = Stmt::Assign {
        span: Span::new(0, 0),
        name: index_name.clone(),
        value: Expr::Binary(
            Box::new(Expr::Name(index_name.clone())),
            UNCHECKED_ADD,
            Box::new(Expr::Int(1, Type::I32, true)),
            Span::new(0, 0),
        ),
    };
    // The loop keeps the list, and the list keeps the element.
    let is_borrowed = value_type.is_none()
        && KEEPING.with(|functions| keeps_elements(body, &functions.borrow()))
        && {
            let element = (names[0].clone(), (Vec::new(), binding_type.clone()));
            assigned_names(body, &HashMap::from([element])).is_empty()
        }
        && BORROWED.with(|borrowed| borrowed.borrow_mut().insert(names[0].clone()));
    let mut lowered_body = vec![Stmt::Let {
        name: names[0].clone(),
        mutable: false,
        ty: Some(binding_type),
        value: binding_expr,
        span: Span::new(0, 0),
    }];
    if let (Some(name), Some(_)) = (names.get(1), &value_type) {
        lowered_body.push(Stmt::Let {
            name: name.clone(),
            mutable: false,
            ty: value_type,
            value: Expr::Index {
                base: Box::new(Expr::Name(iter_name.clone())),
                index: Box::new(Expr::Name(names[0].clone())),
                span: Span::new(0, 0),
            },
            span: Span::new(0, 0),
        });
    }
    lowered_body.extend_from_slice(body);
    let flow = lower_while(
        b,
        &condition,
        &lowered_body,
        values,
        ids,
        m,
        layouts,
        return_area,
        loops,
        shadowed,
        Some(&step),
    );
    if is_borrowed {
        BORROWED.with(|borrowed| borrowed.borrow_mut().remove(&names[0]));
    }
    if keeps_list {
        BORROWED.with(|borrowed| borrowed.borrow_mut().remove(&iter_name));
    } else if flow != LowerFlow::Returns {
        if let Some((iter_values, iter_type)) = values.get(&iter_name) {
            emit_release_one(b, iter_values, iter_type, m, layouts);
        }
    }
    values.remove(&iter_name);
    values.remove(&index_name);
    values.remove(&limit_name);
    for name in original_names {
        if let Some(value) = values.get(&name).cloned() {
            values.insert(name, value);
        }
    }
    flow
}

fn lower_for(
    b: &mut FunctionBuilder,
    init: &Stmt,
    condition: &Expr,
    values: &mut Values,
    ids: &HashMap<String, (FuncId, Type)>,
    m: &mut ObjectModule,
    layouts: &HashMap<String, StructLayout>,
    return_area: Option<Value>,
    loops: &mut Vec<LoopTarget>,
    inherited_shadows: &HashSet<String>,
    step: &Stmt,
    body: &[Stmt],
) -> LowerFlow {
    // The initializer's binding lives for the condition, step, and body only.
    // Keep a separate environment so it cannot leak out of the `for`, while
    // copying updates to pre-existing, non-shadowed bindings back afterwards.
    let outer_names: Vec<String> = values.keys().cloned().collect();
    let mut for_values = values.clone();
    let init_name = match init {
        Stmt::Let { name, value, .. } => {
            let lowered = lower(b, value, &for_values, ids, m, layouts);
            emit_retain_borrowed(b, value, &lowered.0, &lowered.1, m, layouts);
            for_values.insert(name.clone(), lowered);
            name.clone()
        }
        _ => unreachable!("for initializers are checked before native lowering"),
    };
    let mut for_shadows = inherited_shadows.clone();
    if values.contains_key(&init_name) {
        for_shadows.insert(init_name.clone());
    }
    let flow = lower_while(
        b,
        condition,
        body,
        &mut for_values,
        ids,
        m,
        layouts,
        return_area,
        loops,
        &for_shadows,
        Some(step),
    );
    if flow == LowerFlow::FallsThrough {
        if let Some((lanes, ty)) = for_values.get(&init_name) {
            emit_release_one(b, lanes, ty, m, layouts);
        }
    }
    for name in outer_names {
        if name != init_name {
            values.insert(name.clone(), for_values[&name].clone());
        }
    }
    flow
}

fn lower_while(
    b: &mut FunctionBuilder,
    condition: &Expr,
    body: &[Stmt],
    values: &mut Values,
    ids: &HashMap<String, (FuncId, Type)>,
    m: &mut ObjectModule,
    layouts: &HashMap<String, StructLayout>,
    return_area: Option<Value>,
    loops: &mut Vec<LoopTarget>,
    inherited_shadows: &HashSet<String>,
    step: Option<&Stmt>,
) -> LowerFlow {
    let always_true = matches!(unlocated(condition), Expr::Bool(true));
    // A classic `for` loop's update expression is part of its back edge.  Its
    // assignments must therefore be carried through the loop even when the
    // body only reads the variable (and especially when `skip` bypasses the
    // rest of the body).
    let mut carried_statements = body.to_vec();
    if let Some(step) = step {
        carried_statements.push(step.clone());
    }
    let names = assigned_names(&carried_statements, values);
    let outer_names: HashSet<String> = values.keys().cloned().collect();
    let header = b.create_block();
    let loop_body = b.create_block();
    let step_block = b.create_block();
    let exit = b.create_block();
    for name in &names {
        for ty in flat(&values[name].1, layouts) {
            b.append_block_param(header, ty);
            b.append_block_param(exit, ty);
            b.append_block_param(step_block, ty);
        }
    }
    let initial: Vec<Value> = names
        .iter()
        .flat_map(|name| values[name].0.iter().copied())
        .collect();
    b.ins().jump(header, &initial);
    b.switch_to_block(header);
    let mut loop_values = values.clone();
    let header_values = b.block_params(header).to_vec();
    let mut offset = 0;
    for name in &names {
        let value_count = values[name].0.len();
        loop_values.insert(
            name.clone(),
            (
                header_values[offset..offset + value_count].to_vec(),
                values[name].1.clone(),
            ),
        );
        offset += value_count;
    }
    let condition = lower_condition(b, condition, &loop_values, ids, m, layouts);
    b.ins()
        .brif(condition, loop_body, &[], exit, &header_values);
    b.switch_to_block(loop_body);
    b.seal_block(loop_body);
    loops.push(LoopTarget {
        continue_to: if step.is_some() { step_block } else { header },
        exit,
        names: names.clone(),
        carried: names
            .iter()
            .map(|name| (name.clone(), loop_values[name].0.clone()))
            .collect(),
        protected: inherited_shadows
            .iter()
            .filter(|name| !names.contains(name))
            .cloned()
            .collect(),
        keep: outer_names
            .iter()
            .cloned()
            .chain(names.iter().cloned())
            .collect(),
        has_stop: false,
    });
    let mut body_shadows = inherited_shadows.clone();
    for name in &names {
        body_shadows.remove(name);
    }
    let body_flow = lower_branch(
        b,
        body,
        &mut loop_values,
        ids,
        m,
        layouts,
        return_area,
        loops,
        &mut body_shadows,
    );
    if body_flow == LowerFlow::FallsThrough {
        let keep: HashSet<String> = outer_names
            .iter()
            .cloned()
            .chain(names.iter().cloned())
            .collect();
        emit_release_extras(b, &loop_values, &keep, m, layouts);
        let next: Vec<Value> = names
            .iter()
            .flat_map(|name| loop_values[name].0.iter().copied())
            .collect();
        b.ins()
            .jump(if step.is_some() { step_block } else { header }, &next);
    }
    if let Some(step) = step {
        b.switch_to_block(step_block);
        b.seal_block(step_block);
        let step_values = b.block_params(step_block).to_vec();
        let mut offset = 0;
        for name in &names {
            let value_count = loop_values[name].0.len();
            loop_values.insert(
                name.clone(),
                (
                    step_values[offset..offset + value_count].to_vec(),
                    loop_values[name].1.clone(),
                ),
            );
            offset += value_count;
        }
        let step_flow = lower_branch(
            b,
            std::slice::from_ref(step),
            &mut loop_values,
            ids,
            m,
            layouts,
            return_area,
            loops,
            &mut body_shadows,
        );
        if step_flow == LowerFlow::FallsThrough {
            let next: Vec<Value> = names
                .iter()
                .flat_map(|name| loop_values[name].0.iter().copied())
                .collect();
            b.ins().jump(header, &next);
        }
    }
    let loop_target = loops.pop().expect("loop target was pushed");
    b.seal_block(header);
    b.switch_to_block(exit);
    b.seal_block(exit);
    if always_true && body_flow == LowerFlow::Returns && !loop_target.has_stop {
        b.ins().trap(TrapCode::unwrap_user(1));
    }
    let exit_values = b.block_params(exit).to_vec();
    let mut offset = 0;
    for name in &names {
        let value_count = values[name].0.len();
        values.insert(
            name.clone(),
            (
                exit_values[offset..offset + value_count].to_vec(),
                values[name].1.clone(),
            ),
        );
        offset += value_count;
    }
    sync_loop_values(loops, values, inherited_shadows);
    if always_true && body_flow == LowerFlow::Returns && !loop_target.has_stop {
        LowerFlow::Returns
    } else {
        LowerFlow::FallsThrough
    }
}

fn lower_if(
    b: &mut FunctionBuilder,
    condition: &Expr,
    then_body: &[Stmt],
    else_body: &[Stmt],
    values: &mut Values,
    ids: &HashMap<String, (FuncId, Type)>,
    m: &mut ObjectModule,
    layouts: &HashMap<String, StructLayout>,
    return_area: Option<Value>,
    loops: &mut Vec<LoopTarget>,
    inherited_shadows: &HashSet<String>,
) -> LowerFlow {
    let condition = lower_condition(b, condition, values, ids, m, layouts);
    let yes = b.create_block();
    let no = b.create_block();
    let merge = b.create_block();
    let names = assigned_names(then_body, values)
        .into_iter()
        .chain(assigned_names(else_body, values))
        .fold(Vec::new(), |mut names, name| {
            if !names.contains(&name) {
                names.push(name);
            }
            names
        });
    for name in &names {
        for ty in flat(&values[name].1, layouts) {
            b.append_block_param(merge, ty);
        }
    }
    b.ins().brif(condition, yes, &[], no, &[]);
    let mut branch_flows = Vec::new();
    for (block, branch) in [(yes, then_body), (no, else_body)] {
        b.switch_to_block(block);
        b.seal_block(block);
        let mut branch_values = values.clone();
        let mut branch_loops = loops.clone();
        let mut branch_shadows = inherited_shadows.clone();
        let flow = lower_branch(
            b,
            branch,
            &mut branch_values,
            ids,
            m,
            layouts,
            return_area,
            &mut branch_loops,
            &mut branch_shadows,
        );
        for (target, branch_target) in loops.iter_mut().zip(branch_loops) {
            target.has_stop |= branch_target.has_stop;
        }
        branch_flows.push(flow);
        if flow == LowerFlow::FallsThrough {
            let keep: HashSet<String> = values
                .keys()
                .cloned()
                .chain(names.iter().cloned())
                .collect();
            emit_release_extras(b, &branch_values, &keep, m, layouts);
            let args: Vec<Value> = names
                .iter()
                .flat_map(|name| branch_values[name].0.iter().copied())
                .collect();
            b.ins().jump(merge, &args);
        }
    }
    b.seal_block(merge);
    b.switch_to_block(merge);
    if branch_flows
        .iter()
        .all(|flow| *flow != LowerFlow::FallsThrough)
    {
        b.ins().trap(TrapCode::unwrap_user(1));
        if branch_flows.iter().all(|flow| *flow == LowerFlow::Returns) {
            return LowerFlow::Returns;
        }
        return LowerFlow::LoopJump;
    }
    let merge_values = b.block_params(merge).to_vec();
    let mut offset = 0;
    for name in &names {
        let value_count = values[name].0.len();
        values.insert(
            name.clone(),
            (
                merge_values[offset..offset + value_count].to_vec(),
                values[name].1.clone(),
            ),
        );
        offset += value_count;
    }
    sync_loop_values(loops, values, inherited_shadows);
    LowerFlow::FallsThrough
}
/// The text of one interpolated value: strings as they are, numbers formatted,
/// and booleans as `true` or `false`. The checker allows no other types.
fn interpolation_text(
    b: &mut FunctionBuilder,
    value: &[Value],
    ty: &Type,
    v: &HashMap<String, (Vec<Value>, Type)>,
    ids: &HashMap<String, (FuncId, Type)>,
    m: &mut ObjectModule,
    l: &HashMap<String, StructLayout>,
) -> Vec<Value> {
    let unsigned = b.ins().iconst(types::I64, i64::from(!ty.is_signed()));
    let (formatter, mut arguments) = match ty {
        Type::Bool => {
            let yes = lower(b, &Expr::String("true".into()), v, ids, m, l).0;
            let no = lower(b, &Expr::String("false".into()), v, ids, m, l).0;
            return vec![
                b.ins().select(value[0], yes[0], no[0]),
                b.ins().select(value[0], yes[1], no[1]),
            ];
        }
        Type::F64 => ("xenith_format_f64", vec![value[0]]),
        Type::F32 => ("xenith_format_f32", vec![value[0]]),
        Type::Char => ("xenith_format_char", vec![value[0]]),
        Type::I128 | Type::U128 => ("xenith_format_wide", vec![value[0], value[1], unsigned]),
        Type::U64 => ("xenith_format_u64", vec![value[0]]),
        ty if ty.is_integer() => ("xenith_format_i64", vec![widen(b, value[0], ty)]),
        _ => return value.to_vec(),
    };
    // The longest is the smallest `i128`, of 40 characters.
    let buffer_slot = b.create_sized_stack_slot(StackSlotData::new(
        StackSlotKind::ExplicitSlot,
        48,
        3,
    ));
    let length_slot = b.create_sized_stack_slot(StackSlotData::new(
        StackSlotKind::ExplicitSlot,
        8,
        3,
    ));
    let buffer = b.ins().stack_addr(types::I64, buffer_slot, 0);
    let length = b.ins().stack_addr(types::I64, length_slot, 0);
    arguments.extend([buffer, length]);
    let parameters = arguments.iter().map(|argument| AbiParam::new(b.func.dfg.value_type(*argument))).collect();
    let _ = runtime_call(b, m, formatter, parameters, vec![], &arguments);
    vec![buffer, b.ins().load(types::I64, MemFlags::new(), length, 0)]
}

fn lower(
    b: &mut FunctionBuilder,
    expression: &Expr,
    values: &HashMap<String, (Vec<Value>, Type)>,
    ids: &HashMap<String, (FuncId, Type)>,
    m: &mut ObjectModule,
    layouts: &HashMap<String, StructLayout>,
) -> (Vec<Value>, Type) {
    let raises = unchecked_raises();
    let offset = ERROR_OFFSET.with(|offset| offset.get());
    let operands = held();
    let lowered = lower_inner(b, expression, values, ids, m, layouts);
    release_operands(b, operands, m, layouts);
    ERROR_OFFSET.with(|current| current.set(offset));
    let checks = match unlocated(expression) {
        Expr::Call { .. }
        | Expr::Index { .. }
        | Expr::Interpolated(_, _)
        | Expr::Bytes(_, _)
        | Expr::List(_, _)
        | Expr::Map(_, _)
        | Expr::Closure { .. } => true,
        Expr::Binary(_, _, _, _) | Expr::Neg(_) => {
            lowered.1.is_integer()
        }
        _ => false,
    };
    // A check covers everything lowered before it, so an expression whose parts
    // were all checked doesn't need another.
    if checks && unchecked_raises() != raises {
        emit_error_check(b, values, Some((&lowered.0, &lowered.1)), m, layouts);
        UNCHECKED_RAISES.with(|unchecked| unchecked.set(raises));
    }
    lowered
}

/// Lowers a part of a new value, or an argument of a function, which releases its
/// parameters. It is held for errors until the caller takes it.
fn lower_part(
    b: &mut FunctionBuilder,
    argument: &Expr,
    values: &Values,
    ids: &HashMap<String, (FuncId, Type)>,
    m: &mut ObjectModule,
    layouts: &HashMap<String, StructLayout>,
) -> (Vec<Value>, Type) {
    let lowered = lower(b, argument, values, ids, m, layouts);
    emit_retain_borrowed(b, argument, &lowered.0, &lowered.1, m, layouts);
    hold(&lowered, layouts);
    lowered
}

fn encode_enum_payload(
    b: &mut FunctionBuilder,
    values: &[Value],
    ty: &Type,
    layouts: &HashMap<String, StructLayout>,
) -> Vec<Value> {
    flat(ty, layouts)
        .into_iter()
        .zip(values.iter().copied())
        .map(|(lane_type, value)| match lane_type {
            types::I64 => value,
            types::F64 => b.ins().bitcast(types::I64, MemFlags::new(), value),
            types::F32 => {
                let bits = b.ins().bitcast(types::I32, MemFlags::new(), value);
                b.ins().uextend(types::I64, bits)
            }
            types::I8 => b.ins().uextend(types::I64, value),
            _ => b.ins().sextend(types::I64, value),
        })
        .collect()
}

fn decode_enum_payload(
    b: &mut FunctionBuilder,
    values: &[Value],
    ty: &Type,
    layouts: &HashMap<String, StructLayout>,
) -> Vec<Value> {
    flat(ty, layouts)
        .into_iter()
        .zip(values.iter().copied())
        .map(|(lane_type, value)| match lane_type {
            types::I64 => value,
            types::F64 => b.ins().bitcast(types::F64, MemFlags::new(), value),
            types::F32 => {
                let bits = b.ins().ireduce(types::I32, value);
                b.ins().bitcast(types::F32, MemFlags::new(), bits)
            }
            types::I8 | types::I16 | types::I32 => b.ins().ireduce(lane_type, value),
            _ => value,
        })
        .collect()
}

fn lower_inner(
    b: &mut FunctionBuilder,
    x: &Expr,
    v: &HashMap<String, (Vec<Value>, Type)>,
    ids: &HashMap<String, (FuncId, Type)>,
    m: &mut ObjectModule,
    l: &HashMap<String, StructLayout>,
) -> (Vec<Value>, Type) {
    match x {
        Expr::Located(inner, span) => {
            locate_errors(*span);
            lower(b, inner, v, ids, m, l)
        }
        Expr::Int(n, t, _) if t.bits() == 128 => {
            let low = b.ins().iconst(types::I64, *n as i64);
            let high = b.ins().iconst(types::I64, (*n >> 64) as i64);
            (vec![low, high], t.clone())
        }
        Expr::Int(n, t, _) => {
            // An immediate is written as a signed number of the width of its lane.
            let value = match t.bits() {
                8 => i64::from(*n as i8),
                16 => i64::from(*n as i16),
                32 => i64::from(*n as i32),
                _ => *n as i64,
            };
            (vec![b.ins().iconst(flat(t, l)[0], value)], t.clone())
        }
        Expr::Float(value, Type::F32, _) => (vec![b.ins().f32const(*value as f32)], Type::F32),
        Expr::Float(value, ..) => (vec![b.ins().f64const(*value)], Type::F64),
        Expr::Bool(value) => (
            vec![b.ins().iconst(types::I8, i64::from(*value))],
            Type::Bool,
        ),
        Expr::Null => (vec![b.ins().iconst(types::I8, 0)], Type::Null),
        Expr::EnumVariant {
            enum_name,
            variant,
            arguments,
            ..
        } => {
            let layout = &l[enum_name];
            let tag = layout
                .variants
                .as_ref()
                .and_then(|variants| variants.iter().position(|(name, _)| name == variant))
                .expect("checked enum variant") as i64;
            let mut values = vec![b.ins().iconst(types::I32, tag)];
            let operands = held();
            for argument in arguments {
                let (argument_values, argument_type) = lower_part(b, argument, v, ids, m, l);
                values.extend(encode_enum_payload(b, &argument_values, &argument_type, l));
            }
            take_held(operands);
            let expected = flat(&Type::Named(enum_name.clone()), l);
            for _ in expected.into_iter().skip(values.len()) {
                values.push(b.ins().iconst(types::I64, 0));
            }
            (values, Type::Named(enum_name.clone()))
        }
        Expr::Match { subject, arms } if arms.iter().any(|arm| !arm.values.is_empty()) => {
            // The value matched is worked out once, and then compared with each case in turn.
            let (subject_values, subject_type) = lower_operand(b, subject, v, ids, m, l);
            let mut with_subject = v.clone();
            with_subject.insert(MATCHED.into(), (subject_values, subject_type));
            let merge = b.create_block();
            let mut result_type = None;
            for (index, arm) in arms.iter().enumerate() {
                let body = b.create_block();
                let next = b.create_block();
                if arm.values.is_empty() || index + 1 == arms.len() {
                    b.ins().jump(body, &[]);
                } else {
                    let mut matches = None;
                    for value in &arm.values {
                        let same = Expr::Compare(
                            Box::new(Expr::Name(MATCHED.into())),
                            "==".into(),
                            Box::new(value.clone()),
                        );
                        let same = lower(b, &same, &with_subject, ids, m, l).0[0];
                        matches = Some(match matches {
                            Some(other) => b.ins().bor(other, same),
                            None => same,
                        });
                    }
                    b.ins().brif(matches.expect("a case has a value"), body, &[], next, &[]);
                }
                b.switch_to_block(body);
                b.seal_block(body);
                let (values, body_type) = lower(b, &arm.body, v, ids, m, l);
                emit_retain_borrowed(b, &arm.body, &values, &body_type, m, l);
                if result_type.is_none() {
                    for lane in flat(&body_type, l) {
                        b.append_block_param(merge, lane);
                    }
                    result_type = Some(body_type);
                }
                b.ins().jump(merge, &values);
                b.switch_to_block(next);
                b.seal_block(next);
            }
            // After the last case, which takes every value that is left.
            b.ins().trap(TrapCode::unwrap_user(1));
            b.seal_block(merge);
            b.switch_to_block(merge);
            (b.block_params(merge).to_vec(), result_type.expect("a match has cases"))
        }
        Expr::Match { subject, arms } => {
            let (subject_values, Type::Named(enum_name)) = lower_operand(b, subject, v, ids, m, l)
            else {
                unreachable!()
            };
            let merge = b.create_block();
            let mut arm_blocks = Vec::new();
            let values_for_arm = |arm: &MatchArm| {
                let mut arm_values = v.clone();
                if let (Some(variant), Some(binding)) = (&arm.variant, &arm.binding) {
                    let payload_types = l[&enum_name]
                        .variants
                        .as_ref()
                        .unwrap()
                        .iter()
                        .find(|(name, _)| name == variant)
                        .unwrap()
                        .1
                        .clone();
                    let payload_type = payload_types[0].clone();
                    arm_values.insert(
                        binding.clone(),
                        (subject_values[1..].to_vec(), payload_type),
                    );
                }
                arm_values
            };
            let mut result_type = None;
            for _ in arms {
                arm_blocks.push(b.create_block());
            }
            let test_blocks: Vec<_> = (0..arms.len()).map(|_| b.create_block()).collect();
            b.ins().jump(test_blocks[0], &[]);
            for (index, arm) in arms.iter().enumerate() {
                let current_test = test_blocks[index];
                b.switch_to_block(current_test);
                let target = arm_blocks[index];
                if let Some(variant) = &arm.variant {
                    let tag = l[&enum_name]
                        .variants
                        .as_ref()
                        .unwrap()
                        .iter()
                        .position(|(name, _)| name == variant)
                        .unwrap() as i64;
                    if index + 1 == arms.len() {
                        b.ins().jump(target, &[]);
                    } else {
                        let matches = b.ins().icmp_imm(IntCC::Equal, subject_values[0], tag);
                        let next = test_blocks[index + 1];
                        b.ins().brif(matches, target, &[], next, &[]);
                    }
                } else {
                    b.ins().jump(target, &[]);
                }
                b.seal_block(current_test);
            }
            for (index, arm) in arms.iter().enumerate() {
                b.switch_to_block(arm_blocks[index]);
                let mut arm_values = values_for_arm(arm);
                if let Some(binding) = &arm.binding {
                    let payload_type = arm_values[binding].1.clone();
                    let payload_lanes = flat(&payload_type, l).len();
                    let decoded = decode_enum_payload(
                        b,
                        &subject_values[1..1 + payload_lanes],
                        &payload_type,
                        l,
                    );
                    // An error in the arm releases all of its variables.
                    adjust_managed_value(b, &decoded, &payload_type, true, m, l);
                    arm_values.insert(binding.clone(), (decoded, payload_type));
                }
                let (body, body_type) = lower(b, &arm.body, &arm_values, ids, m, l);
                // What a match gives is a new value, while an arm like
                // `Some(list) => list` only borrows from the subject.
                emit_retain_borrowed(b, &arm.body, &body, &body_type, m, l);
                if let Some(binding) = &arm.binding {
                    let (lanes, ty) = &arm_values[binding];
                    emit_release_one(b, lanes, ty, m, l);
                }
                if result_type.is_none() {
                    for ty in flat(&body_type, l) {
                        b.append_block_param(merge, ty);
                    }
                    result_type = Some(body_type);
                }
                b.ins().jump(merge, &body);
                b.seal_block(arm_blocks[index]);
            }
            b.seal_block(merge);
            b.switch_to_block(merge);
            let result_type = result_type.expect("a match has arms");
            (b.block_params(merge).to_vec(), result_type)
        }
        Expr::Tuple(elements) => {
            let mut values = Vec::new();
            let mut types = Vec::new();
            let operands = held();
            for element in elements {
                let (element_values, element_type) = lower_part(b, element, v, ids, m, l);
                values.extend(element_values);
                types.push(element_type);
            }
            take_held(operands);
            (values, Type::Tuple(types))
        }
        Expr::Interpolated(parts, span) => {
            locate_errors(*span);
            let pieces: Vec<_> = parts
                .iter()
                .map(|part| match part {
                    InterpolationPart::Text(text) => {
                        lower(b, &Expr::String(text.clone()), v, ids, m, l).0
                    }
                    InterpolationPart::Expr(inner) => {
                        let (value, value_type) = lower_operand(b, inner, v, ids, m, l);
                        interpolation_text(b, &value, &value_type, v, ids, m, l).to_vec()
                    }
                })
                .collect();
            (join_pieces(b, &pieces, m), Type::String)
        }
        Expr::String(value) => {
            // A header of zeros comes first, so the runtime leaves the text alone.
            let id = constant_data(m, "string", |_, data| {
                data.define(
                    [&[0; TEXT_HEADER as usize], value.as_bytes()]
                        .concat()
                        .into(),
                );
                data.set_align(8);
            })
            .expect("string definition");
            let global = m.declare_data_in_func(id, b.func);
            let data = b
                .ins()
                .symbol_value(m.target_config().pointer_type(), global);
            let pointer = b.ins().iadd_imm(data, TEXT_HEADER);
            let length = b.ins().iconst(types::I64, value.len() as i64);
            (vec![pointer, length], Type::String)
        }
        Expr::Bytes(value, span) => {
            locate_errors(*span);
            let (data, _) = lower(b, &Expr::String(value.clone()), v, ids, m, l);
            let raw = runtime_call(
                b,
                m,
                "xenith_bytes_new",
                vec![
                    AbiParam::new(m.target_config().pointer_type()),
                    AbiParam::new(types::I64),
                ],
                vec![AbiParam::new(types::I64)],
                &data,
            );
            (raw, Type::Bytes)
        }
        Expr::Call { name, type_arguments, .. } if name == super::check::EMPTY_LITERAL => {
            empty_literal(b, &type_arguments[0], m, l)
        }
        Expr::List(elements, span) => {
            locate_errors(*span);
            // The first element says what the list is of, so it is there before the list.
            let operands = held();
            let first = lower(b, &elements[0], v, ids, m, l);
            emit_retain_borrowed(b, &elements[0], &first.0, &first.1, m, l);
            hold(&first, l);
            let (first, element_type) = first;
            let (width, lanes) = return_layout(&element_type, l);
            let length = b.ins().iconst(types::I64, elements.len() as i64);
            let width_value = b.ins().iconst(types::I64, width as i64);
            let raises = unchecked_raises();
            let raw = runtime_call(
                b,
                m,
                "xenith_list_new",
                vec![AbiParam::new(types::I64), AbiParam::new(types::I64)],
                vec![AbiParam::new(types::I64)],
                &[length, width_value],
            )[0];
            // Without memory there is no list, and nowhere to put the elements.
            emit_error_check(b, v, None, m, l);
            UNCHECKED_RAISES.with(|unchecked| unchecked.set(raises));
            let list = Type::List(Box::new(element_type.clone()));
            if !references(&element_type, l).is_empty() {
                let descriptor = type_descriptor(b, m, &element_type, l);
                b.ins().store(own_flags(), descriptor, raw, 16 - TEXT_HEADER as i32);
            }
            take_held(operands);
            hold(&(vec![raw], list.clone()), l);
            let mut first = Some(first);
            for (position, element) in elements.iter().enumerate() {
                let start = LIST_DATA as i32 + position as i32 * width as i32;
                let values = first.take().unwrap_or_else(|| {
                    let (values, ty) = lower(b, element, v, ids, m, l);
                    emit_retain_borrowed(b, element, &values, &ty, m, l);
                    values
                });
                for (value, (_, field_offset)) in values.into_iter().zip(lanes.iter()) {
                    b.ins().store(MemFlags::new(), value, raw, start + *field_offset);
                }
            }
            take_held(operands);
            (vec![raw], list)
        }
        Expr::Map(pairs, span) => {
            locate_errors(*span);
            let mut entries = pairs.clone();
            entries.sort_by_key(|(key, _)| match unlocated(key) {
                Expr::String(value) => value.clone(),
                _ => String::new(),
            });
            // The first entry says what the map is of, so it is there before the map.
            let operands = held();
            let first_key = lower_operand(b, &entries[0].0, v, ids, m, l);
            let after_key = held();
            let first = lower(b, &entries[0].1, v, ids, m, l);
            emit_retain_borrowed(b, &entries[0].1, &first.0, &first.1, m, l);
            hold(&first, l);
            let (key_type, value_type) = (first_key.1, first.1);
            let mut first = Some((first_key.0, first.0));
            let (width, lanes) = return_layout(&value_type, l);
            let length = b.ins().iconst(types::I64, pairs.len() as i64);
            let width_value = b.ins().iconst(types::I64, width as i64);
            let raw = runtime_call(
                b,
                m,
                "xenith_map_new",
                vec![AbiParam::new(types::I64), AbiParam::new(types::I64)],
                vec![AbiParam::new(types::I64)],
                &[length, width_value],
            )[0];
            let map = Type::Map(Box::new(key_type), Box::new(value_type.clone()));
            describe_elements(b, m, raw, &value_type, l);
            // The map gets the value next, before anything can fail.
            take_held(after_key);
            hold(&(vec![raw], map.clone()), l);
            for (slot, (key, value)) in entries.iter().enumerate() {
                let (key, value) = first.take().unwrap_or_else(|| {
                    let key = lower_operand(b, key, v, ids, m, l).0;
                    let (lanes, ty) = lower(b, value, v, ids, m, l);
                    emit_retain_borrowed(b, value, &lanes, &ty, m, l);
                    (key, lanes)
                });
                let slot = b.ins().iconst(types::I64, slot as i64);
                let buffer = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    width,
                    3,
                ));
                let pointer = b
                    .ins()
                    .stack_addr(m.target_config().pointer_type(), buffer, 0);
                for (item, (_, field_offset)) in value.into_iter().zip(lanes.iter()) {
                    b.ins().store(MemFlags::new(), item, pointer, *field_offset);
                }
                let _ = runtime_call(
                    b,
                    m,
                    "xenith_map_put",
                    vec![
                        AbiParam::new(types::I64),
                        AbiParam::new(types::I64),
                        AbiParam::new(types::I64),
                        AbiParam::new(types::I64),
                        AbiParam::new(types::I64),
                    ],
                    vec![],
                    &[raw, slot, key[0], key[1], pointer],
                );
            }
            release_operands(b, after_key + 1, m, l);
            take_held(after_key);
            release_operands(b, operands, m, l);
            (vec![raw], map)
        }
        Expr::Neg(value) => {
            let (values, ty) = lower(b, value, v, ids, m, l);
            if ty.is_float() {
                return (vec![b.ins().fneg(values[0])], ty);
            }
            let zero: Vec<Value> = flat(&ty, l).into_iter().map(|lane| b.ins().iconst(lane, 0)).collect();
            (integer_arithmetic(b, m, v, l, '-', &zero, &values, &ty), ty)
        }
        Expr::Conditional { condition, then, otherwise } => {
            let condition = lower(b, condition, v, ids, m, l).0[0];
            let then_block = b.create_block();
            let otherwise_block = b.create_block();
            let merge = b.create_block();
            b.ins().brif(condition, then_block, &[], otherwise_block, &[]);
            let mut result_type = None;
            for (block, branch) in [(then_block, then), (otherwise_block, otherwise)] {
                b.switch_to_block(block);
                b.seal_block(block);
                let (values, ty) = lower(b, branch, v, ids, m, l);
                // Like a match arm, a value that only borrows is retained, so
                // `? :` always gives a new value.
                emit_retain_borrowed(b, branch, &values, &ty, m, l);
                if result_type.is_none() {
                    for lane in flat(&ty, l) {
                        b.append_block_param(merge, lane);
                    }
                    result_type = Some(ty);
                }
                b.ins().jump(merge, &values);
            }
            b.seal_block(merge);
            b.switch_to_block(merge);
            (b.block_params(merge).to_vec(), result_type.expect("`? :` has two values"))
        }
        Expr::Not(value) => {
            let value = lower(b, value, v, ids, m, l).0[0];
            let zero = b.ins().iconst(types::I8, 0);
            (vec![b.ins().icmp(IntCC::Equal, value, zero)], Type::Bool)
        }
        Expr::Logical(left, operator, right) => {
            let left = lower(b, left, v, ids, m, l).0[0];
            let evaluate_right = b.create_block();
            let short_circuit = b.create_block();
            let merge = b.create_block();
            b.append_block_param(merge, types::I8);
            if operator == "&&" {
                b.ins().brif(left, evaluate_right, &[], short_circuit, &[]);
            } else {
                b.ins().brif(left, short_circuit, &[], evaluate_right, &[]);
            }
            b.switch_to_block(evaluate_right);
            b.seal_block(evaluate_right);
            let right = lower(b, right, v, ids, m, l).0[0];
            b.ins().jump(merge, &[right]);
            b.switch_to_block(short_circuit);
            b.seal_block(short_circuit);
            let value = b.ins().iconst(types::I8, i64::from(operator == "||"));
            b.ins().jump(merge, &[value]);
            b.seal_block(merge);
            b.switch_to_block(merge);
            (vec![b.block_params(merge)[0]], Type::Bool)
        }
        Expr::Name(n) => {
            if let Some(value) = v.get(n) {
                return value.clone();
            }
            let callee = m.declare_func_in_func(ids[n].0, b.func);
            let env = b.ins().iconst(types::I64, 0);
            let parameters = FUNCTION_PARAMETERS
                .with(|parameters| parameters.borrow().get(n).cloned())
                .unwrap_or_default();
            (
                vec![b.ins().func_addr(types::I64, callee), env],
                Type::Function(parameters, Box::new(ids[n].1.clone())),
            )
        }
        Expr::Block(_) => unreachable!("only closures have blocks"),
        Expr::Closure {
            params,
            result,
            body,
            span,
        } => {
            locate_errors(*span);
            let mut capture_names = HashSet::new();
            collect_names(body, &mut capture_names);
            for parameter in params {
                capture_names.remove(&parameter.name);
            }
            let mut capture_names: Vec<_> = capture_names
                .into_iter()
                .filter(|name| v.contains_key(name))
                .collect();
            capture_names.sort();
            let captures = capture_names
                .iter()
                .map(|name| (name.clone(), v[name].1.clone()))
                .collect();
            let function = closure_function(m, x, captures, l);
            let callee = m.declare_func_in_func(function, b.func);
            let capture_count: usize = capture_names
                .iter()
                .map(|name| flat(&v[name].1, l).len())
                .sum();
            let capture_count = b.ins().iconst(types::I64, capture_count as i64);
            let env = runtime_call(
                b,
                m,
                "xenith_closure_new",
                vec![AbiParam::new(types::I64)],
                vec![AbiParam::new(types::I64)],
                &[capture_count],
            )[0];
            let mut slot_index = 0;
            let mut captured = Vec::new();
            for capture in capture_names.iter() {
                let (values, ty) = &v[capture];
                adjust_managed_value(b, values, ty, true, m, l);
                captured.push(ty.clone());
                for (lane_type, value) in flat(&v[capture].1, l).into_iter().zip(&v[capture].0) {
                    let stored = match lane_type {
                        lane if lane == types::I32 => b.ins().sextend(types::I64, *value),
                        lane if lane == types::I8 => b.ins().uextend(types::I64, *value),
                        lane if lane == types::F64 => {
                            b.ins().bitcast(types::I64, MemFlags::new(), *value)
                        }
                        _ => *value,
                    };
                    let slot = b.ins().iconst(types::I64, i64::from(slot_index));
                    let _ = runtime_call(
                        b,
                        m,
                        "xenith_closure_set",
                        vec![
                            AbiParam::new(types::I64),
                            AbiParam::new(types::I64),
                            AbiParam::new(types::I64),
                        ],
                        vec![],
                        &[env, slot, stored],
                    );
                    slot_index += 1;
                }
            }
            let captured = references(&Type::Tuple(captured), l);
            if !captured.is_empty() {
                let offsets: Vec<i32> = (0..slot_index).map(|slot| slot * 8).collect();
                let descriptor = descriptor(b, m, &captured, &offsets);
                let _ = runtime_call(
                    b,
                    m,
                    "xenith_closure_set_descriptor",
                    vec![AbiParam::new(types::I64); 2],
                    vec![],
                    &[env, descriptor],
                );
            }
            (
                vec![b.ins().func_addr(types::I64, callee), env],
                Type::Function(
                    params
                        .iter()
                        .map(|parameter| parameter.ty.clone())
                        .collect(),
                    Box::new(result.clone()),
                ),
            )
        }
        Expr::StructLiteral { name, fields } => {
            let mut out = vec![];
            let operands = held();
            for (field, field_type) in &l[name].fields {
                // Lowered against the field's type, so an empty list or map
                // gets the field's element type.
                let value = &fields.iter().find(|(n, _)| n == field).unwrap().1;
                let lowered = lower_binding(b, value, Some(field_type), v, ids, m, l);
                // The struct owns its fields: a value borrowed from a name
                // or another struct gains a reference, as list elements and
                // enum payloads do.
                emit_retain_borrowed(b, value, &lowered.0, &lowered.1, m, l);
                hold(&lowered, l);
                out.extend(lowered.0);
            }
            take_held(operands);
            (out, Type::Named(name.clone()))
        }
        Expr::Field { base, name } => {
            let (a, t) = lower_operand(b, base, v, ids, m, l);
            let Type::Named(s) = t else { unreachable!() };
            let mut offset = 0;
            for (field, ty) in &l[&s].fields {
                let width = flat(ty, l).len();
                if field == name {
                    let lanes = a[offset..offset + width].to_vec();
                    // The rest of a temporary struct is released.
                    if is_owned(base) {
                        adjust_managed_value(b, &lanes, ty, true, m, l);
                    }
                    return (lanes, ty.clone());
                }
                offset += width;
            }
            unreachable!()
        }
        Expr::Index { base, index, span } => {
            locate_errors(*span);
            let (raw, collection_type) = lower_operand(b, base, v, ids, m, l);
            let base_is_owned = is_owned(base);
            let base_type = collection_type.clone();
            let index_expr = index.as_ref();
            let index = lower_operand(b, index_expr, v, ids, m, l).0;
            let (element_type, pointer) = match collection_type {
                Type::List(element) => {
                    let width = return_layout(&element, l).0;
                    let pointer = list_element(b, m, v, l, raw[0], index[0], width);
                    (*element, pointer)
                }
                Type::Bytes => {
                    let pointer = list_element(b, m, v, l, raw[0], index[0], 1);
                    (Type::Bytes, pointer)
                }
                Type::Map(_, value) => {
                    let pointer = runtime_call(
                        b,
                        m,
                        "xenith_map_at",
                        vec![
                            AbiParam::new(types::I64),
                            AbiParam::new(types::I64),
                            AbiParam::new(types::I64),
                        ],
                        vec![AbiParam::new(types::I64)],
                        &[raw[0], index[0], index[1]],
                    )[0];
                    (*value, pointer)
                }
                Type::Tuple(elements) => {
                    let Expr::Int(position, ..) = unlocated(index_expr) else {
                        unreachable!()
                    };
                    let position = usize::try_from(*position).unwrap_or(0);
                    let mut offset = 0;
                    let mut selected = None;
                    for (current, element) in elements.iter().enumerate() {
                        let width = flat(element, l).len();
                        if current == position {
                            selected = Some((element.clone(), offset));
                        }
                        offset += width;
                    }
                    let (element, offset) = selected.expect("checked tuple index");
                    let lanes = raw[offset..offset + flat(&element, l).len()].to_vec();
                    if base_is_owned {
                        adjust_managed_value(b, &lanes, &element, true, m, l);
                    }
                    return (lanes, element);
                }
                _ => unreachable!(),
            };
            if base_type == Type::Bytes {
                let byte = b.ins().load(types::I8, MemFlags::new(), pointer, 0);
                return (vec![b.ins().uextend(types::I32, byte)], Type::I32);
            }
            let (_, lanes) = return_layout(&element_type, l);
            let values: Vec<Value> = lanes
                .into_iter()
                .map(|(ty, offset)| b.ins().load(ty, MemFlags::new(), pointer, offset))
                .collect();
            // The collection is a temporary and owns the references in its elements. The
            // element taken out needs its own.
            if base_is_owned {
                adjust_managed_value(b, &values, &element_type, true, m, l);
            }
            (values, element_type)
        }
        Expr::Call {
            name,
            arguments,
            span,
            ..
        } => {
            locate_errors(*span);
            if name == "range" && !ids.contains_key(name) {
                let (start, element) = lower_operand(b, &arguments[0], v, ids, m, l);
                let end = lower_operand(b, &arguments[1], v, ids, m, l).0;
                let (runtime, lane) = if element == Type::I64 {
                    ("xenith_list_range_i64", types::I64)
                } else {
                    ("xenith_list_range_i32", types::I32)
                };
                let list = runtime_call(
                    b,
                    m,
                    runtime,
                    vec![AbiParam::new(lane); 2],
                    vec![AbiParam::new(types::I64)],
                    &[start[0], end[0]],
                )[0];
                return (vec![list], Type::List(Box::new(element)));
            }
            if super::check::conversion(name).is_some() && !ids.contains_key(name) {
                let target = super::check::conversion(name).expect("checked above");
                let (value, source_type) = lower_operand(b, &arguments[0], v, ids, m, l);
                return (convert(b, m, v, l, value, &source_type, &target), target);
            }
            if name == "__xenith_map_key" {
                let (map, _) = lower_operand(b, &arguments[0], v, ids, m, l);
                let index_value = lower_operand(b, &arguments[1], v, ids, m, l).0[0];
                let index = b.ins().sextend(types::I64, index_value);
                let pointer = runtime_call(
                    b,
                    m,
                    "xenith_map_key_at",
                    vec![AbiParam::new(types::I64), AbiParam::new(types::I64)],
                    vec![AbiParam::new(types::I64)],
                    &[map[0], index],
                )[0];
                let length = runtime_call(
                    b,
                    m,
                    "xenith_map_key_len_at",
                    vec![AbiParam::new(types::I64), AbiParam::new(types::I64)],
                    vec![AbiParam::new(types::I64)],
                    &[map[0], index],
                )[0];
                return (vec![pointer, length], Type::String);
            }
            if name == "fs_read" {
                let path = lower_operand(b, &arguments[0], v, ids, m, l).0;
                let data_ptr = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let data_len = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let error_ptr = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let error_len = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let args = [
                    path[0],
                    path[1],
                    b.ins().stack_addr(types::I64, data_ptr, 0),
                    b.ins().stack_addr(types::I64, data_len, 0),
                    b.ins().stack_addr(types::I64, error_ptr, 0),
                    b.ins().stack_addr(types::I64, error_len, 0),
                ];
                let _ = runtime_call(
                    b,
                    m,
                    "xenith_fs_read",
                    vec![AbiParam::new(types::I64); 6],
                    vec![],
                    &args,
                );
                return (
                    vec![
                        b.ins().load(types::I64, MemFlags::new(), args[2], 0),
                        b.ins().load(types::I64, MemFlags::new(), args[3], 0),
                        b.ins().load(types::I64, MemFlags::new(), args[4], 0),
                        b.ins().load(types::I64, MemFlags::new(), args[5], 0),
                    ],
                    Type::Tuple(vec![Type::String, Type::String]),
                );
            }
            if name == "fs_write" {
                let path = lower_operand(b, &arguments[0], v, ids, m, l).0;
                let data = lower_operand(b, &arguments[1], v, ids, m, l).0;
                let error_ptr = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let error_len = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let args = [
                    path[0],
                    path[1],
                    data[0],
                    data[1],
                    b.ins().stack_addr(types::I64, error_ptr, 0),
                    b.ins().stack_addr(types::I64, error_len, 0),
                ];
                let _ = runtime_call(
                    b,
                    m,
                    "xenith_fs_write",
                    vec![AbiParam::new(types::I64); 6],
                    vec![],
                    &args,
                );
                return (
                    vec![
                        b.ins().load(types::I64, MemFlags::new(), args[4], 0),
                        b.ins().load(types::I64, MemFlags::new(), args[5], 0),
                    ],
                    Type::String,
                );
            }
            if name == "fs_append" {
                let path = lower_operand(b, &arguments[0], v, ids, m, l).0;
                let data = lower_operand(b, &arguments[1], v, ids, m, l).0;
                let error_ptr = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let error_len = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let args = [
                    path[0],
                    path[1],
                    data[0],
                    data[1],
                    b.ins().stack_addr(types::I64, error_ptr, 0),
                    b.ins().stack_addr(types::I64, error_len, 0),
                ];
                let _ = runtime_call(
                    b,
                    m,
                    "xenith_fs_append",
                    vec![AbiParam::new(types::I64); 6],
                    vec![],
                    &args,
                );
                return (
                    vec![
                        b.ins().load(types::I64, MemFlags::new(), args[4], 0),
                        b.ins().load(types::I64, MemFlags::new(), args[5], 0),
                    ],
                    Type::String,
                );
            }
            if name == "fs_write_bytes" || name == "fs_append_bytes" {
                let path = lower_operand(b, &arguments[0], v, ids, m, l).0;
                let data = lower_operand(b, &arguments[1], v, ids, m, l).0;
                let error_ptr = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let error_len = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let args = [
                    path[0],
                    path[1],
                    data[0],
                    b.ins().stack_addr(types::I64, error_ptr, 0),
                    b.ins().stack_addr(types::I64, error_len, 0),
                ];
                let runtime_name = if name == "fs_write_bytes" {
                    "xenith_fs_write_bytes"
                } else {
                    "xenith_fs_append_bytes"
                };
                let _ = runtime_call(
                    b,
                    m,
                    runtime_name,
                    vec![AbiParam::new(types::I64); 5],
                    vec![],
                    &args,
                );
                return (
                    vec![
                        b.ins().load(types::I64, MemFlags::new(), args[3], 0),
                        b.ins().load(types::I64, MemFlags::new(), args[4], 0),
                    ],
                    Type::String,
                );
            }
            if name == "fs_read_bytes" {
                let path = lower_operand(b, &arguments[0], v, ids, m, l).0;
                let data_ptr = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let error_ptr = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let error_len = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let args = [
                    path[0],
                    path[1],
                    b.ins().stack_addr(types::I64, data_ptr, 0),
                    b.ins().stack_addr(types::I64, error_ptr, 0),
                    b.ins().stack_addr(types::I64, error_len, 0),
                ];
                let _ = runtime_call(
                    b,
                    m,
                    "xenith_fs_read_bytes",
                    vec![AbiParam::new(types::I64); 5],
                    vec![],
                    &args,
                );
                return (
                    vec![
                        b.ins().load(types::I64, MemFlags::new(), args[2], 0),
                        b.ins().load(types::I64, MemFlags::new(), args[3], 0),
                        b.ins().load(types::I64, MemFlags::new(), args[4], 0),
                    ],
                    Type::Tuple(vec![Type::Bytes, Type::String]),
                );
            }
            if name == "fs_remove" {
                let path = lower_operand(b, &arguments[0], v, ids, m, l).0;
                let error_ptr = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let error_len = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let args = [
                    path[0],
                    path[1],
                    b.ins().stack_addr(types::I64, error_ptr, 0),
                    b.ins().stack_addr(types::I64, error_len, 0),
                ];
                let _ = runtime_call(
                    b,
                    m,
                    "xenith_fs_remove",
                    vec![AbiParam::new(types::I64); 4],
                    vec![],
                    &args,
                );
                return (
                    vec![
                        b.ins().load(types::I64, MemFlags::new(), args[2], 0),
                        b.ins().load(types::I64, MemFlags::new(), args[3], 0),
                    ],
                    Type::String,
                );
            }
            if name == "fs_create_dir" || name == "fs_remove_dir" {
                let path = lower_operand(b, &arguments[0], v, ids, m, l).0;
                let error_ptr = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let error_len = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let args = [
                    path[0],
                    path[1],
                    b.ins().stack_addr(types::I64, error_ptr, 0),
                    b.ins().stack_addr(types::I64, error_len, 0),
                ];
                let runtime_name = if name == "fs_create_dir" {
                    "xenith_fs_create_dir"
                } else {
                    "xenith_fs_remove_dir"
                };
                let _ = runtime_call(
                    b,
                    m,
                    runtime_name,
                    vec![AbiParam::new(types::I64); 4],
                    vec![],
                    &args,
                );
                return (
                    vec![
                        b.ins().load(types::I64, MemFlags::new(), args[2], 0),
                        b.ins().load(types::I64, MemFlags::new(), args[3], 0),
                    ],
                    Type::String,
                );
            }
            if name == "fs_list" {
                let path = lower_operand(b, &arguments[0], v, ids, m, l).0;
                let data_ptr = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let error_ptr = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let error_len = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let args = [
                    path[0],
                    path[1],
                    b.ins().stack_addr(types::I64, data_ptr, 0),
                    b.ins().stack_addr(types::I64, error_ptr, 0),
                    b.ins().stack_addr(types::I64, error_len, 0),
                ];
                let _ = runtime_call(
                    b,
                    m,
                    "xenith_fs_list",
                    vec![AbiParam::new(types::I64); 5],
                    vec![],
                    &args,
                );
                return (
                    vec![
                        b.ins().load(types::I64, MemFlags::new(), args[2], 0),
                        b.ins().load(types::I64, MemFlags::new(), args[3], 0),
                        b.ins().load(types::I64, MemFlags::new(), args[4], 0),
                    ],
                    Type::Tuple(vec![Type::List(Box::new(Type::String)), Type::String]),
                );
            }
            if name == "fs_exists" || name == "fs_is_file" || name == "fs_is_dir" {
                let path = lower_operand(b, &arguments[0], v, ids, m, l).0;
                let runtime_name = match name.as_str() {
                    "fs_exists" => "xenith_fs_exists",
                    "fs_is_file" => "xenith_fs_is_file",
                    _ => "xenith_fs_is_dir",
                };
                let value = runtime_call(
                    b,
                    m,
                    runtime_name,
                    vec![AbiParam::new(types::I64); 2],
                    vec![AbiParam::new(types::I8)],
                    &path,
                )[0];
                return (vec![value], Type::Bool);
            }
            if name == "fs_size" {
                let path = lower_operand(b, &arguments[0], v, ids, m, l).0;
                let size = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let error_ptr = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let error_len = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let args = [
                    path[0],
                    path[1],
                    b.ins().stack_addr(types::I64, size, 0),
                    b.ins().stack_addr(types::I64, error_ptr, 0),
                    b.ins().stack_addr(types::I64, error_len, 0),
                ];
                let _ = runtime_call(
                    b,
                    m,
                    "xenith_fs_size",
                    vec![AbiParam::new(types::I64); 5],
                    vec![],
                    &args,
                );
                return (
                    vec![
                        b.ins().load(types::I64, MemFlags::new(), args[2], 0),
                        b.ins().load(types::I64, MemFlags::new(), args[3], 0),
                        b.ins().load(types::I64, MemFlags::new(), args[4], 0),
                    ],
                    Type::Tuple(vec![Type::I64, Type::String]),
                );
            }
            if name == "env_get" {
                let key = lower_operand(b, &arguments[0], v, ids, m, l).0;
                let value_ptr = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let value_len = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let found = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    1,
                    3,
                ));
                let args = [
                    key[0],
                    key[1],
                    b.ins().stack_addr(types::I64, value_ptr, 0),
                    b.ins().stack_addr(types::I64, value_len, 0),
                    b.ins().stack_addr(types::I64, found, 0),
                ];
                let _ = runtime_call(
                    b,
                    m,
                    "xenith_env_get",
                    vec![AbiParam::new(types::I64); 5],
                    vec![],
                    &args,
                );
                return (
                    vec![
                        b.ins().load(types::I64, MemFlags::new(), args[2], 0),
                        b.ins().load(types::I64, MemFlags::new(), args[3], 0),
                        b.ins().load(types::I8, MemFlags::new(), args[4], 0),
                    ],
                    Type::Tuple(vec![Type::String, Type::Bool]),
                );
            }
            if name == "config_load" {
                let path = lower_operand(b, &arguments[0], v, ids, m, l).0;
                let value = runtime_call(
                    b,
                    m,
                    "xenith_config_load",
                    vec![AbiParam::new(types::I64); 2],
                    vec![AbiParam::new(types::I64)],
                    &path,
                )[0];
                return (vec![value], Type::I64);
            }
            if name == "config_get_string" || name == "config_required" {
                let config = lower_operand(b, &arguments[0], v, ids, m, l).0[0];
                let key = lower_operand(b, &arguments[1], v, ids, m, l).0;
                let value_ptr = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let value_len = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                if name == "config_get_string" {
                    let fallback = lower_operand(b, &arguments[2], v, ids, m, l).0;
                    let args = [
                        config,
                        key[0],
                        key[1],
                        fallback[0],
                        fallback[1],
                        b.ins().stack_addr(types::I64, value_ptr, 0),
                        b.ins().stack_addr(types::I64, value_len, 0),
                    ];
                    let _ = runtime_call(
                        b,
                        m,
                        "xenith_config_get_string",
                        vec![AbiParam::new(types::I64); 7],
                        vec![],
                        &args,
                    );
                } else {
                    let args = [
                        config,
                        key[0],
                        key[1],
                        b.ins().stack_addr(types::I64, value_ptr, 0),
                        b.ins().stack_addr(types::I64, value_len, 0),
                    ];
                    let _ = runtime_call(
                        b,
                        m,
                        "xenith_config_required",
                        vec![AbiParam::new(types::I64); 5],
                        vec![],
                        &args,
                    );
                }
                let value_ptr_addr = b.ins().stack_addr(types::I64, value_ptr, 0);
                let value_len_addr = b.ins().stack_addr(types::I64, value_len, 0);
                return (
                    vec![
                        b.ins().load(types::I64, MemFlags::new(), value_ptr_addr, 0),
                        b.ins().load(types::I64, MemFlags::new(), value_len_addr, 0),
                    ],
                    Type::String,
                );
            }
            if name == "config_get_i32" || name == "config_get_i64" || name == "config_get_bool" {
                let config = lower_operand(b, &arguments[0], v, ids, m, l).0[0];
                let key = lower_operand(b, &arguments[1], v, ids, m, l).0;
                let fallback = lower_operand(b, &arguments[2], v, ids, m, l).0[0];
                let (runtime_name, result_type) = match name.as_str() {
                    "config_get_i32" => ("xenith_config_get_i32", types::I32),
                    "config_get_i64" => ("xenith_config_get_i64", types::I64),
                    _ => ("xenith_config_get_bool", types::I8),
                };
                let value = runtime_call(
                    b,
                    m,
                    runtime_name,
                    vec![
                        AbiParam::new(types::I64),
                        AbiParam::new(types::I64),
                        AbiParam::new(types::I64),
                        AbiParam::new(result_type),
                    ],
                    vec![AbiParam::new(result_type)],
                    &[config, key[0], key[1], fallback],
                )[0];
                let result = if name == "config_get_i32" {
                    Type::I32
                } else if name == "config_get_i64" {
                    Type::I64
                } else {
                    Type::Bool
                };
                return (vec![value], result);
            }
            if name == "config_close" {
                let config = lower_operand(b, &arguments[0], v, ids, m, l).0[0];
                let _ = runtime_call(
                    b,
                    m,
                    "xenith_config_close",
                    vec![AbiParam::new(types::I64)],
                    vec![],
                    &[config],
                );
                return (vec![b.ins().iconst(types::I8, 0)], Type::Null);
            }
            if name == "tcp_bind" {
                let address = lower_operand(b, &arguments[0], v, ids, m, l).0;
                let backlog = lower_operand(b, &arguments[1], v, ids, m, l).0[0];
                let value = runtime_call(
                    b,
                    m,
                    "xenith_tcp_bind",
                    vec![AbiParam::new(types::I64); 3],
                    vec![AbiParam::new(types::I64)],
                    &[address[0], address[1], backlog],
                )[0];
                return (vec![value], Type::I64);
            }
            if name == "time_unix_seconds"
                || name == "time_unix_millis"
                || name == "time_monotonic_millis"
            {
                let symbol = match name.as_str() {
                    "time_unix_seconds" => "xenith_time_unix_seconds",
                    "time_unix_millis" => "xenith_time_unix_millis",
                    _ => "xenith_time_monotonic_millis",
                };
                let value =
                    runtime_call(b, m, symbol, vec![], vec![AbiParam::new(types::I64)], &[])[0];
                return (vec![value], Type::I64);
            }
            if name == "time_sleep_millis" {
                let milliseconds = lower_operand(b, &arguments[0], v, ids, m, l).0[0];
                let _ = runtime_call(
                    b,
                    m,
                    "xenith_time_sleep_millis",
                    vec![AbiParam::new(types::I64)],
                    vec![],
                    &[milliseconds],
                );
                return (vec![b.ins().iconst(types::I8, 0)], Type::Null);
            }
            if name == "random_integer" {
                let minimum = lower_operand(b, &arguments[0], v, ids, m, l).0[0];
                let maximum = lower_operand(b, &arguments[1], v, ids, m, l).0[0];
                let value = runtime_call(
                    b,
                    m,
                    "xenith_random_integer",
                    vec![AbiParam::new(types::I64); 2],
                    vec![AbiParam::new(types::I64)],
                    &[minimum, maximum],
                )[0];
                return (vec![value], Type::I64);
            }
            if name == "random_bytes" {
                let length = lower_operand(b, &arguments[0], v, ids, m, l).0[0];
                let value = runtime_call(
                    b,
                    m,
                    "xenith_random_bytes",
                    vec![AbiParam::new(types::I64)],
                    vec![AbiParam::new(m.target_config().pointer_type())],
                    &[length],
                )[0];
                return (vec![value], Type::Bytes);
            }
            if name == "tcp_accept" {
                let listener = lower_operand(b, &arguments[0], v, ids, m, l).0[0];
                let value = runtime_call(
                    b,
                    m,
                    "xenith_tcp_accept",
                    vec![AbiParam::new(types::I64)],
                    vec![AbiParam::new(types::I64)],
                    &[listener],
                )[0];
                return (vec![value], Type::I64);
            }
            if name == "tcp_read" {
                let connection = lower_operand(b, &arguments[0], v, ids, m, l).0[0];
                let maximum = lower_operand(b, &arguments[1], v, ids, m, l).0[0];
                let data_ptr = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let error_ptr = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let error_len = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let args = [
                    connection,
                    maximum,
                    b.ins().stack_addr(types::I64, data_ptr, 0),
                    b.ins().stack_addr(types::I64, error_ptr, 0),
                    b.ins().stack_addr(types::I64, error_len, 0),
                ];
                let _ = runtime_call(
                    b,
                    m,
                    "xenith_tcp_read",
                    vec![AbiParam::new(types::I64); 5],
                    vec![],
                    &args,
                );
                return (
                    vec![
                        b.ins().load(types::I64, MemFlags::new(), args[2], 0),
                        b.ins().load(types::I64, MemFlags::new(), args[3], 0),
                        b.ins().load(types::I64, MemFlags::new(), args[4], 0),
                    ],
                    Type::Tuple(vec![Type::Bytes, Type::String]),
                );
            }
            if name == "tcp_write" {
                let connection = lower_operand(b, &arguments[0], v, ids, m, l).0[0];
                let body = lower_operand(b, &arguments[1], v, ids, m, l).0;
                let error_ptr = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let error_len = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let args = [
                    connection,
                    body[0],
                    b.ins().stack_addr(types::I64, error_ptr, 0),
                    b.ins().stack_addr(types::I64, error_len, 0),
                ];
                let _ = runtime_call(
                    b,
                    m,
                    "xenith_tcp_write",
                    vec![AbiParam::new(types::I64); 4],
                    vec![],
                    &args,
                );
                return (
                    vec![
                        b.ins().load(types::I64, MemFlags::new(), args[2], 0),
                        b.ins().load(types::I64, MemFlags::new(), args[3], 0),
                    ],
                    Type::String,
                );
            }
            if name == "tcp_close" {
                let connection = lower_operand(b, &arguments[0], v, ids, m, l).0[0];
                let _ = runtime_call(
                    b,
                    m,
                    "xenith_tcp_close",
                    vec![AbiParam::new(types::I64)],
                    vec![],
                    &[connection],
                );
                return (vec![b.ins().iconst(types::I8, 0)], Type::Null);
            }
            if name == "tcp_connect" {
                let address = lower_operand(b, &arguments[0], v, ids, m, l).0;
                let value = runtime_call(
                    b,
                    m,
                    "xenith_tcp_connect",
                    vec![AbiParam::new(types::I64); 2],
                    vec![AbiParam::new(types::I64)],
                    &[address[0], address[1]],
                )[0];
                return (vec![value], Type::I64);
            }
            if name == "tcp_timeout" {
                let connection = lower_operand(b, &arguments[0], v, ids, m, l).0[0];
                let read_ms = lower_operand(b, &arguments[1], v, ids, m, l).0[0];
                let write_ms = lower_operand(b, &arguments[2], v, ids, m, l).0[0];
                let error_ptr = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let error_len = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let args = [
                    connection,
                    read_ms,
                    write_ms,
                    b.ins().stack_addr(types::I64, error_ptr, 0),
                    b.ins().stack_addr(types::I64, error_len, 0),
                ];
                let _ = runtime_call(
                    b,
                    m,
                    "xenith_tcp_timeout",
                    vec![AbiParam::new(types::I64); 5],
                    vec![],
                    &args,
                );
                return (
                    vec![
                        b.ins().load(types::I64, MemFlags::new(), args[3], 0),
                        b.ins().load(types::I64, MemFlags::new(), args[4], 0),
                    ],
                    Type::String,
                );
            }
            if name == "tcp_local" || name == "tcp_peer" {
                let connection = lower_operand(b, &arguments[0], v, ids, m, l).0[0];
                let output_ptr = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let output_len = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let args = [
                    connection,
                    b.ins().stack_addr(types::I64, output_ptr, 0),
                    b.ins().stack_addr(types::I64, output_len, 0),
                ];
                let symbol = if name == "tcp_local" {
                    "xenith_tcp_local"
                } else {
                    "xenith_tcp_peer"
                };
                let _ = runtime_call(
                    b,
                    m,
                    symbol,
                    vec![AbiParam::new(types::I64); 3],
                    vec![],
                    &args,
                );
                return (
                    vec![
                        b.ins().load(types::I64, MemFlags::new(), args[1], 0),
                        b.ins().load(types::I64, MemFlags::new(), args[2], 0),
                    ],
                    Type::String,
                );
            }
            if name == "tcp_poller" {
                let value = runtime_call(
                    b,
                    m,
                    "xenith_tcp_poller",
                    vec![],
                    vec![AbiParam::new(types::I64)],
                    &[],
                )[0];
                return (vec![value], Type::I64);
            }
            if name == "tcp_watch" || name == "tcp_unwatch" {
                let poller = lower_operand(b, &arguments[0], v, ids, m, l).0[0];
                let socket = lower_operand(b, &arguments[1], v, ids, m, l).0[0];
                let symbol = if name == "tcp_watch" {
                    "xenith_tcp_watch"
                } else {
                    "xenith_tcp_unwatch"
                };
                let _ = runtime_call(
                    b,
                    m,
                    symbol,
                    vec![AbiParam::new(types::I64); 2],
                    vec![],
                    &[poller, socket],
                );
                return (vec![b.ins().iconst(types::I8, 0)], Type::Null);
            }
            if name == "tcp_ready" {
                let poller = lower_operand(b, &arguments[0], v, ids, m, l).0[0];
                let maximum = lower_operand(b, &arguments[1], v, ids, m, l).0[0];
                let timeout_ms = lower_operand(b, &arguments[2], v, ids, m, l).0[0];
                let raw = runtime_call(
                    b,
                    m,
                    "xenith_tcp_ready",
                    vec![AbiParam::new(types::I64); 3],
                    vec![AbiParam::new(types::I64)],
                    &[poller, maximum, timeout_ms],
                )[0];
                return (vec![raw], Type::List(Box::new(Type::I64)));
            }
            if name == "json_validate" || name == "json_escape" {
                let value = lower_operand(b, &arguments[0], v, ids, m, l).0;
                if name == "json_validate" {
                    let error_ptr = b.create_sized_stack_slot(StackSlotData::new(
                        StackSlotKind::ExplicitSlot,
                        8,
                        3,
                    ));
                    let error_len = b.create_sized_stack_slot(StackSlotData::new(
                        StackSlotKind::ExplicitSlot,
                        8,
                        3,
                    ));
                    let args = [
                        value[0],
                        value[1],
                        b.ins().stack_addr(types::I64, error_ptr, 0),
                        b.ins().stack_addr(types::I64, error_len, 0),
                    ];
                    let _ = runtime_call(
                        b,
                        m,
                        "xenith_json_validate",
                        vec![AbiParam::new(types::I64); 4],
                        vec![],
                        &args,
                    );
                    return (
                        vec![
                            b.ins().load(types::I64, MemFlags::new(), args[2], 0),
                            b.ins().load(types::I64, MemFlags::new(), args[3], 0),
                        ],
                        Type::String,
                    );
                }
                if name == "json_escape" {
                    let output_ptr = b.create_sized_stack_slot(StackSlotData::new(
                        StackSlotKind::ExplicitSlot,
                        8,
                        3,
                    ));
                    let output_len = b.create_sized_stack_slot(StackSlotData::new(
                        StackSlotKind::ExplicitSlot,
                        8,
                        3,
                    ));
                    let args = [
                        value[0],
                        value[1],
                        b.ins().stack_addr(types::I64, output_ptr, 0),
                        b.ins().stack_addr(types::I64, output_len, 0),
                    ];
                    let _ = runtime_call(
                        b,
                        m,
                        "xenith_json_escape",
                        vec![AbiParam::new(types::I64); 4],
                        vec![],
                        &args,
                    );
                    return (
                        vec![
                            b.ins().load(types::I64, MemFlags::new(), args[2], 0),
                            b.ins().load(types::I64, MemFlags::new(), args[3], 0),
                        ],
                        Type::String,
                    );
                }
            }
            if name == "json_format" {
                let body = lower_operand(b, &arguments[0], v, ids, m, l).0;
                let output = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let output_len = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let error = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let error_len = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let args = [
                    body[0],
                    body[1],
                    b.ins().stack_addr(types::I64, output, 0),
                    b.ins().stack_addr(types::I64, output_len, 0),
                    b.ins().stack_addr(types::I64, error, 0),
                    b.ins().stack_addr(types::I64, error_len, 0),
                ];
                let _ = runtime_call(
                    b,
                    m,
                    "xenith_json_format",
                    vec![AbiParam::new(types::I64); 6],
                    vec![],
                    &args,
                );
                return (
                    vec![
                        b.ins().load(types::I64, MemFlags::new(), args[2], 0),
                        b.ins().load(types::I64, MemFlags::new(), args[3], 0),
                        b.ins().load(types::I64, MemFlags::new(), args[4], 0),
                        b.ins().load(types::I64, MemFlags::new(), args[5], 0),
                    ],
                    Type::Tuple(vec![Type::String, Type::String]),
                );
            }
            if name == "json_object_new" || name == "json_array_new" {
                let output = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let output_len = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let args = [
                    b.ins().stack_addr(types::I64, output, 0),
                    b.ins().stack_addr(types::I64, output_len, 0),
                ];
                let symbol = if name == "json_object_new" {
                    "xenith_json_object_new"
                } else {
                    "xenith_json_array_new"
                };
                let _ = runtime_call(
                    b,
                    m,
                    symbol,
                    vec![AbiParam::new(types::I64); 2],
                    vec![],
                    &args,
                );
                return (
                    vec![
                        b.ins().load(types::I64, MemFlags::new(), args[0], 0),
                        b.ins().load(types::I64, MemFlags::new(), args[1], 0),
                    ],
                    Type::String,
                );
            }
            if name == "json_object_set" {
                let value = lower_operand(b, &arguments[0], v, ids, m, l).0;
                let key = lower_operand(b, &arguments[1], v, ids, m, l).0;
                let child = lower_operand(b, &arguments[2], v, ids, m, l).0;
                let output = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let output_len = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let error = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let error_len = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let args = [
                    value[0],
                    value[1],
                    key[0],
                    key[1],
                    child[0],
                    child[1],
                    b.ins().stack_addr(types::I64, output, 0),
                    b.ins().stack_addr(types::I64, output_len, 0),
                    b.ins().stack_addr(types::I64, error, 0),
                    b.ins().stack_addr(types::I64, error_len, 0),
                ];
                let _ = runtime_call(
                    b,
                    m,
                    "xenith_json_object_set",
                    vec![AbiParam::new(types::I64); 10],
                    vec![],
                    &args,
                );
                return (
                    vec![
                        b.ins().load(types::I64, MemFlags::new(), args[6], 0),
                        b.ins().load(types::I64, MemFlags::new(), args[7], 0),
                        b.ins().load(types::I64, MemFlags::new(), args[8], 0),
                        b.ins().load(types::I64, MemFlags::new(), args[9], 0),
                    ],
                    Type::Tuple(vec![Type::String, Type::String]),
                );
            }
            if name == "json_object_remove"
                || name == "json_keys"
                || name == "json_array_append"
                || name == "json_array_set"
                || name == "json_array_remove"
            {
                let value = lower_operand(b, &arguments[0], v, ids, m, l).0;
                let output = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let output_len = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let error = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let error_len = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let mut args = vec![value[0], value[1]];
                if name == "json_object_remove" {
                    let key = lower_operand(b, &arguments[1], v, ids, m, l).0;
                    args.extend([key[0], key[1]]);
                } else if name == "json_array_append" {
                    let child = lower_operand(b, &arguments[1], v, ids, m, l).0;
                    args.extend([child[0], child[1]]);
                } else if name == "json_array_set" {
                    let index = lower_operand(b, &arguments[1], v, ids, m, l).0[0];
                    let child = lower_operand(b, &arguments[2], v, ids, m, l).0;
                    args.extend([index, child[0], child[1]]);
                } else if name == "json_array_remove" {
                    let index = lower_operand(b, &arguments[1], v, ids, m, l).0[0];
                    args.push(index);
                }
                args.extend([
                    b.ins().stack_addr(types::I64, output, 0),
                    b.ins().stack_addr(types::I64, output_len, 0),
                    b.ins().stack_addr(types::I64, error, 0),
                    b.ins().stack_addr(types::I64, error_len, 0),
                ]);
                let symbol = match name.as_str() {
                    "json_object_remove" => "xenith_json_object_remove",
                    "json_keys" => "xenith_json_keys",
                    "json_array_append" => "xenith_json_array_append",
                    "json_array_remove" => "xenith_json_array_remove",
                    _ => "xenith_json_array_set",
                };
                let _ = runtime_call(
                    b,
                    m,
                    symbol,
                    vec![AbiParam::new(types::I64); args.len()],
                    vec![],
                    &args,
                );
                let output_index = args.len() - 4;
                return (
                    vec![
                        b.ins()
                            .load(types::I64, MemFlags::new(), args[output_index], 0),
                        b.ins()
                            .load(types::I64, MemFlags::new(), args[output_index + 1], 0),
                        b.ins()
                            .load(types::I64, MemFlags::new(), args[output_index + 2], 0),
                        b.ins()
                            .load(types::I64, MemFlags::new(), args[output_index + 3], 0),
                    ],
                    Type::Tuple(vec![Type::String, Type::String]),
                );
            }
            if name == "json_size" {
                let value = lower_operand(b, &arguments[0], v, ids, m, l).0;
                let output = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let error = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let error_len = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let args = [
                    value[0],
                    value[1],
                    b.ins().stack_addr(types::I64, output, 0),
                    b.ins().stack_addr(types::I64, error, 0),
                    b.ins().stack_addr(types::I64, error_len, 0),
                ];
                let _ = runtime_call(
                    b,
                    m,
                    "xenith_json_size",
                    vec![AbiParam::new(types::I64); 5],
                    vec![],
                    &args,
                );
                return (
                    vec![
                        b.ins().load(types::I64, MemFlags::new(), args[2], 0),
                        b.ins().load(types::I64, MemFlags::new(), args[3], 0),
                        b.ins().load(types::I64, MemFlags::new(), args[4], 0),
                    ],
                    Type::Tuple(vec![Type::I64, Type::String]),
                );
            }
            if name == "json_float" {
                let value = lower_operand(b, &arguments[0], v, ids, m, l).0;
                let output = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let error = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let error_len = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let args = [
                    value[0],
                    value[1],
                    b.ins().stack_addr(types::I64, output, 0),
                    b.ins().stack_addr(types::I64, error, 0),
                    b.ins().stack_addr(types::I64, error_len, 0),
                ];
                let _ = runtime_call(
                    b,
                    m,
                    "xenith_json_float",
                    vec![AbiParam::new(types::I64); 5],
                    vec![],
                    &args,
                );
                return (
                    vec![
                        b.ins().load(types::F64, MemFlags::new(), args[2], 0),
                        b.ins().load(types::I64, MemFlags::new(), args[3], 0),
                        b.ins().load(types::I64, MemFlags::new(), args[4], 0),
                    ],
                    Type::Tuple(vec![Type::F64, Type::String]),
                );
            }
            if name == "json_float_text" {
                let value = lower_operand(b, &arguments[0], v, ids, m, l).0[0];
                let output = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let output_len = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let error = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let error_len = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let args = [
                    value,
                    b.ins().stack_addr(types::I64, output, 0),
                    b.ins().stack_addr(types::I64, output_len, 0),
                    b.ins().stack_addr(types::I64, error, 0),
                    b.ins().stack_addr(types::I64, error_len, 0),
                ];
                let _ = runtime_call(
                    b,
                    m,
                    "xenith_json_float_text",
                    vec![
                        AbiParam::new(types::F64),
                        AbiParam::new(types::I64),
                        AbiParam::new(types::I64),
                        AbiParam::new(types::I64),
                        AbiParam::new(types::I64),
                    ],
                    vec![],
                    &args,
                );
                return (
                    vec![
                        b.ins().load(types::I64, MemFlags::new(), args[1], 0),
                        b.ins().load(types::I64, MemFlags::new(), args[2], 0),
                        b.ins().load(types::I64, MemFlags::new(), args[3], 0),
                        b.ins().load(types::I64, MemFlags::new(), args[4], 0),
                    ],
                    Type::Tuple(vec![Type::String, Type::String]),
                );
            }
            if name == "json_kind" {
                let value = lower_operand(b, &arguments[0], v, ids, m, l).0;
                let output = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let output_len = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let error = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let error_len = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let args = [
                    value[0],
                    value[1],
                    b.ins().stack_addr(types::I64, output, 0),
                    b.ins().stack_addr(types::I64, output_len, 0),
                    b.ins().stack_addr(types::I64, error, 0),
                    b.ins().stack_addr(types::I64, error_len, 0),
                ];
                let _ = runtime_call(
                    b,
                    m,
                    "xenith_json_kind",
                    vec![AbiParam::new(types::I64); 6],
                    vec![],
                    &args,
                );
                return (
                    vec![
                        b.ins().load(types::I64, MemFlags::new(), args[2], 0),
                        b.ins().load(types::I64, MemFlags::new(), args[3], 0),
                        b.ins().load(types::I64, MemFlags::new(), args[4], 0),
                        b.ins().load(types::I64, MemFlags::new(), args[5], 0),
                    ],
                    Type::Tuple(vec![Type::String, Type::String]),
                );
            }
            if name == "json_get" {
                let value = lower_operand(b, &arguments[0], v, ids, m, l).0;
                let key = lower_operand(b, &arguments[1], v, ids, m, l).0;
                let output = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let output_len = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let error = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let error_len = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let args = [
                    value[0],
                    value[1],
                    key[0],
                    key[1],
                    b.ins().stack_addr(types::I64, output, 0),
                    b.ins().stack_addr(types::I64, output_len, 0),
                    b.ins().stack_addr(types::I64, error, 0),
                    b.ins().stack_addr(types::I64, error_len, 0),
                ];
                let _ = runtime_call(
                    b,
                    m,
                    "xenith_json_get",
                    vec![AbiParam::new(types::I64); 8],
                    vec![],
                    &args,
                );
                return (
                    vec![
                        b.ins().load(types::I64, MemFlags::new(), args[4], 0),
                        b.ins().load(types::I64, MemFlags::new(), args[5], 0),
                        b.ins().load(types::I64, MemFlags::new(), args[6], 0),
                        b.ins().load(types::I64, MemFlags::new(), args[7], 0),
                    ],
                    Type::Tuple(vec![Type::String, Type::String]),
                );
            }
            if name == "json_at" {
                let value = lower_operand(b, &arguments[0], v, ids, m, l).0;
                let index = lower_operand(b, &arguments[1], v, ids, m, l).0[0];
                let output = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let output_len = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let error = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let error_len = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let args = [
                    value[0],
                    value[1],
                    index,
                    b.ins().stack_addr(types::I64, output, 0),
                    b.ins().stack_addr(types::I64, output_len, 0),
                    b.ins().stack_addr(types::I64, error, 0),
                    b.ins().stack_addr(types::I64, error_len, 0),
                ];
                let _ = runtime_call(
                    b,
                    m,
                    "xenith_json_at",
                    vec![AbiParam::new(types::I64); 7],
                    vec![],
                    &args,
                );
                return (
                    vec![
                        b.ins().load(types::I64, MemFlags::new(), args[3], 0),
                        b.ins().load(types::I64, MemFlags::new(), args[4], 0),
                        b.ins().load(types::I64, MemFlags::new(), args[5], 0),
                        b.ins().load(types::I64, MemFlags::new(), args[6], 0),
                    ],
                    Type::Tuple(vec![Type::String, Type::String]),
                );
            }
            if name == "json_object" {
                let body = lower_operand(b, &arguments[0], v, ids, m, l).0;
                let map = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let error_ptr = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let error_len = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let args = [
                    body[0],
                    body[1],
                    b.ins().stack_addr(types::I64, map, 0),
                    b.ins().stack_addr(types::I64, error_ptr, 0),
                    b.ins().stack_addr(types::I64, error_len, 0),
                ];
                let _ = runtime_call(
                    b,
                    m,
                    "xenith_json_object",
                    vec![AbiParam::new(types::I64); 5],
                    vec![],
                    &args,
                );
                return (
                    vec![
                        b.ins().load(types::I64, MemFlags::new(), args[2], 0),
                        b.ins().load(types::I64, MemFlags::new(), args[3], 0),
                        b.ins().load(types::I64, MemFlags::new(), args[4], 0),
                    ],
                    Type::Tuple(vec![
                        Type::Map(Box::new(Type::String), Box::new(Type::String)),
                        Type::String,
                    ]),
                );
            }
            if name == "json_string" || name == "json_i64" || name == "json_bool" {
                let value = lower_operand(b, &arguments[0], v, ids, m, l).0;
                let output = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let error_ptr = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let error_len = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let runtime_name = if name == "json_string" {
                    "xenith_json_string"
                } else if name == "json_i64" {
                    "xenith_json_i64"
                } else {
                    "xenith_json_bool"
                };
                if name == "json_string" {
                    let output_len = b.create_sized_stack_slot(StackSlotData::new(
                        StackSlotKind::ExplicitSlot,
                        8,
                        3,
                    ));
                    let args = [
                        value[0],
                        value[1],
                        b.ins().stack_addr(types::I64, output, 0),
                        b.ins().stack_addr(types::I64, output_len, 0),
                        b.ins().stack_addr(types::I64, error_ptr, 0),
                        b.ins().stack_addr(types::I64, error_len, 0),
                    ];
                    let _ = runtime_call(
                        b,
                        m,
                        runtime_name,
                        vec![AbiParam::new(types::I64); 6],
                        vec![],
                        &args,
                    );
                    return (
                        vec![
                            b.ins().load(types::I64, MemFlags::new(), args[2], 0),
                            b.ins().load(types::I64, MemFlags::new(), args[3], 0),
                            b.ins().load(types::I64, MemFlags::new(), args[4], 0),
                            b.ins().load(types::I64, MemFlags::new(), args[5], 0),
                        ],
                        Type::Tuple(vec![Type::String, Type::String]),
                    );
                }
                let args = [
                    value[0],
                    value[1],
                    b.ins().stack_addr(types::I64, output, 0),
                    b.ins().stack_addr(types::I64, error_ptr, 0),
                    b.ins().stack_addr(types::I64, error_len, 0),
                ];
                let _ = runtime_call(
                    b,
                    m,
                    runtime_name,
                    vec![AbiParam::new(types::I64); 5],
                    vec![],
                    &args,
                );
                let result_type = if name == "json_i64" {
                    Type::I64
                } else {
                    Type::Bool
                };
                let result_lane = if name == "json_bool" {
                    types::I8
                } else {
                    types::I64
                };
                return (
                    vec![
                        b.ins().load(result_lane, MemFlags::new(), args[2], 0),
                        b.ins().load(types::I64, MemFlags::new(), args[3], 0),
                        b.ins().load(types::I64, MemFlags::new(), args[4], 0),
                    ],
                    Type::Tuple(vec![result_type, Type::String]),
                );
            }
            if name == "db_prepare" {
                let handle = lower_operand(b, &arguments[0], v, ids, m, l).0[0];
                let sql = lower_operand(b, &arguments[1], v, ids, m, l).0;
                let stmt = runtime_call(
                    b,
                    m,
                    "xenith_db_prepare",
                    vec![AbiParam::new(types::I64); 3],
                    vec![AbiParam::new(types::I64)],
                    &[handle, sql[0], sql[1]],
                )[0];
                return (vec![stmt], Type::I64);
            }
            if name == "db_bind_i64"
                || name == "db_bind_float"
                || name == "db_bind_string"
                || name == "db_bind_bool"
                || name == "db_bind_null"
            {
                let statement = lower_operand(b, &arguments[0], v, ids, m, l).0[0];
                let index = lower_operand(b, &arguments[1], v, ids, m, l).0[0];
                let mut params = vec![AbiParam::new(types::I64), AbiParam::new(types::I32)];
                let mut values = vec![statement, index];
                let symbol = match name.as_str() {
                    "db_bind_i64" => {
                        params.push(AbiParam::new(types::I64));
                        values.push(lower_operand(b, &arguments[2], v, ids, m, l).0[0]);
                        "xenith_db_bind_i64"
                    }
                    "db_bind_float" => {
                        params.push(AbiParam::new(types::F64));
                        values.push(lower_operand(b, &arguments[2], v, ids, m, l).0[0]);
                        "xenith_db_bind_float"
                    }
                    "db_bind_string" => {
                        params.extend([AbiParam::new(types::I64), AbiParam::new(types::I64)]);
                        values.extend(lower_operand(b, &arguments[2], v, ids, m, l).0);
                        "xenith_db_bind_string"
                    }
                    "db_bind_bool" => {
                        params.push(AbiParam::new(types::I8));
                        values.push(lower_operand(b, &arguments[2], v, ids, m, l).0[0]);
                        "xenith_db_bind_bool"
                    }
                    _ => "xenith_db_bind_null",
                };
                let _ = runtime_call(b, m, symbol, params, vec![], &values);
                return (vec![b.ins().iconst(types::I8, 0)], Type::Null);
            }
            if name == "db_step"
                || name == "db_column_i64"
                || name == "db_column_float"
                || name == "db_column_is_null"
                || name == "db_column_count"
            {
                let stmt = lower_operand(b, &arguments[0], v, ids, m, l).0[0];
                let mut params = vec![AbiParam::new(types::I64)];
                let mut values = vec![stmt];
                if arguments.len() > 1 {
                    params.push(AbiParam::new(types::I32));
                    values.push(lower_operand(b, &arguments[1], v, ids, m, l).0[0]);
                }
                let (symbol, ret, ty) = match name.as_str() {
                    "db_step" => ("xenith_db_step", types::I32, Type::Bool),
                    "db_column_i64" => ("xenith_db_column_i64", types::I64, Type::I64),
                    "db_column_float" => ("xenith_db_column_float", types::F64, Type::F64),
                    "db_column_is_null" => ("xenith_db_column_is_null", types::I8, Type::Bool),
                    _ => ("xenith_db_column_count", types::I32, Type::I32),
                };
                let raw = runtime_call(b, m, symbol, params, vec![AbiParam::new(ret)], &values)[0];
                let value = if name == "db_step" {
                    b.ins().icmp_imm(IntCC::Equal, raw, 1)
                } else {
                    raw
                };
                return (vec![value], ty);
            }
            if name == "db_column_string" {
                let stmt = lower_operand(b, &arguments[0], v, ids, m, l).0[0];
                let column = lower_operand(b, &arguments[1], v, ids, m, l).0[0];
                let pointer = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let length = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let args = [
                    stmt,
                    column,
                    b.ins().stack_addr(types::I64, pointer, 0),
                    b.ins().stack_addr(types::I64, length, 0),
                ];
                let _ = runtime_call(
                    b,
                    m,
                    "xenith_db_column_string",
                    vec![
                        AbiParam::new(types::I64),
                        AbiParam::new(types::I32),
                        AbiParam::new(types::I64),
                        AbiParam::new(types::I64),
                    ],
                    vec![],
                    &args,
                );
                return (
                    vec![
                        b.ins().load(types::I64, MemFlags::new(), args[2], 0),
                        b.ins().load(types::I64, MemFlags::new(), args[3], 0),
                    ],
                    Type::String,
                );
            }
            if name == "db_reset" || name == "db_finalize" {
                let stmt = lower_operand(b, &arguments[0], v, ids, m, l).0[0];
                let symbol = if name == "db_reset" {
                    "xenith_db_reset"
                } else {
                    "xenith_db_finalize"
                };
                let _ = runtime_call(
                    b,
                    m,
                    symbol,
                    vec![AbiParam::new(types::I64)],
                    vec![],
                    &[stmt],
                );
                return (vec![b.ins().iconst(types::I8, 0)], Type::Null);
            }
            if name == "db_open" {
                let path = lower_operand(b, &arguments[0], v, ids, m, l).0;
                let handle = runtime_call(
                    b,
                    m,
                    "xenith_db_open",
                    vec![AbiParam::new(types::I64); 2],
                    vec![AbiParam::new(types::I64)],
                    &path,
                )[0];
                return (vec![handle], Type::I64);
            }
            if name == "db_exec" {
                let handle = lower_operand(b, &arguments[0], v, ids, m, l).0[0];
                let sql = lower_operand(b, &arguments[1], v, ids, m, l).0;
                let error_ptr = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let error_len = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let args = [
                    handle,
                    sql[0],
                    sql[1],
                    b.ins().stack_addr(types::I64, error_ptr, 0),
                    b.ins().stack_addr(types::I64, error_len, 0),
                ];
                let _ = runtime_call(
                    b,
                    m,
                    "xenith_db_exec",
                    vec![AbiParam::new(types::I64); 5],
                    vec![],
                    &args,
                );
                return (
                    vec![
                        b.ins().load(types::I64, MemFlags::new(), args[3], 0),
                        b.ins().load(types::I64, MemFlags::new(), args[4], 0),
                    ],
                    Type::String,
                );
            }
            if name == "db_error_detail" {
                let error = lower_operand(b, &arguments[0], v, ids, m, l).0;
                let code_ptr = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let code_len = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let message_ptr = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let message_len = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let args = [
                    error[0],
                    error[1],
                    b.ins().stack_addr(types::I64, code_ptr, 0),
                    b.ins().stack_addr(types::I64, code_len, 0),
                    b.ins().stack_addr(types::I64, message_ptr, 0),
                    b.ins().stack_addr(types::I64, message_len, 0),
                ];
                let _ = runtime_call(
                    b,
                    m,
                    "xenith_db_error_detail",
                    vec![AbiParam::new(types::I64); 6],
                    vec![],
                    &args,
                );
                return (
                    vec![
                        b.ins().load(types::I64, MemFlags::new(), args[2], 0),
                        b.ins().load(types::I64, MemFlags::new(), args[3], 0),
                        b.ins().load(types::I64, MemFlags::new(), args[4], 0),
                        b.ins().load(types::I64, MemFlags::new(), args[5], 0),
                    ],
                    Type::Tuple(vec![Type::String, Type::String]),
                );
            }
            if name == "db_close" {
                let handle = lower_operand(b, &arguments[0], v, ids, m, l).0[0];
                let _ = runtime_call(
                    b,
                    m,
                    "xenith_db_close",
                    vec![AbiParam::new(types::I64)],
                    vec![],
                    &[handle],
                );
                return (vec![b.ins().iconst(types::I8, 0)], Type::Null);
            }
            if name == "db_store" {
                let handle = lower_operand(b, &arguments[0], v, ids, m, l).0[0];
                let table = lower_operand(b, &arguments[1], v, ids, m, l).0;
                let store = runtime_call(
                    b,
                    m,
                    "xenith_db_store",
                    vec![AbiParam::new(types::I64); 3],
                    vec![AbiParam::new(types::I64)],
                    &[handle, table[0], table[1]],
                )[0];
                return (vec![store], Type::I64);
            }
            if name == "db_find" {
                let store = lower_operand(b, &arguments[0], v, ids, m, l).0[0];
                let id = lower_operand(b, &arguments[1], v, ids, m, l).0[0];
                let data_ptr = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let data_len = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let error_ptr = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let error_len = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let args = [
                    store,
                    id,
                    b.ins().stack_addr(types::I64, data_ptr, 0),
                    b.ins().stack_addr(types::I64, data_len, 0),
                    b.ins().stack_addr(types::I64, error_ptr, 0),
                    b.ins().stack_addr(types::I64, error_len, 0),
                ];
                let _ = runtime_call(
                    b,
                    m,
                    "xenith_db_find",
                    vec![AbiParam::new(types::I64); 6],
                    vec![],
                    &args,
                );
                return (
                    vec![
                        b.ins().load(types::I64, MemFlags::new(), args[2], 0),
                        b.ins().load(types::I64, MemFlags::new(), args[3], 0),
                        b.ins().load(types::I64, MemFlags::new(), args[4], 0),
                        b.ins().load(types::I64, MemFlags::new(), args[5], 0),
                    ],
                    Type::Tuple(vec![Type::String, Type::String]),
                );
            }
            if name == "db_find_map" {
                let store = lower_operand(b, &arguments[0], v, ids, m, l).0[0];
                let id = lower_operand(b, &arguments[1], v, ids, m, l).0[0];
                let map = runtime_call(
                    b,
                    m,
                    "xenith_db_find_map",
                    vec![AbiParam::new(types::I64); 2],
                    vec![AbiParam::new(types::I64)],
                    &[store, id],
                )[0];
                return (
                    vec![map],
                    Type::Map(Box::new(Type::String), Box::new(Type::String)),
                );
            }
            if name == "db_map_i64" {
                let map = lower_operand(b, &arguments[0], v, ids, m, l).0[0];
                let key = lower_operand(b, &arguments[1], v, ids, m, l).0;
                let value = runtime_call(
                    b,
                    m,
                    "xenith_db_map_i64",
                    vec![AbiParam::new(types::I64); 3],
                    vec![AbiParam::new(types::I64)],
                    &[map, key[0], key[1]],
                )[0];
                return (vec![value], Type::I64);
            }
            if name == "db_map_i32" {
                let map = lower_operand(b, &arguments[0], v, ids, m, l).0[0];
                let key = lower_operand(b, &arguments[1], v, ids, m, l).0;
                let value = runtime_call(
                    b,
                    m,
                    "xenith_db_map_i32",
                    vec![AbiParam::new(types::I64); 3],
                    vec![AbiParam::new(types::I32)],
                    &[map, key[0], key[1]],
                )[0];
                return (vec![value], Type::I32);
            }
            if name == "db_map_bool" {
                let map = lower_operand(b, &arguments[0], v, ids, m, l).0[0];
                let key = lower_operand(b, &arguments[1], v, ids, m, l).0;
                let value = runtime_call(
                    b,
                    m,
                    "xenith_db_map_bool",
                    vec![AbiParam::new(types::I64); 3],
                    vec![AbiParam::new(types::I8)],
                    &[map, key[0], key[1]],
                )[0];
                return (vec![value], Type::Bool);
            }
            if name == "db_map_string" {
                let map = lower_operand(b, &arguments[0], v, ids, m, l).0[0];
                let key = lower_operand(b, &arguments[1], v, ids, m, l).0;
                let value_ptr = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let value_len = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let args = [
                    map,
                    key[0],
                    key[1],
                    b.ins().stack_addr(types::I64, value_ptr, 0),
                    b.ins().stack_addr(types::I64, value_len, 0),
                ];
                let _ = runtime_call(
                    b,
                    m,
                    "xenith_db_map_string",
                    vec![AbiParam::new(types::I64); 5],
                    vec![],
                    &args,
                );
                return (
                    vec![
                        b.ins().load(types::I64, MemFlags::new(), args[3], 0),
                        b.ins().load(types::I64, MemFlags::new(), args[4], 0),
                    ],
                    Type::String,
                );
            }
            if name == "db_set_i32"
                || name == "db_set_i64"
                || name == "db_set_bool"
                || name == "db_set_string"
            {
                let map = lower_operand(b, &arguments[0], v, ids, m, l).0[0];
                let key = lower_operand(b, &arguments[1], v, ids, m, l).0;
                let value = lower_operand(b, &arguments[2], v, ids, m, l).0;
                let (runtime_name, value_type) = match name.as_str() {
                    "db_set_i32" => ("xenith_db_set_i32", types::I32),
                    "db_set_i64" => ("xenith_db_set_i64", types::I64),
                    "db_set_bool" => ("xenith_db_set_bool", types::I8),
                    _ => ("xenith_db_set_string", types::I64),
                };
                let mut args = vec![map, key[0], key[1]];
                let mut params = vec![
                    AbiParam::new(types::I64),
                    AbiParam::new(types::I64),
                    AbiParam::new(types::I64),
                ];
                if name == "db_set_string" {
                    args.extend(value);
                    params.extend([AbiParam::new(types::I64), AbiParam::new(types::I64)]);
                } else {
                    args.push(value[0]);
                    params.push(AbiParam::new(value_type));
                }
                let _ = runtime_call(b, m, runtime_name, params, vec![], &args);
                return (vec![b.ins().iconst(types::I8, 0)], Type::Null);
            }
            if name == "db_insert" {
                let store = lower_operand(b, &arguments[0], v, ids, m, l).0[0];
                let row = lower_operand(b, &arguments[1], v, ids, m, l).0[0];
                let value = runtime_call(
                    b,
                    m,
                    "xenith_db_insert",
                    vec![AbiParam::new(types::I64); 2],
                    vec![AbiParam::new(types::I64)],
                    &[store, row],
                )[0];
                return (vec![value], Type::I64);
            }
            if name == "db_delete" {
                let store = lower_operand(b, &arguments[0], v, ids, m, l).0[0];
                let id = lower_operand(b, &arguments[1], v, ids, m, l).0[0];
                let error_ptr = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let error_len = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let args = [
                    store,
                    id,
                    b.ins().stack_addr(types::I64, error_ptr, 0),
                    b.ins().stack_addr(types::I64, error_len, 0),
                ];
                let _ = runtime_call(
                    b,
                    m,
                    "xenith_db_delete",
                    vec![AbiParam::new(types::I64); 4],
                    vec![],
                    &args,
                );
                return (
                    vec![
                        b.ins().load(types::I64, MemFlags::new(), args[2], 0),
                        b.ins().load(types::I64, MemFlags::new(), args[3], 0),
                    ],
                    Type::String,
                );
            }
            if name == "db_update" {
                let store = lower_operand(b, &arguments[0], v, ids, m, l).0[0];
                let id = lower_operand(b, &arguments[1], v, ids, m, l).0[0];
                let row = lower_operand(b, &arguments[2], v, ids, m, l).0[0];
                let error_ptr = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let error_len = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let args = [
                    store,
                    id,
                    row,
                    b.ins().stack_addr(types::I64, error_ptr, 0),
                    b.ins().stack_addr(types::I64, error_len, 0),
                ];
                let _ = runtime_call(
                    b,
                    m,
                    "xenith_db_update",
                    vec![AbiParam::new(types::I64); 5],
                    vec![],
                    &args,
                );
                return (
                    vec![
                        b.ins().load(types::I64, MemFlags::new(), args[3], 0),
                        b.ins().load(types::I64, MemFlags::new(), args[4], 0),
                    ],
                    Type::String,
                );
            }
            if name == "db_all" {
                let store = lower_operand(b, &arguments[0], v, ids, m, l).0[0];
                let list = runtime_call(
                    b,
                    m,
                    "xenith_db_all",
                    vec![AbiParam::new(types::I64)],
                    vec![AbiParam::new(types::I64)],
                    &[store],
                )[0];
                return (
                    vec![list],
                    Type::List(Box::new(Type::Map(
                        Box::new(Type::String),
                        Box::new(Type::String),
                    ))),
                );
            }
            if name == "db_filter" {
                let store = lower_operand(b, &arguments[0], v, ids, m, l).0[0];
                let column = lower_operand(b, &arguments[1], v, ids, m, l).0;
                let value = lower_operand(b, &arguments[2], v, ids, m, l).0;
                let list = runtime_call(
                    b,
                    m,
                    "xenith_db_filter",
                    vec![AbiParam::new(types::I64); 5],
                    vec![AbiParam::new(types::I64)],
                    &[store, column[0], column[1], value[0], value[1]],
                )[0];
                return (
                    vec![list],
                    Type::List(Box::new(Type::Map(
                        Box::new(Type::String),
                        Box::new(Type::String),
                    ))),
                );
            }
            if name == "db_order" {
                let store = lower_operand(b, &arguments[0], v, ids, m, l).0[0];
                let column = lower_operand(b, &arguments[1], v, ids, m, l).0;
                let descending = lower_operand(b, &arguments[2], v, ids, m, l).0[0];
                let list = runtime_call(
                    b,
                    m,
                    "xenith_db_order",
                    vec![
                        AbiParam::new(types::I64),
                        AbiParam::new(types::I64),
                        AbiParam::new(types::I64),
                        AbiParam::new(types::I8),
                    ],
                    vec![AbiParam::new(types::I64)],
                    &[store, column[0], column[1], descending],
                )[0];
                return (
                    vec![list],
                    Type::List(Box::new(Type::Map(
                        Box::new(Type::String),
                        Box::new(Type::String),
                    ))),
                );
            }
            if name == "db_page" {
                let store = lower_operand(b, &arguments[0], v, ids, m, l).0[0];
                let limit = lower_operand(b, &arguments[1], v, ids, m, l).0[0];
                let offset = lower_operand(b, &arguments[2], v, ids, m, l).0[0];
                let list = runtime_call(
                    b,
                    m,
                    "xenith_db_page",
                    vec![AbiParam::new(types::I64); 3],
                    vec![AbiParam::new(types::I64)],
                    &[store, limit, offset],
                )[0];
                return (
                    vec![list],
                    Type::List(Box::new(Type::Map(
                        Box::new(Type::String),
                        Box::new(Type::String),
                    ))),
                );
            }
            if name == "db_query" {
                let store = lower_operand(b, &arguments[0], v, ids, m, l).0[0];
                let filter_column = lower_operand(b, &arguments[1], v, ids, m, l).0;
                let filter_value = lower_operand(b, &arguments[2], v, ids, m, l).0;
                let order_column = lower_operand(b, &arguments[3], v, ids, m, l).0;
                let descending = lower_operand(b, &arguments[4], v, ids, m, l).0[0];
                let limit = lower_operand(b, &arguments[5], v, ids, m, l).0[0];
                let offset = lower_operand(b, &arguments[6], v, ids, m, l).0[0];
                let list = runtime_call(
                    b,
                    m,
                    "xenith_db_query",
                    vec![
                        AbiParam::new(types::I64),
                        AbiParam::new(types::I64),
                        AbiParam::new(types::I64),
                        AbiParam::new(types::I64),
                        AbiParam::new(types::I64),
                        AbiParam::new(types::I64),
                        AbiParam::new(types::I64),
                        AbiParam::new(types::I8),
                        AbiParam::new(types::I64),
                        AbiParam::new(types::I64),
                    ],
                    vec![AbiParam::new(types::I64)],
                    &[
                        store,
                        filter_column[0],
                        filter_column[1],
                        filter_value[0],
                        filter_value[1],
                        order_column[0],
                        order_column[1],
                        descending,
                        limit,
                        offset,
                    ],
                )[0];
                return (
                    vec![list],
                    Type::List(Box::new(Type::Map(
                        Box::new(Type::String),
                        Box::new(Type::String),
                    ))),
                );
            }
            if name == "db_begin" || name == "db_commit" || name == "db_rollback" {
                let handle = lower_operand(b, &arguments[0], v, ids, m, l).0[0];
                let error_ptr = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let error_len = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let runtime_name = match name.as_str() {
                    "db_begin" => "xenith_db_begin",
                    "db_commit" => "xenith_db_commit",
                    _ => "xenith_db_rollback",
                };
                let args = [
                    handle,
                    b.ins().stack_addr(types::I64, error_ptr, 0),
                    b.ins().stack_addr(types::I64, error_len, 0),
                ];
                let _ = runtime_call(
                    b,
                    m,
                    runtime_name,
                    vec![AbiParam::new(types::I64); 3],
                    vec![],
                    &args,
                );
                return (
                    vec![
                        b.ins().load(types::I64, MemFlags::new(), args[1], 0),
                        b.ins().load(types::I64, MemFlags::new(), args[2], 0),
                    ],
                    Type::String,
                );
            }
            if name == "env_set" || name == "env_unset" {
                let key = lower_operand(b, &arguments[0], v, ids, m, l).0;
                let mut args = vec![key[0], key[1]];
                let runtime_name = if name == "env_set" {
                    let value = lower_operand(b, &arguments[1], v, ids, m, l).0;
                    args.extend(value);
                    "xenith_env_set"
                } else {
                    "xenith_env_unset"
                };
                let params = if name == "env_set" { 4 } else { 2 };
                let _ = runtime_call(
                    b,
                    m,
                    runtime_name,
                    vec![AbiParam::new(types::I64); params],
                    vec![],
                    &args,
                );
                return (vec![b.ins().iconst(types::I8, 0)], Type::Null);
            }
            if name == "env_args" {
                let raw = runtime_call(
                    b,
                    m,
                    "xenith_env_args",
                    vec![],
                    vec![AbiParam::new(types::I64)],
                    &[],
                )[0];
                return (vec![raw], Type::List(Box::new(Type::String)));
            }
            if name == "cli_parse" {
                let input = lower_operand(b, &arguments[0], v, ids, m, l).0[0];
                let slots: Vec<_> = (0..5)
                    .map(|_| {
                        b.create_sized_stack_slot(StackSlotData::new(
                            StackSlotKind::ExplicitSlot,
                            8,
                            3,
                        ))
                    })
                    .collect();
                let mut args = vec![input];
                args.extend(slots.iter().map(|s| b.ins().stack_addr(types::I64, *s, 0)));
                let _ = runtime_call(
                    b,
                    m,
                    "xenith_cli_parse",
                    vec![AbiParam::new(types::I64); 6],
                    vec![],
                    &args,
                );
                let values: Vec<_> = slots
                    .iter()
                    .take(3)
                    .map(|s| {
                        let a = b.ins().stack_addr(types::I64, *s, 0);
                        b.ins().load(types::I64, MemFlags::new(), a, 0)
                    })
                    .collect();
                return (
                    values,
                    Type::Tuple(vec![
                        Type::List(Box::new(Type::String)),
                        Type::Map(Box::new(Type::String), Box::new(Type::String)),
                        Type::List(Box::new(Type::String)),
                    ]),
                );
            }
            if name == "io_read_stdin" || name == "io_write_stdout" || name == "io_write_stderr" {
                let mut args = Vec::new();
                if name != "io_read_stdin" {
                    args.extend(lower_operand(b, &arguments[0], v, ids, m, l).0);
                }
                let count = if name == "io_read_stdin" { 4 } else { 2 };
                let slots: Vec<_> = (0..count)
                    .map(|_| {
                        b.create_sized_stack_slot(StackSlotData::new(
                            StackSlotKind::ExplicitSlot,
                            8,
                            3,
                        ))
                    })
                    .collect();
                args.extend(slots.iter().map(|s| b.ins().stack_addr(types::I64, *s, 0)));
                let runtime = match name.as_str() {
                    "io_read_stdin" => "xenith_io_read_stdin",
                    "io_write_stdout" => "xenith_io_write_stdout",
                    _ => "xenith_io_write_stderr",
                };
                let _ = runtime_call(
                    b,
                    m,
                    runtime,
                    vec![AbiParam::new(types::I64); args.len()],
                    vec![],
                    &args,
                );
                let values: Vec<_> = slots
                    .iter()
                    .map(|s| {
                        let a = b.ins().stack_addr(types::I64, *s, 0);
                        b.ins().load(types::I64, MemFlags::new(), a, 0)
                    })
                    .collect();
                let ty = if name == "io_read_stdin" {
                    Type::Tuple(vec![Type::String, Type::String])
                } else {
                    Type::String
                };
                return (values, ty);
            }
            if name == "process_become" {
                let mut args = lower_operand(b, &arguments[0], v, ids, m, l).0;
                args.push(lower_operand(b, &arguments[1], v, ids, m, l).0[0]);
                let slots = [(); 2].map(|()| {
                    b.create_sized_stack_slot(StackSlotData::new(StackSlotKind::ExplicitSlot, 8, 3))
                });
                args.extend(slots.map(|slot| b.ins().stack_addr(types::I64, slot, 0)));
                let signature = vec![AbiParam::new(types::I64); args.len()];
                let _ = runtime_call(b, m, "xenith_process_become", signature, vec![], &args);
                let error = slots.map(|slot| b.ins().stack_load(types::I64, slot, 0));
                return (error.to_vec(), Type::String);
            }
            if name == "process_run" {
                let program = lower_operand(b, &arguments[0], v, ids, m, l).0;
                let argv = lower_operand(b, &arguments[1], v, ids, m, l).0[0];
                let slots: Vec<_> = (0..7)
                    .map(|_| {
                        b.create_sized_stack_slot(StackSlotData::new(
                            StackSlotKind::ExplicitSlot,
                            8,
                            3,
                        ))
                    })
                    .collect();
                let mut args = vec![program[0], program[1], argv];
                args.extend(slots.iter().map(|s| b.ins().stack_addr(types::I64, *s, 0)));
                let _ = runtime_call(
                    b,
                    m,
                    "xenith_process_run",
                    vec![AbiParam::new(types::I64); 10],
                    vec![],
                    &args,
                );
                let values: Vec<_> = slots
                    .iter()
                    .map(|s| {
                        let a = b.ins().stack_addr(types::I64, *s, 0);
                        b.ins().load(types::I64, MemFlags::new(), a, 0)
                    })
                    .collect();
                return (
                    vec![
                        b.ins().ireduce(types::I32, values[0]),
                        values[1],
                        values[2],
                        values[3],
                        values[4],
                        values[5],
                        values[6],
                    ],
                    Type::Tuple(vec![Type::I32, Type::String, Type::String, Type::String]),
                );
            }
            if name == "env_vars" {
                let raw = runtime_call(
                    b,
                    m,
                    "xenith_env_vars",
                    vec![],
                    vec![AbiParam::new(types::I64)],
                    &[],
                )[0];
                return (
                    vec![raw],
                    Type::Map(Box::new(Type::String), Box::new(Type::String)),
                );
            }
            if name == "env_cwd" {
                let value_ptr = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let value_len = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let error_ptr = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let error_len = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let args = [
                    b.ins().stack_addr(types::I64, value_ptr, 0),
                    b.ins().stack_addr(types::I64, value_len, 0),
                    b.ins().stack_addr(types::I64, error_ptr, 0),
                    b.ins().stack_addr(types::I64, error_len, 0),
                ];
                let _ = runtime_call(
                    b,
                    m,
                    "xenith_env_cwd",
                    vec![AbiParam::new(types::I64); 4],
                    vec![],
                    &args,
                );
                return (
                    vec![
                        b.ins().load(types::I64, MemFlags::new(), args[0], 0),
                        b.ins().load(types::I64, MemFlags::new(), args[1], 0),
                        b.ins().load(types::I64, MemFlags::new(), args[2], 0),
                        b.ins().load(types::I64, MemFlags::new(), args[3], 0),
                    ],
                    Type::Tuple(vec![Type::String, Type::String]),
                );
            }
            if name == "env_exit" {
                let code = lower_operand(b, &arguments[0], v, ids, m, l).0[0];
                let _ = runtime_call(
                    b,
                    m,
                    "xenith_env_exit",
                    vec![AbiParam::new(types::I32)],
                    vec![],
                    &[code],
                );
                return (vec![b.ins().iconst(types::I8, 0)], Type::Null);
            }
            if let Some(lowered) = lower_task_call(b, x, v, ids, m, l) {
                return lowered;
            }
            if let Some((_, Type::Function(parameters, result))) = v.get(name) {
                let operands = held();
                let mut args = Vec::new();
                args.push(v[name].0[1]);
                let closure_type = Type::Function(parameters.clone(), result.clone());
                adjust_managed_value(b, &v[name].0, &closure_type, true, m, l);
                hold(&v[name], l);
                for argument in arguments {
                    args.extend(lower_part(b, argument, v, ids, m, l).0);
                }
                let mut signature = m.make_signature();
                let indirect = indirect_return(result, l);
                let return_buffer = if indirect {
                    let (size, _) = return_layout(result, l);
                    let slot = b.create_sized_stack_slot(StackSlotData::new(
                        StackSlotKind::ExplicitSlot,
                        size,
                        3,
                    ));
                    let pointer = b
                        .ins()
                        .stack_addr(m.target_config().pointer_type(), slot, 0);
                    args.insert(0, pointer);
                    signature.params.push(AbiParam::special(
                        m.target_config().pointer_type(),
                        ArgumentPurpose::StructReturn,
                    ));
                    Some(pointer)
                } else {
                    None
                };
                signature.params.push(AbiParam::new(types::I64));
                for parameter in parameters {
                    signature
                        .params
                        .extend(flat(parameter, l).into_iter().map(AbiParam::new));
                }
                if !indirect {
                    signature
                        .returns
                        .extend(flat(result, l).into_iter().map(AbiParam::new));
                }
                let sig_ref = b.func.dfg.signatures.push(signature);
                let call = b.ins().call_indirect(sig_ref, v[name].0[0], &args);
                note_raise();
                take_held(operands);
                emit_release_one(b, &v[name].0, &closure_type, m, l);
                let values = if let Some(return_buffer) = return_buffer {
                    return_layout(result, l)
                        .1
                        .into_iter()
                        .map(|(ty, offset)| {
                            b.ins().load(ty, MemFlags::new(), return_buffer, offset)
                        })
                        .collect()
                } else {
                    b.inst_results(call).to_vec()
                };
                return (values, (**result).clone());
            }
            if name == "echo" && !ids.contains_key(name) {
                let argument = lower_operand(b, &arguments[0], v, ids, m, l).0;
                let mut signature = m.make_signature();
                signature
                    .params
                    .push(AbiParam::new(m.target_config().pointer_type()));
                signature.params.push(AbiParam::new(types::I64));
                let echo = m
                    .declare_function("xenith_echo", Linkage::Import, &signature)
                    .map_err(|e| NativeError::not_implemented(e.to_string()))
                    .expect("echo declaration");
                let callee = m.declare_func_in_func(echo, b.func);
                b.ins().call(callee, &argument);
                return (vec![b.ins().iconst(types::I32, 0)], Type::I32);
            }
            if name == "len" && !ids.contains_key(name) {
                let (argument, argument_type) = lower_operand(b, &arguments[0], v, ids, m, l);
                return match argument_type {
                    Type::String => (vec![b.ins().ireduce(types::I32, argument[1])], Type::I32),
                    Type::Bytes | Type::List(_) => (
                        {
                            let length = list_length(b, argument[0]);
                            vec![b.ins().ireduce(types::I32, length)]
                        },
                        Type::I32,
                    ),
                    Type::Map(_, _) => (
                        runtime_call(
                            b,
                            m,
                            "xenith_map_len",
                            vec![AbiParam::new(types::I64)],
                            vec![AbiParam::new(types::I32)],
                            &[argument[0]],
                        ),
                        Type::I32,
                    ),
                    _ => unreachable!(),
                };
            }
            if name == "append" && !ids.contains_key(name) {
                return lower_append(b, x, false, v, ids, m, l);
            }
            if name == "map" && !ids.contains_key(name) {
                let (list, list_type) = lower_operand(b, &arguments[0], v, ids, m, l);
                let (callback, Type::Function(parameters, result)) =
                    lower_operand(b, &arguments[1], v, ids, m, l)
                else {
                    unreachable!()
                };
                if list_type == Type::Bytes && parameters == vec![Type::I32] && *result == Type::I32
                {
                    let mapped = runtime_call(
                        b,
                        m,
                        "xenith_bytes_map_i32",
                        vec![
                            AbiParam::new(types::I64),
                            AbiParam::new(types::I64),
                            AbiParam::new(types::I64),
                        ],
                        vec![AbiParam::new(types::I64)],
                        &[list[0], callback[0], callback[1]],
                    );
                    return (mapped, Type::Bytes);
                }
                let Type::List(element) = list_type else {
                    unreachable!()
                };
                if *element == Type::I32 && parameters == vec![Type::I32] && *result == Type::I32 {
                    let mapped = runtime_call(
                        b,
                        m,
                        "xenith_list_map_i32",
                        vec![
                            AbiParam::new(types::I64),
                            AbiParam::new(types::I64),
                            AbiParam::new(types::I64),
                        ],
                        vec![AbiParam::new(types::I64)],
                        &[list[0], callback[0], callback[1]],
                    );
                    return (mapped, Type::List(Box::new(Type::I32)));
                }
                if *element == Type::I64 && parameters == vec![Type::I64] && *result == Type::I64 {
                    let mapped = runtime_call(
                        b,
                        m,
                        "xenith_list_map_i64",
                        vec![
                            AbiParam::new(types::I64),
                            AbiParam::new(types::I64),
                            AbiParam::new(types::I64),
                        ],
                        vec![AbiParam::new(types::I64)],
                        &[list[0], callback[0], callback[1]],
                    );
                    return (mapped, Type::List(Box::new(Type::I64)));
                }
                if *element == Type::String
                    && parameters == vec![Type::String]
                    && *result == Type::String
                {
                    let mapped = runtime_call(
                        b,
                        m,
                        "xenith_list_map_string",
                        vec![
                            AbiParam::new(types::I64),
                            AbiParam::new(types::I64),
                            AbiParam::new(types::I64),
                        ],
                        vec![AbiParam::new(types::I64)],
                        &[list[0], callback[0], callback[1]],
                    );
                    return (mapped, Type::List(Box::new(Type::String)));
                }
                if callback_collection_supported_type(&element, l)
                    && parameters.len() == 1
                    && parameters[0] == *element
                    && matches!(*result, Type::I32 | Type::I64 | Type::Task(_))
                {
                    let (offsets, widths, count) = lane_metadata(b, &element, l);
                    let count_value = b.ins().iconst(types::I64, count);
                    let runtime_name = if *result == Type::I32 {
                        "xenith_list_map_lanes_i32"
                    } else {
                        "xenith_list_map_lanes_i64"
                    };
                    let mapped = runtime_call(
                        b,
                        m,
                        runtime_name,
                        vec![AbiParam::new(types::I64); 6],
                        vec![AbiParam::new(types::I64)],
                        &[
                            list[0],
                            callback[0],
                            callback[1],
                            count_value,
                            offsets,
                            widths,
                        ],
                    );
                    describe_elements(b, m, mapped[0], &result, l);
                    return (mapped, Type::List(result));
                }
                if callback_collection_supported_type(&element, l)
                    && matches!(*result, Type::Named(_))
                    && parameters.len() == 1
                    && parameters[0] == *element
                    && aggregate_collection_supported_type(&result, l)
                {
                    let (offsets, widths, count) = lane_metadata(b, &element, l);
                    let (output_width, _) = return_layout(&result, l);
                    let descriptor = type_descriptor(b, m, &result, l);
                    let count_value = b.ins().iconst(types::I64, count);
                    let output_width_value = b.ins().iconst(types::I64, output_width as i64);
                    let mapped = runtime_call(
                        b,
                        m,
                        "xenith_list_map_lanes_raw",
                        vec![AbiParam::new(types::I64); 8],
                        vec![AbiParam::new(types::I64)],
                        &[
                            list[0],
                            callback[0],
                            callback[1],
                            count_value,
                            offsets,
                            widths,
                            output_width_value,
                            descriptor,
                        ],
                    );
                    return (mapped, Type::List(result));
                }
                if callback_collection_supported_type(&element, l)
                    && parameters.len() == 1
                    && parameters[0] == *element
                    && *result == Type::String
                {
                    let (offsets, widths, count) = lane_metadata(b, &element, l);
                    let count_value = b.ins().iconst(types::I64, count);
                    let mapped = runtime_call(
                        b,
                        m,
                        "xenith_list_map_lanes_string",
                        vec![AbiParam::new(types::I64); 6],
                        vec![AbiParam::new(types::I64)],
                        &[
                            list[0],
                            callback[0],
                            callback[1],
                            count_value,
                            offsets,
                            widths,
                        ],
                    );
                    return (mapped, Type::List(Box::new(Type::String)));
                }
                unreachable!("map callback type is not supported by the native fast path")
            }
            if name == "filter" && !ids.contains_key(name) {
                let (list, list_type) = lower_operand(b, &arguments[0], v, ids, m, l);
                let (callback, Type::Function(parameters, result)) =
                    lower_operand(b, &arguments[1], v, ids, m, l)
                else {
                    unreachable!()
                };
                if list_type == Type::Bytes
                    && parameters == vec![Type::I32]
                    && *result == Type::Bool
                {
                    let filtered = runtime_call(
                        b,
                        m,
                        "xenith_bytes_filter_i32",
                        vec![
                            AbiParam::new(types::I64),
                            AbiParam::new(types::I64),
                            AbiParam::new(types::I64),
                        ],
                        vec![AbiParam::new(types::I64)],
                        &[list[0], callback[0], callback[1]],
                    );
                    return (filtered, Type::Bytes);
                }
                let Type::List(element) = list_type else {
                    unreachable!()
                };
                if *element == Type::I32 && parameters == vec![Type::I32] && *result == Type::Bool {
                    let filtered = runtime_call(
                        b,
                        m,
                        "xenith_list_filter_i32",
                        vec![
                            AbiParam::new(types::I64),
                            AbiParam::new(types::I64),
                            AbiParam::new(types::I64),
                        ],
                        vec![AbiParam::new(types::I64)],
                        &[list[0], callback[0], callback[1]],
                    );
                    return (filtered, Type::List(Box::new(Type::I32)));
                }
                if *element == Type::I64 && parameters == vec![Type::I64] && *result == Type::Bool {
                    let filtered = runtime_call(
                        b,
                        m,
                        "xenith_list_filter_i64",
                        vec![
                            AbiParam::new(types::I64),
                            AbiParam::new(types::I64),
                            AbiParam::new(types::I64),
                        ],
                        vec![AbiParam::new(types::I64)],
                        &[list[0], callback[0], callback[1]],
                    );
                    return (filtered, Type::List(Box::new(Type::I64)));
                }
                if *element == Type::String
                    && parameters == vec![Type::String]
                    && *result == Type::Bool
                {
                    let filtered = runtime_call(
                        b,
                        m,
                        "xenith_list_filter_string",
                        vec![
                            AbiParam::new(types::I64),
                            AbiParam::new(types::I64),
                            AbiParam::new(types::I64),
                        ],
                        vec![AbiParam::new(types::I64)],
                        &[list[0], callback[0], callback[1]],
                    );
                    return (filtered, Type::List(Box::new(Type::String)));
                }
                if callback_collection_supported_type(&element, l)
                    && parameters.len() == 1
                    && parameters[0] == *element
                    && *result == Type::Bool
                {
                    let (offsets, widths, count) = lane_metadata(b, &element, l);
                    let count_value = b.ins().iconst(types::I64, count);
                    let filtered = runtime_call(
                        b,
                        m,
                        "xenith_list_filter_lanes",
                        vec![AbiParam::new(types::I64); 6],
                        vec![AbiParam::new(types::I64)],
                        &[
                            list[0],
                            callback[0],
                            callback[1],
                            count_value,
                            offsets,
                            widths,
                        ],
                    );
                    return (filtered, Type::List(element));
                }
                unreachable!("filter callback type is not supported by the native fast path")
            }
            if name == "find" && !ids.contains_key(name) {
                let (list, list_type) = lower_operand(b, &arguments[0], v, ids, m, l);
                let (callback, Type::Function(parameters, result)) =
                    lower_operand(b, &arguments[1], v, ids, m, l)
                else {
                    unreachable!()
                };
                if list_type == Type::Bytes
                    && parameters == vec![Type::I32]
                    && *result == Type::Bool
                {
                    let found = runtime_call(
                        b,
                        m,
                        "xenith_bytes_find_i32",
                        vec![
                            AbiParam::new(types::I64),
                            AbiParam::new(types::I64),
                            AbiParam::new(types::I64),
                        ],
                        vec![AbiParam::new(types::I32)],
                        &[list[0], callback[0], callback[1]],
                    );
                    return (found, Type::I32);
                }
                let Type::List(element) = list_type else {
                    unreachable!()
                };
                if *element == Type::I32 && parameters == vec![Type::I32] && *result == Type::Bool {
                    let found = runtime_call(
                        b,
                        m,
                        "xenith_list_find_i32",
                        vec![
                            AbiParam::new(types::I64),
                            AbiParam::new(types::I64),
                            AbiParam::new(types::I64),
                        ],
                        vec![AbiParam::new(types::I32)],
                        &[list[0], callback[0], callback[1]],
                    );
                    return (found, Type::I32);
                }
                if *element == Type::I64 && parameters == vec![Type::I64] && *result == Type::Bool {
                    let found = runtime_call(
                        b,
                        m,
                        "xenith_list_find_i64",
                        vec![
                            AbiParam::new(types::I64),
                            AbiParam::new(types::I64),
                            AbiParam::new(types::I64),
                        ],
                        vec![AbiParam::new(types::I32)],
                        &[list[0], callback[0], callback[1]],
                    );
                    return (found, Type::I32);
                }
                if *element == Type::String
                    && parameters == vec![Type::String]
                    && *result == Type::Bool
                {
                    let found = runtime_call(
                        b,
                        m,
                        "xenith_list_find_string",
                        vec![
                            AbiParam::new(types::I64),
                            AbiParam::new(types::I64),
                            AbiParam::new(types::I64),
                        ],
                        vec![AbiParam::new(types::I32)],
                        &[list[0], callback[0], callback[1]],
                    );
                    return (found, Type::I32);
                }
                if callback_collection_supported_type(&element, l)
                    && parameters.len() == 1
                    && parameters[0] == *element
                    && *result == Type::Bool
                {
                    let (offsets, widths, count) = lane_metadata(b, &element, l);
                    let count_value = b.ins().iconst(types::I64, count);
                    let found = runtime_call(
                        b,
                        m,
                        "xenith_list_find_lanes",
                        vec![AbiParam::new(types::I64); 6],
                        vec![AbiParam::new(types::I32)],
                        &[
                            list[0],
                            callback[0],
                            callback[1],
                            count_value,
                            offsets,
                            widths,
                        ],
                    );
                    return (found, Type::I32);
                }
                unreachable!("find callback type is not supported by the native fast path")
            }
            if name == "reduce" && !ids.contains_key(name) {
                let (list, Type::List(element)) = lower_operand(b, &arguments[0], v, ids, m, l)
                else {
                    unreachable!()
                };
                let initial = lower_operand(b, &arguments[1], v, ids, m, l).0[0];
                let (callback, Type::Function(parameters, result)) =
                    lower_operand(b, &arguments[2], v, ids, m, l)
                else {
                    unreachable!()
                };
                if *element == Type::Bool
                    && parameters == vec![Type::Bool, Type::Bool]
                    && *result == Type::Bool
                {
                    return (
                        runtime_call(
                            b,
                            m,
                            "xenith_list_reduce_bool",
                            vec![
                                AbiParam::new(types::I64),
                                AbiParam::new(types::I8),
                                AbiParam::new(types::I64),
                                AbiParam::new(types::I64),
                            ],
                            vec![AbiParam::new(types::I8)],
                            &[list[0], initial, callback[0], callback[1]],
                        ),
                        Type::Bool,
                    );
                }
                if *element == Type::I32
                    && parameters == vec![Type::I32, Type::I32]
                    && *result == Type::I32
                {
                    return (
                        runtime_call(
                            b,
                            m,
                            "xenith_list_reduce_i32",
                            vec![
                                AbiParam::new(types::I64),
                                AbiParam::new(types::I32),
                                AbiParam::new(types::I64),
                                AbiParam::new(types::I64),
                            ],
                            vec![AbiParam::new(types::I32)],
                            &[list[0], initial, callback[0], callback[1]],
                        ),
                        Type::I32,
                    );
                }
                if *element == Type::I64
                    && parameters == vec![Type::I64, Type::I64]
                    && *result == Type::I64
                {
                    return (
                        runtime_call(
                            b,
                            m,
                            "xenith_list_reduce_i64",
                            vec![
                                AbiParam::new(types::I64),
                                AbiParam::new(types::I64),
                                AbiParam::new(types::I64),
                                AbiParam::new(types::I64),
                            ],
                            vec![AbiParam::new(types::I64)],
                            &[list[0], initial, callback[0], callback[1]],
                        ),
                        Type::I64,
                    );
                }
                unreachable!("reduce callback type is not supported by the native fast path")
            }
            if name == "remove" && !ids.contains_key(name) {
                let (map, _) = lower_operand(b, &arguments[0], v, ids, m, l);
                let key = lower_operand(b, &arguments[1], v, ids, m, l).0;
                let result = runtime_call(
                    b,
                    m,
                    "xenith_map_remove",
                    vec![
                        AbiParam::new(types::I64),
                        AbiParam::new(types::I64),
                        AbiParam::new(types::I64),
                    ],
                    vec![AbiParam::new(types::I32)],
                    &[map[0], key[0], key[1]],
                );
                return (result, Type::I32);
            }
            if let Some(result) = super::check::host_result(name)
                && !ids.contains_key(name)
            {
                let arguments: Vec<_> = arguments
                    .iter()
                    .map(|argument| lower_operand(b, argument, v, ids, m, l).0)
                    .collect();
                return (host_call(b, m, name, &arguments.concat(), &result, l), result);
            }
            if name == "contains" && !ids.contains_key(name) {
                let (collection, collection_type) = lower_operand(b, &arguments[0], v, ids, m, l);
                let key = lower_operand(b, &arguments[1], v, ids, m, l).0;
                if collection_type == Type::String {
                    let lanes = [collection, key].concat();
                    let found = host_call(b, m, "host_text_contains", &lanes, &Type::Bool, l);
                    return (found, Type::Bool);
                }
                if matches!(collection_type, Type::List(_)) {
                    let Type::List(element) = collection_type else {
                        unreachable!()
                    };
                    if *element == Type::Bool {
                        let found = runtime_call(
                            b,
                            m,
                            "xenith_list_contains_bool",
                            vec![AbiParam::new(types::I64), AbiParam::new(types::I8)],
                            vec![AbiParam::new(types::I8)],
                            &[collection[0], key[0]],
                        );
                        return (found, Type::Bool);
                    }
                    if *element == Type::I64 {
                        let found = runtime_call(
                            b,
                            m,
                            "xenith_list_contains_i64",
                            vec![AbiParam::new(types::I64), AbiParam::new(types::I64)],
                            vec![AbiParam::new(types::I8)],
                            &[collection[0], key[0]],
                        );
                        return (found, Type::Bool);
                    }
                    if *element == Type::String {
                        let found = runtime_call(
                            b,
                            m,
                            "xenith_list_contains_string",
                            vec![
                                AbiParam::new(types::I64),
                                AbiParam::new(types::I64),
                                AbiParam::new(types::I64),
                            ],
                            vec![AbiParam::new(types::I8)],
                            &[collection[0], key[0], key[1]],
                        );
                        return (found, Type::Bool);
                    }
                    // The other sizes of whole numbers are compared lane by lane, as a struct is.
                    let by_lanes = element.is_integer() && *element != Type::I32 || *element == Type::Char;
                    if matches!(*element, Type::Named(_)) || by_lanes {
                        let (width, lanes) = return_layout(&element, l);
                        let slot = b.create_sized_stack_slot(StackSlotData::new(
                            StackSlotKind::ExplicitSlot,
                            width,
                            3,
                        ));
                        let pointer = b.ins().stack_addr(types::I64, slot, 0);
                        for (value, (_, offset)) in key.into_iter().zip(lanes) {
                            b.ins().store(MemFlags::new(), value, pointer, offset);
                        }
                        let (offsets, widths, count) = lane_metadata(b, &element, l);
                        let kinds = text_lanes(b, &element, l);
                        let count_value = b.ins().iconst(types::I64, count);
                        let found = runtime_call(
                            b,
                            m,
                            "xenith_list_contains_managed",
                            vec![AbiParam::new(types::I64); 6],
                            vec![AbiParam::new(types::I8)],
                            &[collection[0], pointer, count_value, offsets, widths, kinds],
                        );
                        return (found, Type::Bool);
                    }
                    let result = runtime_call(
                        b,
                        m,
                        "xenith_list_contains_i32",
                        vec![AbiParam::new(types::I64), AbiParam::new(types::I32)],
                        vec![AbiParam::new(types::I8)],
                        &[collection[0], key[0]],
                    );
                    return (result, Type::Bool);
                }
                if collection_type == Type::Bytes {
                    let found = runtime_call(
                        b,
                        m,
                        "xenith_bytes_contains_i32",
                        vec![AbiParam::new(types::I64), AbiParam::new(types::I32)],
                        vec![AbiParam::new(types::I8)],
                        &[collection[0], key[0]],
                    );
                    return (found, Type::Bool);
                }
                let result = runtime_call(
                    b,
                    m,
                    "xenith_map_contains",
                    vec![
                        AbiParam::new(types::I64),
                        AbiParam::new(types::I64),
                        AbiParam::new(types::I64),
                    ],
                    vec![AbiParam::new(types::I8)],
                    &[collection[0], key[0], key[1]],
                );
                return (result, Type::Bool);
            }
            let callee_name = name.as_str();
            let arguments: Vec<&Expr> = arguments.iter().collect();
            if let Some(function) = inlined_callee(callee_name) {
                let result =
                    lower_inlined(b, callee_name, &function, &arguments, None, v, ids, m, l);
                return (result, function.result.clone());
            }
            let operands = held();
            let mut a = vec![];
            for argument in arguments {
                a.extend(lower_part(b, argument, v, ids, m, l).0);
            }
            if callee_name != "main" {
                a.insert(0, b.ins().iconst(types::I64, 0));
            }
            let result_type = &ids[callee_name].1;
            let indirect = indirect_return(result_type, l);
            let return_buffer = if indirect {
                let (size, _) = return_layout(result_type, l);
                let slot = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    size,
                    3,
                ));
                let pointer = b
                    .ins()
                    .stack_addr(m.target_config().pointer_type(), slot, 0);
                a.insert(0, pointer);
                Some(pointer)
            } else {
                None
            };
            if is_decoder(callee_name) {
                emit_error_site(b, m);
            }
            let callee = m.declare_func_in_func(ids[callee_name].0, b.func);
            let call = b.ins().call(callee, &a);
            if !NEVER_FAIL.with(|functions| functions.borrow().contains(callee_name)) {
                let could = CAN_FAIL.with(|can| can.get());
                note_raise();
                // Calling itself is no reason for a function to fail.
                if INLINING.with(|inlining| inlining.borrow().0[0] == callee_name) {
                    CAN_FAIL.with(|can| can.set(could));
                }
            }
            let values = if let Some(return_buffer) = return_buffer {
                return_layout(result_type, l)
                    .1
                    .into_iter()
                    .map(|(ty, offset)| b.ins().load(ty, MemFlags::new(), return_buffer, offset))
                    .collect()
            } else {
                b.inst_results(call).to_vec()
            };
            take_held(operands);
            (values, result_type.clone())
        }
        Expr::Compare(a, operator, c) => {
            let (left, ty) = lower_operand(b, a, v, ids, m, l);
            let right = lower_operand(b, c, v, ids, m, l).0;
            if matches!(ty, Type::Named(_)) {
                let fields = left.into_iter().zip(right);
                let mut equal = b.ins().iconst(types::I8, 1);
                for (left, right) in fields {
                    let field_equal = b.ins().icmp(IntCC::Equal, left, right);
                    equal = b.ins().band(equal, field_equal);
                }
                let value = if operator == "!=" {
                    let zero = b.ins().iconst(types::I8, 0);
                    b.ins().icmp(IntCC::Equal, equal, zero)
                } else {
                    equal
                };
                return (vec![value], Type::Bool);
            }
            if ty == Type::String {
                let equal = runtime_call(
                    b,
                    m,
                    "xenith_string_equal",
                    vec![AbiParam::new(types::I64); 4],
                    vec![AbiParam::new(types::I8)],
                    &[left[0], left[1], right[0], right[1]],
                )[0];
                let value = if operator == "!=" {
                    let zero = b.ins().iconst(types::I8, 0);
                    b.ins().icmp(IntCC::Equal, equal, zero)
                } else {
                    equal
                };
                return (vec![value], Type::Bool);
            }
            if ty.bits() == 128 {
                return (vec![wide_comparison(b, operator, &left, &right, ty.is_signed())], Type::Bool);
            }
            let x = left[0];
            let y = right[0];
            if ty.is_float() {
                let cc = match operator.as_str() {
                    "<" => FloatCC::LessThan,
                    ">" => FloatCC::GreaterThan,
                    "<=" => FloatCC::LessThanOrEqual,
                    ">=" => FloatCC::GreaterThanOrEqual,
                    "==" => FloatCC::Equal,
                    "!=" => FloatCC::NotEqual,
                    _ => FloatCC::Equal,
                };
                return (vec![b.ins().fcmp(cc, x, y)], Type::Bool);
            }
            // A `char` and the unsigned integers have no values below zero.
            let unsigned = ty == Type::Char || ty.is_integer() && !ty.is_signed();
            let cc = match (operator.as_str(), unsigned) {
                ("<", false) => IntCC::SignedLessThan,
                (">", false) => IntCC::SignedGreaterThan,
                ("<=", false) => IntCC::SignedLessThanOrEqual,
                (">=", false) => IntCC::SignedGreaterThanOrEqual,
                ("<", true) => IntCC::UnsignedLessThan,
                (">", true) => IntCC::UnsignedGreaterThan,
                ("<=", true) => IntCC::UnsignedLessThanOrEqual,
                (">=", true) => IntCC::UnsignedGreaterThanOrEqual,
                ("==", _) => IntCC::Equal,
                ("!=", _) => IntCC::NotEqual,
                _ => IntCC::SignedLessThan,
            };
            (vec![b.ins().icmp(cc, x, y)], Type::Bool)
        }
        // One of them is a text, so all of them are.
        Expr::Binary(_, '+', _, _)
            if sum_operands(x)
                .iter()
                .any(|part| matches!(unlocated(part), Expr::String(_) | Expr::Interpolated(..))) =>
        {
            let pieces: Vec<_> =
                sum_operands(x).into_iter().map(|part| lower_operand(b, part, v, ids, m, l).0).collect();
            (join_pieces(b, &pieces, m), Type::String)
        }
        Expr::Binary(a, o, c, span) => {
            let (left, ty) = lower_operand(b, a, v, ids, m, l);
            if ty == Type::String && *o == '+' {
                let right = lower_operand(b, c, v, ids, m, l).0;
                return (join_pieces(b, &[left, right], m), Type::String);
            }
            let right = lower(b, c, v, ids, m, l).0;
            locate_errors(*span);
            let (x, y) = (left[0], right[0]);
            let result = match *o {
                '+' if ty.is_float() => vec![b.ins().fadd(x, y)],
                '-' if ty.is_float() => vec![b.ins().fsub(x, y)],
                '*' if ty.is_float() => vec![b.ins().fmul(x, y)],
                '/' if ty.is_float() => vec![b.ins().fdiv(x, y)],
                UNCHECKED_ADD => vec![b.ins().iadd(x, y)],
                operator => integer_arithmetic(b, m, v, l, operator, &left, &right, &ty),
            };
            (result, ty)
        }
    }
}

/// A whole number of at most 64 bits as one of 64 bits.
fn widen(b: &mut FunctionBuilder, value: Value, ty: &Type) -> Value {
    if b.func.dfg.value_type(value) == types::I64 {
        value
    } else if ty.is_signed() {
        b.ins().sextend(types::I64, value)
    } else {
        b.ins().uextend(types::I64, value)
    }
}

/// `left operator right` on whole numbers of the type `ty`. What the type can't hold is
/// an error and never another number.
fn integer_arithmetic(
    b: &mut FunctionBuilder,
    m: &mut ObjectModule,
    values: &Values,
    layouts: &HashMap<String, StructLayout>,
    operator: char,
    left: &[Value],
    right: &[Value],
    ty: &Type,
) -> Vec<Value> {
    let (x, y) = (left[0], right[0]);
    match ty {
        Type::I32 | Type::I64 => vec![match operator {
            '+' => {
                let result = b.ins().sadd_overflow(x, y);
                checked_integer_operation(b, m, values, layouts, result)
            }
            '-' => {
                let result = b.ins().ssub_overflow(x, y);
                checked_integer_operation(b, m, values, layouts, result)
            }
            '*' => {
                let result = b.ins().smul_overflow(x, y);
                checked_integer_operation(b, m, values, layouts, result)
            }
            _ => checked_integer_division(b, m, values, layouts, x, y, ty),
        }],
        Type::U64 => vec![match operator {
            '+' => {
                let result = b.ins().uadd_overflow(x, y);
                checked_integer_operation(b, m, values, layouts, result)
            }
            '-' => {
                let result = b.ins().usub_overflow(x, y);
                checked_integer_operation(b, m, values, layouts, result)
            }
            '*' => {
                let result = b.ins().umul_overflow(x, y);
                checked_integer_operation(b, m, values, layouts, result)
            }
            _ => {
                raise_if_zero(b, m, values, layouts, y);
                b.ins().udiv(x, y)
            }
        }],
        Type::I128 | Type::U128 => {
            let slot = b.create_sized_stack_slot(StackSlotData::new(StackSlotKind::ExplicitSlot, 16, 3));
            let out = b.ins().stack_addr(types::I64, slot, 0);
            let operator = b.ins().iconst(types::I64, operator as i64);
            let unsigned = b.ins().iconst(types::I64, i64::from(!ty.is_signed()));
            let _ = runtime_call(
                b,
                m,
                "xenith_wide_arithmetic",
                vec![AbiParam::new(types::I64); 7],
                vec![],
                &[left[0], left[1], right[0], right[1], operator, unsigned, out],
            );
            vec![b.ins().stack_load(types::I64, slot, 0), b.ins().stack_load(types::I64, slot, 8)]
        }
        // The smaller ones are worked out in 64 bits, which hold any result of theirs.
        _ => {
            let (x, y) = (widen(b, x, ty), widen(b, y, ty));
            let result = match operator {
                '+' => b.ins().iadd(x, y),
                '-' => b.ins().isub(x, y),
                '*' => b.ins().imul(x, y),
                _ => {
                    raise_if_zero(b, m, values, layouts, y);
                    b.ins().sdiv(x, y)
                }
            };
            let (least, most) = ty.limits().expect("an integer type");
            let below = b.ins().icmp_imm(IntCC::SignedLessThan, result, least as i64);
            let above = b.ins().icmp_imm(IntCC::SignedGreaterThan, result, most as i64);
            let outside = b.ins().bor(below, above);
            raise_if(b, m, values, layouts, outside, raise_overflow);
            vec![b.ins().ireduce(flat(ty, layouts)[0], result)]
        }
    }
}

fn raise_if_zero(
    b: &mut FunctionBuilder,
    m: &mut ObjectModule,
    values: &Values,
    layouts: &HashMap<String, StructLayout>,
    divisor: Value,
) {
    let by_zero = b.ins().icmp_imm(IntCC::Equal, divisor, 0);
    raise_if(b, m, values, layouts, by_zero, |b, m| {
        let _ = runtime_call(b, m, "xenith_raise_division_by_zero", vec![], vec![], &[]);
    });
}

/// Compares two numbers of 128 bits, each a low and a high half.
fn wide_comparison(b: &mut FunctionBuilder, operator: &str, left: &[Value], right: &[Value], signed: bool) -> Value {
    let not = |b: &mut FunctionBuilder, value: Value| b.ins().icmp_imm(IntCC::Equal, value, 0);
    let less = |b: &mut FunctionBuilder, x: &[Value], y: &[Value]| {
        let high = if signed { IntCC::SignedLessThan } else { IntCC::UnsignedLessThan };
        let high_less = b.ins().icmp(high, x[1], y[1]);
        let high_equal = b.ins().icmp(IntCC::Equal, x[1], y[1]);
        let low_less = b.ins().icmp(IntCC::UnsignedLessThan, x[0], y[0]);
        let low_decides = b.ins().band(high_equal, low_less);
        b.ins().bor(high_less, low_decides)
    };
    match operator {
        "<" => less(b, left, right),
        ">" => less(b, right, left),
        "<=" => {
            let greater = less(b, right, left);
            not(b, greater)
        }
        ">=" => {
            let smaller = less(b, left, right);
            not(b, smaller)
        }
        _ => {
            let low = b.ins().icmp(IntCC::Equal, left[0], right[0]);
            let high = b.ins().icmp(IntCC::Equal, left[1], right[1]);
            let equal = b.ins().band(low, high);
            if operator == "!=" { not(b, equal) } else { equal }
        }
    }
}

/// `u8(x)`, `f32(x)`, `char(x)` and the like: the value of the type `from` as one of the
/// type `to`. A number with a fraction loses it, towards zero. A value that the new type
/// doesn't have is an error.
fn convert(
    b: &mut FunctionBuilder,
    m: &mut ObjectModule,
    values: &Values,
    layouts: &HashMap<String, StructLayout>,
    value: Vec<Value>,
    from: &Type,
    to: &Type,
) -> Vec<Value> {
    if from == to {
        return value;
    }
    let lane = flat(to, layouts)[0];
    let unsigned = |b: &mut FunctionBuilder, ty: &Type| b.ins().iconst(types::I64, i64::from(!ty.is_signed()));
    if to.is_float() {
        return vec![match from {
            Type::F32 => b.ins().fpromote(types::F64, value[0]),
            Type::F64 => b.ins().fdemote(types::F32, value[0]),
            Type::I128 | Type::U128 => {
                let name = if *to == Type::F32 { "xenith_wide_to_f32" } else { "xenith_wide_to_f64" };
                let unsigned = unsigned(b, from);
                runtime_call(
                    b,
                    m,
                    name,
                    vec![AbiParam::new(types::I64); 3],
                    vec![AbiParam::new(lane)],
                    &[value[0], value[1], unsigned],
                )[0]
            }
            Type::U64 => b.ins().fcvt_from_uint(lane, value[0]),
            _ => {
                let wide = widen(b, value[0], from);
                b.ins().fcvt_from_sint(lane, wide)
            }
        }];
    }
    if from.is_float() {
        let number = if *from == Type::F32 { b.ins().fpromote(types::F64, value[0]) } else { value[0] };
        if to.bits() == 128 {
            let slot = b.create_sized_stack_slot(StackSlotData::new(StackSlotKind::ExplicitSlot, 16, 3));
            let out = b.ins().stack_addr(types::I64, slot, 0);
            let unsigned = unsigned(b, to);
            let _ = runtime_call(
                b,
                m,
                "xenith_f64_to_wide",
                vec![AbiParam::new(types::F64), AbiParam::new(types::I64), AbiParam::new(types::I64)],
                vec![],
                &[number, unsigned, out],
            );
            return vec![b.ins().stack_load(types::I64, slot, 0), b.ins().stack_load(types::I64, slot, 8)];
        }
        // Without its fraction it has to be a value of the type. Neither bound is true of
        // a number that is none (NaN), so that is an error too.
        let bits = to.bits() as i32;
        let (above, below) = if to.is_signed() {
            (2f64.powi(bits - 1), -(2f64.powi(bits - 1)))
        } else {
            (2f64.powi(bits), 0.0)
        };
        let above = b.ins().f64const(above);
        let high = b.ins().fcmp(FloatCC::LessThan, number, above);
        // The smallest `i64` is a float itself, and the one below it is not.
        let low = if *to == Type::I64 {
            let below = b.ins().f64const(below);
            b.ins().fcmp(FloatCC::GreaterThanOrEqual, number, below)
        } else {
            let below = b.ins().f64const(below - 1.0);
            b.ins().fcmp(FloatCC::GreaterThan, number, below)
        };
        let fits = b.ins().band(high, low);
        let outside = b.ins().icmp_imm(IntCC::Equal, fits, 0);
        raise_if(b, m, values, layouts, outside, raise_overflow);
        let whole = if *to == Type::U64 {
            b.ins().fcvt_to_uint_sat(types::I64, number)
        } else {
            b.ins().fcvt_to_sint_sat(types::I64, number)
        };
        return vec![if lane == types::I64 { whole } else { b.ins().ireduce(lane, whole) }];
    }
    // From here both are whole numbers, or the `char` that is the number of its character.
    let range = |ty: &Type| ty.limits().unwrap_or((0, 0x10FFFF));
    let (mut least, mut most) = range(from);
    let mut wide = if from.bits() == 128 {
        let (low, high) = (value[0], value[1]);
        if to.bits() == 128 {
            // The same bits are another number only when the first of them is set.
            let outside = b.ins().icmp_imm(IntCC::SignedLessThan, high, 0);
            raise_if(b, m, values, layouts, outside, raise_overflow);
            return value;
        }
        let outside = if *to == Type::U64 {
            (least, most) = range(to);
            b.ins().icmp_imm(IntCC::NotEqual, high, 0)
        } else {
            (least, most) = range(&Type::I64);
            let negative = b.ins().icmp_imm(IntCC::SignedLessThan, low, 0);
            if from.is_signed() {
                // The high half only repeats the sign of a number that 64 bits hold.
                let sign = b.ins().sshr_imm(low, 63);
                b.ins().icmp(IntCC::NotEqual, high, sign)
            } else {
                let large = b.ins().icmp_imm(IntCC::NotEqual, high, 0);
                b.ins().bor(large, negative)
            }
        };
        raise_if(b, m, values, layouts, outside, raise_overflow);
        low
    } else {
        widen(b, value[0], from)
    };
    if to.bits() == 128 {
        if from.is_signed() && !to.is_signed() {
            let negative = b.ins().icmp_imm(IntCC::SignedLessThan, wide, 0);
            raise_if(b, m, values, layouts, negative, raise_overflow);
        }
        let high = if from.is_signed() { b.ins().sshr_imm(wide, 63) } else { b.ins().iconst(types::I64, 0) };
        return vec![wide, high];
    }
    if *to == Type::Char {
        // More than a range: the numbers in the middle that are no character are left out.
        if most > i64::MAX as u128 {
            let outside = b.ins().icmp_imm(IntCC::SignedLessThan, wide, 0);
            raise_if(b, m, values, layouts, outside, raise_overflow);
        }
        return runtime_call(
            b,
            m,
            "xenith_char_checked",
            vec![AbiParam::new(types::I64)],
            vec![AbiParam::new(types::I32)],
            &[wide],
        );
    }
    let (target_least, target_most) = range(to);
    let mut outside = Vec::new();
    if most > i64::MAX as u128 {
        // A `u64`: every bit counts, and none is a sign.
        if target_most < most {
            outside.push(b.ins().icmp_imm(IntCC::UnsignedGreaterThan, wide, target_most as i64));
        }
    } else {
        if least < target_least {
            outside.push(b.ins().icmp_imm(IntCC::SignedLessThan, wide, target_least as i64));
        }
        if most > target_most {
            outside.push(b.ins().icmp_imm(IntCC::SignedGreaterThan, wide, target_most as i64));
        }
    }
    if let Some(first) = outside.first().copied() {
        let any = outside[1..].iter().fold(first, |any, other| b.ins().bor(any, *other));
        raise_if(b, m, values, layouts, any, raise_overflow);
    }
    if lane != types::I64 {
        wide = b.ins().ireduce(lane, wide);
    }
    vec![wide]
}

/// The name that the value of a `match` on plain values has while its cases are compared.
const MATCHED: &str = "match subject";

/// Runtime functions that can't raise an error, or that report one.
const NEVER_RAISE: &[&str] = &[
    "xenith_retain",
    "xenith_release",
    "xenith_free",
    "xenith_string_equal",
    "xenith_map_len",
    "xenith_echo",
    "xenith_error_abort_if_pending",
    "xenith_error_catch",
    "xenith_set_descriptor",
    "xenith_format_i64",
    "xenith_format_u64",
    "xenith_format_wide",
    "xenith_format_f64",
    "xenith_format_f32",
    "xenith_format_char",
    "xenith_wide_to_f64",
    "xenith_wide_to_f32",
    "xenith_return_texts",
];

fn runtime_call(
    b: &mut FunctionBuilder,
    m: &mut ObjectModule,
    name: &str,
    params: Vec<AbiParam>,
    returns: Vec<AbiParam>,
    arguments: &[Value],
) -> Vec<Value> {
    let raises = !NEVER_RAISE.contains(&name);
    if raises {
        emit_error_site(b, m);
        note_raise();
    }
    let mut signature = m.make_signature();
    signature.params = params;
    signature.returns = returns;
    let function = m
        .declare_function(name, Linkage::Import, &signature)
        .expect("runtime declaration");
    let callee = m.declare_func_in_func(function, b.func);
    // It is linked into the same file, so the call can go straight to it.
    b.func.dfg.ext_funcs[callee].colocated = true;
    let call = b.ins().call(callee, arguments);
    b.inst_results(call).to_vec()
}

/// Where the result is in an `XenithPromise`.
const PROMISE_VALUE: i32 = 64;

/// Lowers a call that has to do with tasks. `None` if it is another one.
fn lower_task_call(
    b: &mut FunctionBuilder,
    expression: &Expr,
    v: &Values,
    ids: &HashMap<String, (FuncId, Type)>,
    m: &mut ObjectModule,
    l: &HashMap<String, StructLayout>,
) -> Option<(Vec<Value>, Type)> {
    let Expr::Call { name, type_arguments, arguments, .. } = expression else {
        return None;
    };
    let word = || AbiParam::new(types::I64);
    match name.as_str() {
        NEW_TASK => {
            let result = &type_arguments[0];
            let size = b.ins().iconst(types::I64, i64::from(return_layout(result, l).0));
            let descriptor = type_descriptor(b, m, result, l);
            let task = runtime_call(
                b, m, "xenith_promise_new", vec![word(); 2], vec![word()], &[size, descriptor],
            );
            Some((task, Type::Task(Box::new(result.clone()))))
        }
        RUN_TASK => {
            let task = lower_operand(b, &arguments[0], v, ids, m, l).0[0];
            let work = lower_operand(b, &arguments[1], v, ids, m, l).0;
            let _ = runtime_call(
                b, m, "xenith_promise_run", vec![word(); 3], vec![], &[task, work[0], work[1]],
            );
            Some((vec![b.ins().iconst(types::I8, 0)], Type::Null))
        }
        FINISH_TASK => {
            let task = lower_operand(b, &arguments[0], v, ids, m, l).0[0];
            // The task owns its result from here on.
            let (lanes, ty) = lower(b, &arguments[1], v, ids, m, l);
            for (lane, (_, offset)) in lanes.iter().zip(return_layout(&ty, l).1) {
                b.ins().store(MemFlags::new(), *lane, task, PROMISE_VALUE + offset);
            }
            let _ = runtime_call(b, m, "xenith_promise_finish", vec![word()], vec![], &[task]);
            Some((vec![b.ins().iconst(types::I8, 0)], Type::Null))
        }
        AWAIT => {
            let task = lower(b, &arguments[0], v, ids, m, l);
            // Another task may drop it in the meantime, such as from a list.
            emit_retain_borrowed(b, &arguments[0], &task.0, &task.1, m, l);
            hold(&task, l);
            let Type::Task(result) = task.1 else { unreachable!() };
            let place = runtime_call(
                b, m, "xenith_promise_wait", vec![word()], vec![word()], &[task.0[0]],
            )[0];
            let lanes: Vec<Value> = return_layout(&result, l)
                .1
                .into_iter()
                .map(|(ty, offset)| b.ins().load(ty, MemFlags::new(), place, offset))
                .collect();
            adjust_managed_value(b, &lanes, &result, true, m, l);
            Some((lanes, *result))
        }
        _ => None,
    }
}

/// Calls one of `check::host_functions`. Each lane of the result has 8 bytes, whatever its
/// type.
fn host_call(
    b: &mut FunctionBuilder,
    m: &mut ObjectModule,
    name: &str,
    arguments: &[Value],
    result: &Type,
    layouts: &HashMap<String, StructLayout>,
) -> Vec<Value> {
    let mut lanes: Vec<Value> = arguments
        .iter()
        .map(|value| match b.func.dfg.value_type(*value) {
            types::I8 => b.ins().uextend(types::I64, *value),
            types::I32 => b.ins().sextend(types::I64, *value),
            _ => *value,
        })
        .collect();
    let results = if *result == Type::Null { Vec::new() } else { flat(result, layouts) };
    let slot = b.create_sized_stack_slot(StackSlotData::new(
        StackSlotKind::ExplicitSlot,
        8 * results.len() as u32,
        3,
    ));
    if !results.is_empty() {
        lanes.push(b.ins().stack_addr(types::I64, slot, 0));
    }
    let parameters = lanes.iter().map(|lane| AbiParam::new(b.func.dfg.value_type(*lane))).collect();
    let _ = runtime_call(b, m, &format!("xenith_{name}"), parameters, vec![], &lanes);
    if results.is_empty() {
        return vec![b.ins().iconst(types::I8, 0)];
    }
    results
        .into_iter()
        .enumerate()
        .map(|(index, lane)| b.ins().stack_load(lane, slot, 8 * index as i32))
        .collect()
}

fn lane_metadata(
    b: &mut FunctionBuilder,
    ty: &Type,
    layouts: &HashMap<String, StructLayout>,
) -> (Value, Value, i64) {
    let (_, lanes) = return_layout(ty, layouts);
    let count = lanes.len() as i64;
    let offsets = b.create_sized_stack_slot(StackSlotData::new(
        StackSlotKind::ExplicitSlot,
        (count.max(1) * 8) as u32,
        3,
    ));
    let widths = b.create_sized_stack_slot(StackSlotData::new(
        StackSlotKind::ExplicitSlot,
        (count.max(1) * 8) as u32,
        3,
    ));
    for (index, (lane, offset)) in lanes.iter().enumerate() {
        let position = (index * 8) as i32;
        let offset_slot = b.ins().stack_addr(types::I64, offsets, position);
        let offset_value = b.ins().iconst(types::I64, *offset as i64);
        b.ins().store(MemFlags::new(), offset_value, offset_slot, 0);
        let width_slot = b.ins().stack_addr(types::I64, widths, position);
        let width_value = b.ins().iconst(types::I64, lane.bytes() as i64);
        b.ins().store(MemFlags::new(), width_value, width_slot, 0);
    }
    (
        b.ins().stack_addr(types::I64, offsets, 0),
        b.ins().stack_addr(types::I64, widths, 0),
        count,
    )
}

fn aggregate_collection_supported_type(ty: &Type, layouts: &HashMap<String, StructLayout>) -> bool {
    matches!(ty, Type::Named(_))
        && !flat(ty, layouts).is_empty()
        && flat(ty, layouts).len() <= 8
        && flat(ty, layouts)
            .iter()
            .all(|lane| *lane == types::I8 || *lane == types::I32 || *lane == types::I64)
}

fn callback_collection_supported_type(ty: &Type, layouts: &HashMap<String, StructLayout>) -> bool {
    let lanes = flat(ty, layouts);
    !lanes.is_empty()
        && lanes.len() <= 8
        && lanes
            .iter()
            .all(|lane| *lane == types::I8 || *lane == types::I32 || *lane == types::I64)
}

/// An array with a 1 for each lane that is the pointer of a text, and 0 for the others.
fn text_lanes(
    b: &mut FunctionBuilder,
    ty: &Type,
    layouts: &HashMap<String, StructLayout>,
) -> Value {
    let count = flat(ty, layouts).len();
    let mut kinds = vec![0; count];
    for reference in references(ty, layouts) {
        if let Reference::Text(lane) = reference {
            kinds[lane] = 1;
        }
    }
    let slot = StackSlotData::new(StackSlotKind::ExplicitSlot, count.max(1) as u32 * 8, 3);
    let slot = b.create_sized_stack_slot(slot);
    for (lane, kind) in kinds.into_iter().enumerate() {
        let kind = b.ins().iconst(types::I64, kind);
        b.ins().stack_store(kind, slot, lane as i32 * 8);
    }
    b.ins().stack_addr(types::I64, slot, 0)
}

/// Where an expression starts, if it or its leftmost operand says so.
fn expression_span(expression: &Expr) -> Option<Span> {
    match expression {
        Expr::Located(_, span)
        | Expr::Index { span, .. }
        | Expr::Call { span, .. }
        | Expr::Binary(_, _, _, span) => Some(*span),
        Expr::Field { base, .. } => expression_span(base),
        _ => None,
    }
}

fn lower_index_assignment(
    b: &mut FunctionBuilder,
    base: &Expr,
    index: &Expr,
    value: &Expr,
    values: &Values,
    ids: &HashMap<String, (FuncId, Type)>,
    m: &mut ObjectModule,
    layouts: &HashMap<String, StructLayout>,
) {
    if let Some(span) = expression_span(base).or_else(|| expression_span(index)) {
        locate_errors(span);
    }
    let operands = held();
    let (raw, collection_type) = lower_operand(b, base, values, ids, m, layouts);
    let index = lower_operand(b, index, values, ids, m, layouts).0;
    if let Type::Map(_, element_type) = &collection_type {
        let lowered_value = lower_binding(b, value, Some(element_type), values, ids, m, layouts);
        if is_owned(value) {
            hold(&lowered_value, layouts);
        }
        let (width, lanes) = return_layout(element_type, layouts);
        let buffer =
            b.create_sized_stack_slot(StackSlotData::new(StackSlotKind::ExplicitSlot, width, 3));
        let pointer = b
            .ins()
            .stack_addr(m.target_config().pointer_type(), buffer, 0);
        for (item, (_, offset)) in lowered_value.0.iter().copied().zip(lanes.iter()) {
            b.ins().store(MemFlags::new(), item, pointer, *offset);
        }
        let descriptor = type_descriptor(b, m, element_type, layouts);
        let _ = runtime_call(
            b,
            m,
            "xenith_map_assign",
            vec![AbiParam::new(types::I64); 5],
            vec![],
            &[raw[0], index[0], index[1], pointer, descriptor],
        );
        release_operands(b, operands, m, layouts);
        return;
    }
    let (element_type, pointer) = match collection_type.clone() {
        Type::List(element) => {
            let width = return_layout(&element, layouts).0;
            (
                *element,
                list_element(b, m, values, layouts, raw[0], index[0], width),
            )
        }
        Type::Bytes => (
            Type::Bytes,
            list_element(b, m, values, layouts, raw[0], index[0], 1),
        ),
        _ => unreachable!(),
    };
    let lowered_value = lower(b, value, values, ids, m, layouts);
    if collection_type == Type::Bytes {
        let byte = lowered_value.0[0];
        let narrowed = b.ins().ireduce(types::I8, byte);
        b.ins().store(MemFlags::new(), narrowed, pointer, 0);
        release_operands(b, operands, m, layouts);
        return;
    }
    let (_, lanes) = return_layout(&element_type, layouts);
    store_in_collection(b, value, &lowered_value, pointer, &lanes, m, layouts);
    release_operands(b, operands, m, layouts);
}

/// Replaces the value in an element of a list or map, or in part of one, at the offsets
/// in `lanes`.
fn store_in_collection(
    b: &mut FunctionBuilder,
    value: &Expr,
    (lowered, ty): &(Vec<Value>, Type),
    pointer: Value,
    lanes: &[(ClifType, i32)],
    m: &mut ObjectModule,
    layouts: &HashMap<String, StructLayout>,
) {
    emit_retain_borrowed(b, value, lowered, ty, m, layouts);
    let old: Vec<Value> = lanes
        .iter()
        .map(|(ty, offset)| b.ins().load(*ty, MemFlags::new(), pointer, *offset))
        .collect();
    for (item, (_, offset)) in lowered.iter().zip(lanes) {
        b.ins().store(MemFlags::new(), *item, pointer, *offset);
    }
    emit_release_one(b, &old, ty, m, layouts);
}

/// Splits a place into what comes before its last fields, and those fields:
/// `items[0].position.x` gives `items[0]` and `[position, x]`.
fn field_path(place: &Expr) -> (&Expr, Vec<&str>) {
    let mut fields = Vec::new();
    let mut base = unlocated(place);
    while let Expr::Field { base: inner, name } = base {
        fields.push(name.as_str());
        base = unlocated(inner);
    }
    fields.reverse();
    (base, fields)
}

/// The lanes of a value that a nested field takes up, and the field's type.
fn field_lanes(
    ty: &Type,
    fields: &[&str],
    layouts: &HashMap<String, StructLayout>,
) -> (std::ops::Range<usize>, Type) {
    let mut ty = ty.clone();
    let mut start = 0;
    for name in fields {
        let Type::Named(structure) = &ty else {
            unreachable!("checked field")
        };
        let fields = &layouts[structure].fields;
        let position = fields
            .iter()
            .position(|(field, _)| field == name)
            .expect("checked field");
        start += fields[..position]
            .iter()
            .map(|(_, ty)| flat(ty, layouts).len())
            .sum::<usize>();
        ty = fields[position].1.clone();
    }
    (start..start + flat(&ty, layouts).len(), ty)
}

/// Changes one field in place. For a struct in a variable, it returns the variable and
/// its new lanes, which the caller has to record.
fn lower_field_assignment(
    b: &mut FunctionBuilder,
    target: &Expr,
    value: &Expr,
    values: &Values,
    ids: &HashMap<String, (FuncId, Type)>,
    m: &mut ObjectModule,
    layouts: &HashMap<String, StructLayout>,
) -> Option<(String, Vec<Value>)> {
    let (base, fields) = field_path(target);
    if let Expr::Name(name) = base {
        let (mut lanes, ty) = values[name].clone();
        let (range, field_type) = field_lanes(&ty, &fields, layouts);
        let (lowered, _) = lower_binding(b, value, Some(&field_type), values, ids, m, layouts);
        emit_retain_borrowed(b, value, &lowered, &field_type, m, layouts);
        emit_release_one(b, &lanes[range.clone()], &field_type, m, layouts);
        lanes[range].copy_from_slice(&lowered);
        return Some((name.clone(), lanes));
    }
    let Expr::Index {
        base: collection,
        index,
        span,
    } = base
    else {
        unreachable!("the parser only accepts places")
    };
    let operands = held();
    let (raw, collection_type) = lower_operand(b, collection, values, ids, m, layouts);
    let index = lower_operand(b, index, values, ids, m, layouts).0;
    let (Type::List(element) | Type::Map(_, element)) = &collection_type else {
        unreachable!("checked place")
    };
    let (range, field_type) = field_lanes(element, &fields, layouts);
    let lowered = lower_binding(b, value, Some(&field_type), values, ids, m, layouts);
    let (width, lanes) = return_layout(element, layouts);
    locate_errors(*span);
    let pointer = if matches!(collection_type, Type::List(_)) {
        list_element(b, m, values, layouts, raw[0], index[0], width)
    } else {
        let raises = unchecked_raises();
        let pointer = runtime_call(
            b,
            m,
            "xenith_map_at",
            vec![AbiParam::new(types::I64); 3],
            vec![AbiParam::new(types::I64)],
            &[raw[0], index[0], index[1]],
        )[0];
        emit_needed_error_check(b, values, raises, m, layouts);
        pointer
    };
    store_in_collection(b, value, &lowered, pointer, &lanes[range], m, layouts);
    release_operands(b, operands, m, layouts);
    None
}

fn lower_binding(
    b: &mut FunctionBuilder,
    value: &Expr,
    annotation: Option<&Type>,
    values: &Values,
    ids: &HashMap<String, (FuncId, Type)>,
    m: &mut ObjectModule,
    layouts: &HashMap<String, StructLayout>,
) -> (Vec<Value>, Type) {
    match (annotation, unlocated(value)) {
        (Some(Type::Function(_, _)), Expr::Name(name)) if ids.contains_key(name) => {
            let callee = m.declare_func_in_func(ids[name].0, b.func);
            let env = b.ins().iconst(types::I64, 0);
            (
                vec![b.ins().func_addr(types::I64, callee), env],
                annotation.cloned().unwrap(),
            )
        }
        (Some(ty @ Type::List(_)), Expr::List(elements, _)) if elements.is_empty() => {
            empty_literal(b, ty, m, layouts)
        }
        (Some(ty @ Type::Map(..)), Expr::Map(pairs, _)) if pairs.is_empty() => {
            empty_literal(b, ty, m, layouts)
        }
        _ => lower(b, value, values, ids, m, layouts),
    }
}

/// `[]` or `{}` of this type.
fn empty_literal(
    b: &mut FunctionBuilder,
    ty: &Type,
    m: &mut ObjectModule,
    layouts: &HashMap<String, StructLayout>,
) -> (Vec<Value>, Type) {
    let lanes = match ty {
        Type::List(element) => vec![empty_list(b, m, return_layout(element, layouts).0)],
        Type::Map(_, value_type) => {
            let zero = b.ins().iconst(types::I64, 0);
            let width = b
                .ins()
                .iconst(types::I64, return_layout(value_type, layouts).0 as i64);
            let raw = runtime_call(
                b,
                m,
                "xenith_map_new",
                vec![AbiParam::new(types::I64), AbiParam::new(types::I64)],
                vec![AbiParam::new(types::I64)],
                &[zero, width],
            );
            describe_elements(b, m, raw[0], value_type, layouts);
            raw
        }
        _ => unreachable!("only lists and maps have empty literals"),
    };
    (lanes, ty.clone())
}

// `XenithList` in runtime.rs: its length comes first and its elements at this offset.
const LIST_DATA: i64 = 32;

// The size of `XenithRcHeader` in runtime.rs, which comes before every text.
const TEXT_HEADER: i64 = 32;

// `XENITH_RC_MAGIC` in runtime.rs.
const RC_MAGIC: i64 = 0x5845_4e52;

/// An empty list, which is a constant: a header of zeros, so that it is never freed, and
/// a `XenithList`. The runtime makes a new list when something is appended.
fn empty_list(b: &mut FunctionBuilder, m: &mut ObjectModule, width: u32) -> Value {
    let known = EMPTY_LISTS.with(|lists| lists.borrow().get(&width).copied());
    let data = known.unwrap_or_else(|| {
        let id = constant_data(m, "empty_list", |_, data| {
            let mut bytes = vec![0; (TEXT_HEADER + LIST_DATA) as usize];
            let place = TEXT_HEADER as usize + 8;
            bytes[place..place + 8].copy_from_slice(&i64::from(width).to_ne_bytes());
            data.define(bytes.into());
            data.set_align(8);
        })
        .expect("empty list definition");
        EMPTY_LISTS.with(|lists| lists.borrow_mut().insert(width, id));
        id
    });
    let data = m.declare_data_in_func(data, b.func);
    let data = b.ins().symbol_value(m.target_config().pointer_type(), data);
    b.ins().iadd_imm(data, TEXT_HEADER)
}

fn list_length(b: &mut FunctionBuilder, list: Value) -> Value {
    b.ins().load(types::I64, checks::length_flags(), list, 0)
}

/// The address of an element, after checking that the index is in bounds.
fn list_element(
    b: &mut FunctionBuilder,
    m: &mut ObjectModule,
    values: &Values,
    layouts: &HashMap<String, StructLayout>,
    list: Value,
    index: Value,
    width: u32,
) -> Value {
    let index = b.ins().sextend(types::I64, index);
    let length = list_length(b, list);
    // As unsigned numbers, negative indexes are larger than any length.
    let outside = b
        .ins()
        .icmp(IntCC::UnsignedGreaterThanOrEqual, index, length);
    raise_if(b, m, values, layouts, outside, |b, m| {
        let _ = runtime_call(b, m, "xenith_raise_index", vec![], vec![], &[]);
    });
    let offset = b.ins().imul_imm(index, i64::from(width));
    let data = b.ins().iadd_imm(list, LIST_DATA);
    b.ins().iadd(data, offset)
}

/// Runs `raise` out of line when `failed` is true, and leaves with its error.
fn raise_if(
    b: &mut FunctionBuilder,
    m: &mut ObjectModule,
    values: &Values,
    layouts: &HashMap<String, StructLayout>,
    failed: Value,
    raise: impl FnOnce(&mut FunctionBuilder, &mut ObjectModule),
) {
    let raised = b.create_block();
    let next = b.create_block();
    b.set_cold_block(raised);
    b.ins().brif(failed, raised, &[], next, &[]);
    b.switch_to_block(raised);
    b.seal_block(raised);
    // Leaving checks this error, so it doesn't need another check.
    let raises = unchecked_raises();
    raise(b, m);
    UNCHECKED_RAISES.with(|unchecked| unchecked.set(raises));
    emit_error_exit(b, values, None, m, layouts);
    b.switch_to_block(next);
    b.seal_block(next);
}

fn checked_integer_operation(
    b: &mut FunctionBuilder,
    m: &mut ObjectModule,
    values: &Values,
    layouts: &HashMap<String, StructLayout>,
    (value, overflow): (Value, Value),
) -> Value {
    raise_if(b, m, values, layouts, overflow, raise_overflow);
    value
}

fn raise_overflow(b: &mut FunctionBuilder, m: &mut ObjectModule) {
    let _ = runtime_call(b, m, "xenith_raise_overflow", vec![], vec![], &[]);
}

fn checked_integer_division(
    b: &mut FunctionBuilder,
    m: &mut ObjectModule,
    values: &Values,
    layouts: &HashMap<String, StructLayout>,
    left: Value,
    right: Value,
    ty: &Type,
) -> Value {
    let by_zero = b.ins().icmp_imm(IntCC::Equal, right, 0);
    raise_if(b, m, values, layouts, by_zero, |b, m| {
        let _ = runtime_call(b, m, "xenith_raise_division_by_zero", vec![], vec![], &[]);
    });
    // The smallest integer has no positive counterpart.
    let smallest = if *ty == Type::I32 {
        i64::from(i32::MIN)
    } else {
        i64::MIN
    };
    let is_smallest = b.ins().icmp_imm(IntCC::Equal, left, smallest);
    let negates = b.ins().icmp_imm(IntCC::Equal, right, -1);
    let overflow = b.ins().band(is_smallest, negates);
    raise_if(b, m, values, layouts, overflow, raise_overflow);
    b.ins().sdiv(left, right)
}

pub fn link_host(object: &Path, executable: &Path) -> Result<(), NativeError> {
    link(object, executable, &[])
}

fn link(object: &Path, executable: &Path, options: &[&str]) -> Result<(), NativeError> {
    let runtime = super::runtime::compiled(object.parent().unwrap())?;
    let out = Command::new("cc")
        .args(options)
        .arg(object)
        .arg(runtime)
        .args(super::runtime::host_link_args())
        .arg("-o")
        .arg(executable)
        .output()
        .map_err(compiler_error)?;
    if out.status.success() {
        Ok(())
    } else {
        Err(NativeError::toolchain(format!(
            "the C compiler could not link the program\n{}",
            String::from_utf8_lossy(&out.stderr).trim_end()
        )))
    }
}

/// Links a program without `main` as a library that another program can load.
pub fn link_library(object: &Path, library: &Path) -> Result<(), NativeError> {
    let kind = if cfg!(target_os = "macos") { "-dynamiclib" } else { "-shared" };
    link(object, library, &[kind])
}

pub(super) fn compiler_error(error: std::io::Error) -> NativeError {
    if error.kind() == std::io::ErrorKind::NotFound {
        NativeError::toolchain(missing_c_compiler())
    } else {
        NativeError::toolchain(format!("could not run the C compiler `cc`: {error}"))
    }
}

/// Xenith links programs with the host's `cc`; say how to get one.
pub fn missing_c_compiler() -> String {
    let install = if cfg!(target_os = "macos") {
        "install the Xcode Command Line Tools with `xcode-select --install`"
    } else {
        "install a C compiler, for example with `sudo apt install build-essential`"
    };
    format!("no C compiler found: Xenith links programs with `cc`\nhelp: {install}, then run `xenith doctor`")
}
