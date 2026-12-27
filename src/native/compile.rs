//! Compiles functions on all processor cores. Turning Cranelift's representation into
//! machine code is most of the work of a build, and it needs nothing but the function
//! itself. The rest, which shares the module, stays on one thread.

use super::{checks, frames};
use cranelift_codegen::{
    Context, FinalizedMachReloc, control::ControlPlane, ir::Function, isa::OwnedTargetIsa,
};
use cranelift_module::{FuncId, Module};
use cranelift_object::ObjectModule;
use std::{
    sync::{
        Arc, Mutex,
        mpsc::{Receiver, Sender, channel},
    },
    thread::JoinHandle,
};

/// How many functions are worth another thread. Small programs get none.
const FUNCTIONS_PER_THREAD: usize = 16;

struct Compiled {
    id: FuncId,
    function: Function,
    alignment: u64,
    code: Vec<u8>,
    relocations: Vec<FinalizedMachReloc>,
}

/// The place of a function in the object, which doesn't depend on who compiles it when.
type Numbered<T> = (usize, T);

pub struct Compiler {
    isa: OwnedTargetIsa,
    queue: Sender<Numbered<(FuncId, Context)>>,
    waiting: Arc<Mutex<Receiver<Numbered<(FuncId, Context)>>>>,
    count: usize,
    threads: Vec<JoinHandle<Result<Vec<Numbered<Compiled>>, String>>>,
    most_threads: usize,
    stack_size: usize,
}

impl Compiler {
    pub fn new(isa: OwnedTargetIsa, stack_size: usize) -> Self {
        let (queue, waiting) = channel();
        Self {
            isa,
            queue,
            waiting: Arc::new(Mutex::new(waiting)),
            count: 0,
            threads: Vec::new(),
            // This thread also compiles, once there is nothing else to do.
            most_threads: std::thread::available_parallelism().map_or(0, |cores| cores.get() - 1),
            stack_size,
        }
    }

    pub fn add(&mut self, id: FuncId, context: Context) {
        self.queue
            .send((self.count, (id, context)))
            .expect("the compiler has the other end");
        self.count += 1;
        let wanted = (self.count / FUNCTIONS_PER_THREAD).min(self.most_threads);
        if self.threads.len() < wanted {
            let (isa, waiting) = (self.isa.clone(), self.waiting.clone());
            let thread = std::thread::Builder::new()
                .name("xenith-compile".into())
                .stack_size(self.stack_size)
                .spawn(move || compile_waiting(&isa, &waiting));
            // Without another thread it only takes longer.
            self.threads.extend(thread);
        }
    }

    /// Puts all functions into the object, in the order they were added.
    pub fn finish(self, m: &mut ObjectModule) -> Result<(), String> {
        // The threads end when nothing more can come.
        drop(self.queue);
        let mut compiled = compile_waiting(&self.isa, &self.waiting)?;
        for thread in self.threads {
            let others = thread
                .join()
                .unwrap_or_else(|panic| std::panic::resume_unwind(panic))?;
            compiled.extend(others);
        }
        compiled.sort_unstable_by_key(|(position, _)| *position);
        for (_, function) in compiled {
            m.define_function_bytes(
                function.id,
                &function.function,
                function.alignment,
                &function.code,
                &function.relocations,
            )
            .map_err(|error| error.to_string())?;
        }
        Ok(())
    }
}

fn compile_waiting(
    isa: &OwnedTargetIsa,
    waiting: &Mutex<Receiver<Numbered<(FuncId, Context)>>>,
) -> Result<Vec<Numbered<Compiled>>, String> {
    let mut all = Vec::new();
    loop {
        let next = waiting.lock().expect("receiving doesn't panic").recv();
        let Ok((position, (id, context))) = next else {
            return Ok(all);
        };
        all.push((position, compile(isa, id, context)?));
    }
}

fn compile(isa: &OwnedTargetIsa, id: FuncId, mut context: Context) -> Result<Compiled, String> {
    checks::remove_known(&mut context.func);
    let compiled = context
        .compile(&**isa, &mut ControlPlane::default())
        .map_err(|error| format!("{:?}\n{}", error.inner, error.func.display()))?;
    let alignment = u64::from(compiled.buffer.alignment);
    let mut code = compiled.code_buffer().to_vec();
    let relocations = compiled.buffer.relocs().to_vec();
    if isa.name() == "aarch64" {
        frames::join_steps(&mut code);
    }
    Ok(Compiled { id, function: context.func, alignment, code, relocations })
}
