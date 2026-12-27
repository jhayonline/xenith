//! Makes saving and restoring registers faster on AArch64, after Cranelift compiled a
//! function. Cranelift moves the stack pointer once for each pair of registers, and each
//! move waits for the one before. In functions that do little but call, that is most of the
//! time. Here the first save makes room for all, and the last restore gives it back:
//!
//! ```text
//! str x25, [sp, #-16]!           str x25, [sp, #-48]!
//! stp x23, x24, [sp, #-16]!      stp x23, x24, [sp, #16]
//! stp x20, x22, [sp, #-16]!      stp x20, x22, [sp, #32]
//! ```
//!
//! There are as many instructions as before, so nothing else in the function moves.

use cranelift_codegen::{Context, control::ControlPlane};
use cranelift_module::{FuncId, Module};
use cranelift_object::ObjectModule;

/// `stp x29, x30, [sp, #-16]!` and `mov x29, sp`, which start a function.
const ENTER: [u32; 2] = [0xa9bf_7bfd, 0x9100_03fd];
/// `ldp x29, x30, [sp], #16`, which comes after the restores.
const LEAVE: u32 = 0xa8c1_7bfd;

/// One way to save registers: a pair or a single one, of integers or of floats.
struct Kind {
    /// The bits that are the same for all registers. The others say which.
    fixed: u32,
    /// Cranelift's save, `[sp, #-16]!`, and restore, `[sp], #16`.
    save: u32,
    restore: u32,
    /// The same without an offset, and those that leave the stack pointer alone.
    first_save: u32,
    last_restore: u32,
    save_at: u32,
    restore_at: u32,
    /// Where the offset is when the stack pointer moves, how many bits it has, and its unit.
    moving: (u32, u32, i32),
    /// Where it is otherwise. The unit is always 8 bytes.
    at: u32,
}

const PAIR: u32 = 0xffff_83e0;
const SINGLE: u32 = 0xffff_ffe0;

const KINDS: [Kind; 4] = [
    Kind {
        fixed: PAIR,
        save: 0xa9bf_03e0,
        restore: 0xa8c1_03e0,
        first_save: 0xa980_03e0,
        last_restore: 0xa8c0_03e0,
        save_at: 0xa900_03e0,
        restore_at: 0xa940_03e0,
        moving: (15, 7, 8),
        at: 15,
    },
    Kind {
        fixed: SINGLE,
        save: 0xf81f_0fe0,
        restore: 0xf841_07e0,
        first_save: 0xf800_0fe0,
        last_restore: 0xf840_07e0,
        save_at: 0xf900_03e0,
        restore_at: 0xf940_03e0,
        moving: (12, 9, 1),
        at: 10,
    },
    Kind {
        fixed: PAIR,
        save: 0x6dbf_03e0,
        restore: 0x6cc1_03e0,
        first_save: 0x6d80_03e0,
        last_restore: 0x6cc0_03e0,
        save_at: 0x6d00_03e0,
        restore_at: 0x6d40_03e0,
        moving: (15, 7, 8),
        at: 15,
    },
    Kind {
        fixed: SINGLE,
        save: 0xfc1f_0fe0,
        restore: 0xfc41_07e0,
        first_save: 0xfc00_0fe0,
        last_restore: 0xfc40_07e0,
        save_at: 0xfd00_03e0,
        restore_at: 0xfd40_03e0,
        moving: (12, 9, 1),
        at: 10,
    },
];

impl Kind {
    fn moving(&self, instruction: u32, registers: u32, offset: i32) -> u32 {
        let (place, bits, unit) = self.moving;
        let offset = (offset / unit) as u32 & ((1 << bits) - 1);
        instruction | registers | offset << place
    }

    fn at(&self, instruction: u32, registers: u32, offset: i32) -> u32 {
        instruction | registers | (offset as u32 / 8) << self.at
    }
}

/// Compiles a function into the object, like `Module::define_function`.
pub fn define(m: &mut ObjectModule, id: FuncId, context: &mut Context) -> Result<(), String> {
    let compiled = context
        .compile(m.isa(), &mut ControlPlane::default())
        .map_err(|error| format!("{:?}", error.inner))?;
    let alignment = u64::from(compiled.buffer.alignment);
    let mut code = compiled.code_buffer().to_vec();
    let relocations = compiled.buffer.relocs().to_vec();
    if m.isa().name() == "aarch64" {
        join_steps(&mut code);
    }
    m.define_function_bytes(id, &context.func, alignment, &code, &relocations)
        .map_err(|error| error.to_string())
}

