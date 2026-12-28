//! Reads the x86-64 instructions that this backend writes, for `follow`. Written from the processor manuals, not from `x64`, so that a
//! mistake there is not repeated here.

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Rm {
    Reg(u8),
    /// Base, index, distance. A place relative to the next instruction has `RIP` as its base.
    Mem(u8, u8, i32),
}
pub const RIP: u8 = 32;
pub const NO_REG: u8 = 33;

#[derive(Clone, Copy, Debug)]
pub struct Ins {
    pub len: u32,
    /// The opcode, with 0x100 for the second map, 0x200 and 0x300 for those behind 0f 38 and 0f 3a.
    pub op: u16,
    /// 0, 0x66, 0xf2 or 0xf3: the one that belongs to the opcode of a vector instruction.
    pub prefix: u8,
    pub fs: bool,
    /// Encoded with VEX: then `first` is the register that has a place of its own there, or `NO_REG`, and `long` says 32 bytes.
    pub vex: bool,
    pub first: u8,
    pub long: bool,
    /// Bytes of a whole number.
    pub size: u8,
    pub reg: u8,
    pub rm: Rm,
    pub imm: i64,
    /// Where the four bytes of a distance or of a call are, counted from the start, 0 if there are none.
    pub field: u32,
}

pub fn decode(code: &[u8]) -> Option<Ins> {
    let mut at = 0;
    let byte = |at: usize| code.get(at).copied();
    let four = |at: usize| Some(i32::from_le_bytes(code.get(at..at + 4)?.try_into().unwrap()));
    let (mut p66, mut rep, mut fs, mut rex) = (false, 0, false, 0);
    loop {
        match byte(at)? {
            0x66 => p66 = true,
            r @ (0xf2 | 0xf3) => rep = r,
            0x64 => fs = true,
            0xf0 => {}
            _ => break,
        }
        at += 1;
    }
    if byte(at)? & 0xf0 == 0x40 {
        rex = byte(at)?;
        at += 1;
    }
    let mut op = byte(at)? as u16;
    at += 1;
    let (vex, mut first, mut long) = (matches!(op, 0xc4 | 0xc5), NO_REG, false);
    if vex {
        if p66 || rep != 0 || rex != 0 {
            return None;
        }
        let one = byte(at)?;
        at += 1;
        // Registers are written the other way round.
        let (map, last) = if op == 0xc5 {
            rex = (!one >> 7 & 1) << 2;
            (1, one)
        } else {
            let two = byte(at)?;
            at += 1;
            rex = (!one >> 7 & 1) << 2 | (!one >> 6 & 1) << 1 | !one >> 5 & 1 | (two >> 7) << 3;
            (one & 31, two)
        };
        if !matches!(map, 1..=3) {
            return None;
        }
        (first, long) = (!last >> 3 & 15, last & 4 != 0);
        match last & 3 {
            0 => {}
            1 => p66 = true,
            2 => rep = 0xf3,
            _ => rep = 0xf2,
        }
        op = (map as u16) << 8 | byte(at)? as u16;
        at += 1;
        let packed = last & 3 < 2;
        // The manual has NDS or NDD in the names of the others.
        let alone = match op {
            0x110 | 0x111 | 0x128 | 0x129 | 0x12c..=0x12f | 0x150 | 0x15b | 0x16e | 0x16f | 0x170 | 0x177 | 0x17e | 0x17f | 0x1d7 | 0x1e6 => true,
            0x151 | 0x15a => packed,
            0x217 | 0x219 | 0x21c..=0x21e | 0x220..=0x225 | 0x230..=0x235 | 0x258 | 0x259 | 0x278 | 0x279 | 0x2db => true,
            0x300 | 0x308 | 0x309 | 0x339 | 0x3df => true,
            _ => false,
        };
        if alone {
            if first != 0 {
                return None;
            }
            first = NO_REG;
        }
    } else if op == 0x0f {
        op = 0x100 | byte(at)? as u16;
        at += 1;
        if let 0x138 | 0x13a = op {
            op = (if op == 0x138 { 0x200 } else { 0x300 }) | byte(at)? as u16;
            at += 1;
        }
    }
    let low = (op & 0xff) as u8;
    let wide = if rex & 8 != 0 { 8 } else if p66 { 2 } else { 4 };
    let bytes = match op {
        0..0x40 | 0x80 | 0x84..=0x8b | 0xa8 | 0xa9 | 0xc0 | 0xc1 | 0xc6 | 0xc7 | 0xd0..=0xd3 | 0xf6 | 0xf7 | 0x1b0 | 0x1b1 | 0x1c0 | 0x1c1 if op & 1 == 0 => 1,
        0x190..0x1a0 => 1,
        _ => wide,
    };
    let mut i = Ins { len: 0, op, prefix: if rep != 0 { rep } else if p66 { 0x66 } else { 0 }, fs, vex, first, long, size: bytes, reg: low & 7 | (rex & 1) << 3, rm: Rm::Reg(low & 7 | (rex & 1) << 3), imm: 0, field: 0 };
    let has_rm = match op {
        0..0x40 => op & 7 < 4,
        0x63 | 0x69 | 0x6b | 0x80 | 0x81 | 0x83..=0x8b | 0x8d | 0xc0 | 0xc1 | 0xc6 | 0xc7 | 0xd0..=0xd3 | 0xf6 | 0xf7 | 0xff => true,
        0x50..0x60 | 0x70..0x80 | 0x90 | 0x99 | 0xa8 | 0xa9 | 0xb8..0xc0 | 0xc3 | 0xcc | 0xe8 | 0xe9 | 0xeb => false,
        0x10b | 0x177 | 0x180..0x190 | 0x1c8..0x1d0 => false,
        0x110..=0x117 | 0x11f | 0x128..=0x12f | 0x140..0x180 | 0x190..0x1a0 | 0x1a3..=0x1a5 | 0x1ab..=0x1af | 0x1b0..=0x1c2 | 0x1c6 | 0x1c7 | 0x1d0..0x400 => true,
        _ => return None,
    };
    if has_rm {
        let m = byte(at)?;
        at += 1;
        i.reg = m >> 3 & 7 | (rex & 4) << 1;
        let (mode, low) = (m >> 6, m & 7);
        if mode == 3 {
            i.rm = Rm::Reg(low | (rex & 1) << 3);
        } else {
            let (mut base, mut index) = (low | (rex & 1) << 3, NO_REG);
            let mut far = [0, 1, 4][mode as usize];
            if low == 4 {
                let s = byte(at)?;
                at += 1;
                index = s >> 3 & 7 | (rex & 2) << 2;
                if index == 4 {
                    index = NO_REG;
                }
                base = s & 7 | (rex & 1) << 3;
                if s & 7 == 5 && mode == 0 {
                    (base, far) = (NO_REG, 4);
                }
            } else if low == 5 && mode == 0 {
                (base, far) = (RIP, 4);
            }
            let d = match far {
                0 => 0,
                1 => byte(at)? as i8 as i32,
                _ => {
                    i.field = at as u32;
                    four(at)?
                }
            };
            at += far;
            i.rm = Rm::Mem(base, index, d);
        }
    }
    let digit = i.reg & 7;
    let imm = match op {
        0..0x40 if op & 7 == 4 => 1,
        0..0x40 if op & 7 == 5 => bytes.min(4),
        0x6b | 0x80 | 0x83 | 0xc0 | 0xc1 | 0xc6 | 0xa8 | 0xeb | 0x70..0x80 => 1,
        0x69 | 0x81 | 0xc7 | 0xa9 => bytes.min(4),
        0xb8..0xc0 => if bytes == 8 { 8 } else { 4 },
        0xf6 if digit < 2 => 1,
        0xf7 if digit < 2 => bytes.min(4),
        0xe8 | 0xe9 | 0x180..0x190 => 4,
        0x170..=0x173 | 0x1a4 | 0x1ac | 0x1ba | 0x1c2 | 0x1c6 | 0x300..0x400 => 1,
        _ => 0,
    };
    if matches!(op, 0xe8 | 0xe9 | 0x180..0x190) {
        i.field = at as u32;
    }
    i.imm = match imm {
        0 => 0,
        1 => byte(at)? as i8 as i64,
        2 => i16::from_le_bytes(code.get(at..at + 2)?.try_into().unwrap()) as i64,
        4 => four(at)? as i64,
        _ => i64::from_le_bytes(code.get(at..at + 8)?.try_into().unwrap()),
    };
    if matches!(op, 0xb8..0xc0) && bytes != 8 {
        i.imm = i.imm as u32 as i64;
    }
    i.len = at as u32 + imm as u32;
    (i.len as usize <= code.len()).then_some(i)
}
