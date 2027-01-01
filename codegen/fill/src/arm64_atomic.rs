//! ARMv8 pair exclusives for naturally aligned 128-bit atomics.
use crate::bx::Bx;
use crate::cx::Raw;
use crate::value::{T, Val};
use form::Change;
use machine::arm64::{Asm, Cond};

#[derive(Clone, Copy)]
pub(crate) enum Pair {
    Load,
    Compare(Val, Val),
    Update(Change, Val),
}

impl Bx<'_, '_> {
    pub(crate) fn atomic_pair(&mut self, address: Val, op: Pair) -> Val {
        // Pass individual words so the ABI uses x1..x4 after the pointer in x0.
        // The successful store-exclusive validates *both* halves, even on reads
        // and failed comparisons. Keep the entire retry loop free of spills.
        let mut a = Asm::default();
        a.word(0xa9bf7bfd);
        a.word(0x910003fd);
        let retry = a.label();
        a.place(retry);
        a.word(0xc87f9805); // ldaxp x5, x6, [x0]
        match op {
            Pair::Load => {
                a.mov(7, 5, true);
                a.mov(8, 6, true);
            }
            Pair::Compare(..) => {
                a.cmp_reg(5, 1, true);
                a.word(0xfa4200c0); // ccmp x6, x2, #0, eq
                a.csel(7, 3, 5, Cond::Eq, true);
                a.csel(8, 4, 6, Cond::Eq, true);
            }
            Pair::Update(change, _) => match change {
                Change::Xchg => {
                    a.mov(7, 1, true);
                    a.mov(8, 2, true);
                }
                Change::Add => {
                    a.adds_reg(7, 5, 1, true);
                    a.word(0x9a0200c8); // adc x8, x6, x2
                }
                Change::Sub => {
                    a.subs_reg(7, 5, 1, true);
                    a.word(0xda0200c8); // sbc x8, x6, x2
                }
                Change::And | Change::Nand => {
                    a.and_reg(7, 5, 1, true);
                    a.and_reg(8, 6, 2, true);
                    if change == Change::Nand {
                        a.word(0xaa2703e7); // mvn x7, x7
                        a.word(0xaa2803e8); // mvn x8, x8
                    }
                }
                Change::Or => {
                    a.orr_reg(7, 5, 1, true);
                    a.orr_reg(8, 6, 2, true);
                }
                Change::Xor => {
                    a.eor_reg(7, 5, 1, true);
                    a.eor_reg(8, 6, 2, true);
                }
                Change::Max | Change::Min | Change::UMax | Change::UMin => {
                    a.cmp_reg(5, 1, true);
                    a.word(0xfa0200df); // sbcs xzr, x6, x2
                    let keep = match change {
                        Change::Max => Cond::Ge,
                        Change::Min => Cond::Lt,
                        Change::UMax => Cond::Hs,
                        _ => Cond::Lo,
                    };
                    a.csel(7, 5, 1, keep, true);
                    a.csel(8, 6, 2, keep, true);
                }
            },
        }
        a.word(0xc829a007); // stlxp w9, x7, x8, [x0]
        a.cbnz(9, retry, false);
        a.mov(0, 5, true);
        a.mov(1, 6, true);
        a.word(0xa8c17bfd);
        a.word(0xd65f03c0);
        a.resolve();
        let name = self.raw_name(Raw { sym: 0, code: a.code, frame: Vec::new() });
        let ty = T::Int(128);
        match op {
            Pair::Load => self.runtime(&name, &[address], ty),
            Pair::Compare(old, new) => {
                let (lo, hi) = self.halves(old);
                let (x, y) = self.halves(new);
                self.runtime(&name, &[address, lo, hi, x, y], ty)
            }
            Pair::Update(_, value) => {
                let (lo, hi) = self.halves(value);
                self.runtime(&name, &[address, lo, hi], ty)
            }
        }
    }
}
