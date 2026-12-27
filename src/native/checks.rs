//! Removes checks whose outcome is already known, right before Cranelift compiles a
//! function. An index that was in bounds once is in bounds again, and so is one that a
//! loop compares with the length of the list.
//!
//! Lists only change length when `append` grows one in place, which gives the program a
//! new pointer value. So the length that belongs to one pointer value never changes, and
//! two loads of it are the same number.

use cranelift_codegen::{
    cursor::{Cursor, FuncCursor},
    dominator_tree::{DominatorTree, DominatorTreePreorder},
    flowgraph::ControlFlowGraph,
    ir::{
        AliasRegion, Block, Function, Inst, InstBuilder, InstructionData, MemFlags, Opcode, Type,
        Value, ValueDef,
        condcodes::{CondCode, IntCC},
        types,
    },
};
use std::collections::{HashMap, HashSet};

/// Marks the loads of list lengths, which no store in the program changes.
pub fn length_flags() -> MemFlags {
    MemFlags::trusted().with_alias_region(Some(AliasRegion::Table))
}

struct Numbers<'a> {
    function: &'a Function,
    /// The first value that was found for each computation.
    first: HashMap<(InstructionData, Type), Value>,
    known: HashMap<Value, Value>,
}

impl Numbers<'_> {
    /// A value that is always equal to this one, and the same for all that are.
    fn of(&mut self, value: Value) -> Value {
        let value = self.function.dfg.resolve_aliases(value);
        if let Some(known) = self.known.get(&value) {
            return *known;
        }
        let number = match self.function.dfg.value_def(value) {
            ValueDef::Result(inst, 0) => {
                let mut data = self.function.dfg.insts[inst];
                let repeatable = match &mut data {
                    InstructionData::Load { flags, arg, .. } => {
                        let length = *flags == length_flags();
                        if length {
                            *arg = self.of(*arg);
                        }
                        length
                    }
                    InstructionData::Unary { arg, .. }
                    | InstructionData::BinaryImm64 { arg, .. }
                    | InstructionData::IntCompareImm { arg, .. } => {
                        *arg = self.of(*arg);
                        true
                    }
                    InstructionData::Binary { args, .. }
                    | InstructionData::IntCompare { args, .. }
                    | InstructionData::FloatCompare { args, .. } => {
                        *args = args.map(|arg| self.of(arg));
                        true
                    }
                    InstructionData::UnaryImm { .. } => true,
                    _ => false,
                };
                if repeatable {
                    let ty = self.function.dfg.value_type(value);
                    *self.first.entry((data, ty)).or_insert(value)
                } else {
                    value
                }
            }
            _ => value,
        };
        self.known.insert(value, number);
        number
    }

    fn compare(&self, value: Value) -> Option<(IntCC, Value, Value)> {
        match self.definition(value)? {
            InstructionData::IntCompare { cond, args, .. } => Some((cond, args[0], args[1])),
            _ => None,
        }
    }

    fn definition(&self, value: Value) -> Option<InstructionData> {
        let inst = self.function.dfg.value_def(value).inst()?;
        Some(self.function.dfg.insts[inst])
    }

    /// What `opcode` was applied to, if that is how the value was made.
    fn operand(&self, value: Value, opcode: Opcode) -> Option<Value> {
        match self.definition(value)? {
            InstructionData::Unary { opcode: found, arg } if found == opcode => Some(arg),
            _ => None,
        }
    }

    fn constant(&self, value: Value) -> Option<i64> {
        let value = self.function.dfg.resolve_aliases(value);
        match self.definition(value)? {
            InstructionData::UnaryImm { opcode: Opcode::Iconst, imm } => {
                // The bits above an `i32` may be anything.
                let narrow = self.function.dfg.value_type(value) == types::I32;
                Some(if narrow { i64::from(imm.bits() as i32) } else { imm.bits() })
            }
            _ => None,
        }
    }
}

/// Whether a counter is never negative: it starts at a constant that isn't, and only
/// ever grows. Additions either check for overflow, and leave the loop if there is one,
/// or are the step of a `for`, which ends before that.
fn counts_up(
    numbers: &Numbers,
    incoming: &HashMap<Block, Vec<Inst>>,
    value: Value,
    seen: &mut HashSet<Value>,
) -> bool {
    let function = numbers.function;
    let value = function.dfg.resolve_aliases(value);
    if !seen.insert(value) {
        return true;
    }
    if seen.len() > 32 {
        return false;
    }
    match function.dfg.value_def(value) {
        ValueDef::Param(block, position) => {
            let Some(jumps) = incoming.get(&block) else {
                return false;
            };
            jumps.iter().all(|jump| {
                function.dfg.insts[*jump]
                    .branch_destination(&function.dfg.jump_tables)
                    .iter()
                    .filter(|call| call.block(&function.dfg.value_lists) == block)
                    .all(|call| {
                        let argument = call.args_slice(&function.dfg.value_lists)[position];
                        counts_up(numbers, incoming, argument, seen)
                    })
            })
        }
        ValueDef::Result(inst, 0) => match function.dfg.insts[inst] {
            InstructionData::UnaryImm { .. } => {
                numbers.constant(value).is_some_and(|constant| constant >= 0)
            }
            InstructionData::Binary {
                opcode: Opcode::Iadd | Opcode::SaddOverflow,
                args: [counter, step],
            } if function.dfg.value_type(value) == types::I32 => {
                numbers.constant(step).is_some_and(|step| step >= 0)
                    && counts_up(numbers, incoming, counter, seen)
            }
            _ => false,
        },
        _ => false,
    }
}