/// Leaves the code as it is unless all saves and restores are where they should be.
fn join_steps(code: &mut [u8]) {
    let mut words: Vec<u32> = code
        .chunks_exact(4)
        .map(|word| u32::from_le_bytes(word.try_into().expect("four bytes")))
        .collect();
    if !words.starts_with(&ENTER) {
        return;
    }
    let saves: Vec<(&Kind, u32)> = words[ENTER.len()..]
        .iter()
        .map_while(|word| {
            let kind = KINDS.iter().find(|kind| word & kind.fixed == kind.save)?;
            Some((kind, word & !kind.fixed))
        })
        .collect();
    if saves.len() < 2 {
        return;
    }
    let restores: Vec<u32> = saves
        .iter()
        .rev()
        .map(|(kind, registers)| kind.restore | registers)
        .chain([LEAVE])
        .collect();
    let exits: Vec<usize> = (0..words.len())
        .filter(|start| words[*start..].starts_with(&restores))
        .collect();
    if exits.len() != words.iter().filter(|word| **word == LEAVE).count() {
        return;
    }

    let size = saves.len() as i32 * 16;
    for (position, (kind, registers)) in saves.iter().enumerate() {
        let offset = position as i32 * 16;
        let (save, restore) = if position == 0 {
            (
                kind.moving(kind.first_save, *registers, -size),
                kind.moving(kind.last_restore, *registers, size),
            )
        } else {
            (
                kind.at(kind.save_at, *registers, offset),
                kind.at(kind.restore_at, *registers, offset),
            )
        };
        words[ENTER.len() + position] = save;
        for exit in &exits {
            words[exit + saves.len() - 1 - position] = restore;
        }
    }
    for (bytes, word) in code.chunks_exact_mut(4).zip(words) {
        bytes.copy_from_slice(&word.to_le_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::join_steps;

    fn joined(words: &[u32]) -> Vec<u32> {
        let mut code: Vec<u8> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
        join_steps(&mut code);
        code.chunks_exact(4)
            .map(|word| u32::from_le_bytes(word.try_into().unwrap()))
            .collect()
    }

    // The numbers are what an assembler makes of the instructions.

    #[test]
    fn moves_the_stack_pointer_once_for_all_kinds_of_registers() {
        // x25, then x23 and x24, then d10, then d8 and d9.
        let steps = [
            0xa9bf_7bfd, 0x9100_03fd, 0xf81f_0ff9, 0xa9bf_63f7, 0xfc1f_0fea, 0x6dbf_27e8,
            0xd503_201f, 0x6cc1_27e8, 0xfc41_07ea, 0xa8c1_63f7, 0xf841_07f9, 0xa8c1_7bfd,
            0xd65f_03c0,
        ];
        let once = [
            0xa9bf_7bfd, 0x9100_03fd, 0xf81c_0ff9, 0xa901_63f7, 0xfd00_13ea, 0x6d03_27e8,
            0xd503_201f, 0x6d43_27e8, 0xfd40_13ea, 0xa941_63f7, 0xf844_07f9, 0xa8c1_7bfd,
            0xd65f_03c0,
        ];
        assert_eq!(joined(&steps), once);
    }

    #[test]
    fn moves_it_once_when_a_pair_comes_first() {
        // x23 and x24, then d8 and d9.
        let steps = [
            0xa9bf_7bfd, 0x9100_03fd, 0xa9bf_63f7, 0x6dbf_27e8, 0xd503_201f, 0x6cc1_27e8,
            0xa8c1_63f7, 0xa8c1_7bfd, 0xd65f_03c0,
        ];
        let once = [
            0xa9bf_7bfd, 0x9100_03fd, 0xa9be_63f7, 0x6d01_27e8, 0xd503_201f, 0x6d41_27e8,
            0xa8c2_63f7, 0xa8c1_7bfd, 0xd65f_03c0,
        ];
        assert_eq!(joined(&steps), once);
    }

    #[test]
    fn leaves_code_alone_that_it_does_not_know() {
        // The last restore is missing, so this can't be right.
        let odd = [
            0xa9bf_7bfd, 0x9100_03fd, 0xf81f_0ff9, 0xa9bf_63f7, 0xfc1f_0fea, 0x6dbf_27e8,
            0xd503_201f, 0x6cc1_27e8, 0xfc41_07ea, 0xa8c1_63f7, 0xa8c1_7bfd, 0xd65f_03c0,
        ];
        assert_eq!(joined(&odd), odd);
    }
}