/// A branch that is always taken the same way, once the checks before it have passed.
pub fn remove_known(function: &mut Function) {
    let graph = ControlFlowGraph::with_function(function);
    let dominators = DominatorTree::with_function(function, &graph);
    let mut tree = DominatorTreePreorder::new();
    tree.compute(&dominators);
    let Some(entry) = function.layout.entry_block() else {
        return;
    };

    let mut incoming: HashMap<Block, Vec<Inst>> = HashMap::new();
    for block in function.layout.blocks() {
        for edge in graph.pred_iter(block) {
            incoming.entry(block).or_default().push(edge.inst);
        }
    }

    let mut numbers = Numbers {
        function,
        first: HashMap::new(),
        known: HashMap::new(),
    };
    // What is known in the blocks between the entry and the current one.
    let mut facts: Vec<(Value, bool)> = Vec::new();
    let mut outcomes: Vec<(Inst, bool)> = Vec::new();
    let mut safe = Vec::new();
    let mut work = vec![(entry, 0)];
    while let Some((block, known)) = work.pop() {
        facts.truncate(known);
        if let Some([jump]) = incoming.get(&block).map(Vec::as_slice) {
            if let InstructionData::Brif { arg, blocks, .. } = numbers.function.dfg.insts[*jump] {
                let lists = &numbers.function.dfg.value_lists;
                let [yes, no] = blocks.map(|call| call.block(lists));
                if yes != no {
                    let condition = numbers.of(arg);
                    facts.push((condition, yes == block));
                }
            }
        }
        let last = numbers.function.layout.last_inst(block);
        if let Some(last) = last {
            if let InstructionData::Brif { arg, .. } = numbers.function.dfg.insts[last] {
                let condition = numbers.of(arg);
                let known = facts.iter().rev().find(|(fact, _)| *fact == condition);
                if let Some((_, outcome)) = known {
                    outcomes.push((last, *outcome));
                } else if within_length(&mut numbers, &incoming, &facts, condition) {
                    outcomes.push((last, false));
                } else if let Some(sum) = cannot_overflow(&mut numbers, &facts, arg) {
                    outcomes.push((last, false));
                    safe.push(sum);
                }
            }
        }
        let count = facts.len();
        work.extend(tree.children(block).map(|child| (child, count)));
    }

    for (inst, outcome) in outcomes {
        let InstructionData::Brif { blocks, .. } = function.dfg.insts[inst] else {
            unreachable!()
        };
        let target = blocks[usize::from(!outcome)];
        let lists = &function.dfg.value_lists;
        let (block, arguments) = (target.block(lists), target.args_slice(lists).to_vec());
        function.dfg.replace(inst).jump(block, &arguments);
    }
    for sum in safe {
        make_plain(function, sum);
    }
    remove_unreachable(function);
    remove_unused_loads(function);
}

/// The addition or subtraction that `overflow` is the overflow of, if there never is any
/// because of what its left side was compared with before.
fn cannot_overflow(numbers: &mut Numbers, facts: &[(Value, bool)], overflow: Value) -> Option<Inst> {
    let overflow = numbers.function.dfg.resolve_aliases(overflow);
    let ValueDef::Result(sum, 1) = numbers.function.dfg.value_def(overflow) else {
        return None;
    };
    let InstructionData::Binary { opcode, args: [left, right] } = numbers.function.dfg.insts[sum]
    else {
        return None;
    };
    let step = numbers.constant(right)?;
    let step = match opcode {
        Opcode::SaddOverflow => step,
        Opcode::SsubOverflow => step.checked_neg()?,
        _ => return None,
    };
    let (smallest, largest) = match numbers.function.dfg.value_type(left) {
        types::I32 => (i64::from(i32::MIN), i64::from(i32::MAX)),
        types::I64 => (i64::MIN, i64::MAX),
        _ => return None,
    };
    let left = numbers.of(left);
    let safe = facts.iter().any(|(fact, outcome)| {
        let Some((order, one, other)) = numbers.compare(*fact) else {
            return false;
        };
        let order = if *outcome { order } else { order.complement() };
        let (order, bound) = if numbers.of(one) == left {
            (order, other)
        } else if numbers.of(other) == left {
            (order.swap_args(), one)
        } else {
            return false;
        };
        let bound = numbers.constant(bound);
        match order {
            // Whatever it is less than, it isn't the largest number.
            IntCC::SignedLessThan => {
                let most = bound.unwrap_or(largest).saturating_sub(1);
                step >= 0 && step <= largest.saturating_sub(most)
            }
            IntCC::SignedLessThanOrEqual => {
                bound.is_some_and(|most| step >= 0 && step <= largest.saturating_sub(most))
            }
            IntCC::SignedGreaterThan => {
                let least = bound.unwrap_or(smallest).saturating_add(1);
                step <= 0 && step >= smallest.saturating_sub(least)
            }
            IntCC::SignedGreaterThanOrEqual => {
                bound.is_some_and(|least| step <= 0 && step >= smallest.saturating_sub(least))
            }
            _ => false,
        }
    });
    safe.then_some(sum)
}

/// Replaces an addition or subtraction that also gives its overflow by one that doesn't.
fn make_plain(function: &mut Function, sum: Inst) {
    let InstructionData::Binary { opcode, args: [left, right] } = function.dfg.insts[sum] else {
        unreachable!()
    };
    let [result, overflow] = *function.dfg.inst_results(sum) else {
        unreachable!()
    };
    function.dfg.clear_results(sum);
    let mut cursor = FuncCursor::new(function).at_inst(sum);
    let plain = match opcode {
        Opcode::SaddOverflow => cursor.ins().iadd(left, right),
        _ => cursor.ins().isub(left, right),
    };
    let none = cursor.ins().iconst(types::I8, 0);
    cursor.func.dfg.change_to_alias(result, plain);
    cursor.func.dfg.change_to_alias(overflow, none);
    cursor.remove_inst();
}

/// Whether `condition` says that an index is outside a list, while the loop around it
/// already compared the index with the list's length.
fn within_length(
    numbers: &mut Numbers,
    incoming: &HashMap<Block, Vec<Inst>>,
    facts: &[(Value, bool)],
    condition: Value,
) -> bool {
    let Some((IntCC::UnsignedGreaterThanOrEqual, wide, length)) = numbers.compare(condition) else {
        return false;
    };
    let Some(index) = numbers.operand(wide, Opcode::Sextend) else {
        return false;
    };
    let (index, length) = (numbers.of(index), numbers.of(length));
    let compared = facts.iter().any(|(fact, outcome)| {
        // `a < b` gives an i8, which the branch may test as `(a < b) != 0`.
        let Some((order, left, right)) = numbers.compare(*fact) else {
            return false;
        };
        let order = if *outcome { order } else { order.complement() };
        let (index_side, length_side) = match order {
            IntCC::SignedLessThan => (left, right),
            IntCC::SignedGreaterThan => (right, left),
            _ => return false,
        };
        // `len` gives the low half of the length. An index that isn't negative and is
        // below that is also below the whole length.
        numbers.of(index_side) == index
            && numbers
                .operand(length_side, Opcode::Ireduce)
                .is_some_and(|whole| numbers.of(whole) == length)
    });
    compared && counts_up(numbers, incoming, index, &mut HashSet::new())
}

/// Reading an element loads all of it, also if only one field is used, and Cranelift keeps
/// every load. All of them are from memory the program has, so none is there to fail.
fn remove_unused_loads(function: &mut Function) {
    let mut used = HashSet::new();
    let mut work = Vec::new();
    let mut loads = Vec::new();
    for block in function.layout.blocks() {
        for inst in function.layout.block_insts(block) {
            let opcode = function.dfg.insts[inst].opcode();
            if opcode == Opcode::Load {
                loads.push(inst);
            } else if has_effects(opcode) {
                work.push(inst);
            }
        }
    }
    while let Some(inst) = work.pop() {
        for value in function.dfg.inst_values(inst) {
            let value = function.dfg.resolve_aliases(value);
            if let ValueDef::Result(definition, _) = function.dfg.value_def(value) {
                if used.insert(definition) {
                    work.push(definition);
                }
            }
        }
    }
    for load in loads {
        if !used.contains(&load) {
            // What the result was used for isn't used itself, and the verifier still looks.
            let ty = function.dfg.ctrl_typevar(load);
            let builder = function.dfg.replace(load);
            if ty == types::F64 {
                builder.f64const(0.0);
            } else if ty == types::F32 {
                builder.f32const(0.0);
            } else {
                builder.iconst(ty, 0);
            }
        }
    }
}

fn has_effects(opcode: Opcode) -> bool {
    opcode.is_terminator()
        || opcode.is_call()
        || opcode.is_branch()
        || opcode.can_store()
        || opcode.can_trap()
        || opcode.other_side_effects()
}

/// The verifier wants no jumps from blocks that nothing reaches, and Cranelift would only
/// drop them later.
fn remove_unreachable(function: &mut Function) {
    let graph = ControlFlowGraph::with_function(function);
    let dominators = DominatorTree::with_function(function, &graph);
    let unreachable: Vec<Block> = function
        .layout
        .blocks()
        .filter(|block| !dominators.is_reachable(*block))
        .collect();
    for block in unreachable {
        let mut cursor = FuncCursor::new(function).at_top(block);
        while cursor.next_inst().is_some() {
            cursor.remove_inst_and_step_back();
        }
        function.layout.remove_block(block);
    }
}
