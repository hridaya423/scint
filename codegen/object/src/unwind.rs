use crate::*;

/// Where an exception from a call goes: an offset in the function.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Pad {
    /// Out of this function.
    None,
    /// Runs drops, then goes on.
    Cleanup(u32),
    /// Stops the exception: `catch_unwind`, or the abort of a function that must not unwind.
    Handler(u32),
}

#[derive(Clone, Copy, Debug)]
pub struct Call {
    pub start: u32,
    pub end: u32,
    pub pad: Pad,
}

/// A change of the rules by which the caller's registers are found, valid from an offset on. Registers have DWARF's numbers.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Change {
    /// The caller's stack pointer is this far above the current base register.
    Size(u32),
    Base(u8),
    BaseAndSize(u8, u32),
    /// A register was saved this many bytes below the caller's stack pointer.
    Saved(u8, u32),
    /// Before an epilogue in the middle of a function, and after it.
    Remember,
    Restore,
}

#[derive(Default)]
pub struct Tables {
    pub frames: Vec<u8>,
    pub rels: Vec<Rel>,
    pub scratch: Vec<u8>,
    pub table_name: Option<u32>,
    /// Common entry of functions without and with an exception table.
    common: [Option<u32>; 2],
}

impl Tables {
    fn entry(&mut self) -> usize {
        self.frames.extend_from_slice(&[0; 4]);
        self.frames.len()
    }
    fn close(&mut self, start: usize) {
        // Zeros are "do nothing".
        self.frames.resize(self.frames.len().next_multiple_of(8), 0);
        let n = (self.frames.len() - start) as u32;
        self.frames[start - 4..start].copy_from_slice(&n.to_le_bytes());
    }
    fn address(&mut self, sym: Sym) {
        self.rels.push(Rel { at: self.frames.len() as u32, kind: Kind::Pc32, sym, add: 0 });
        self.frames.extend_from_slice(&[0; 4]);
    }

    pub fn function(&mut self, start: Sym, f: &Function, table: Option<Sym>, personality: Option<Sym>) {
        let which = table.is_some() as usize;
        let common = self.common[which].unwrap_or_else(|| {
            let e = self.entry();
            // Return address in 16; code in bytes, data in steps of -8. At the start the caller's rsp is rsp + 8.
            let head: &[u8] = if which == 1 { b"\0\0\0\0\x01zPLR\0\x01\x78\x10\x07\x9b" } else { b"\0\0\0\0\x01zR\0\x01\x78\x10\x01\x1b" };
            self.frames.extend_from_slice(head);
            if which == 1 {
                self.address(personality.unwrap());
                self.frames.extend_from_slice(&[0x1b, 0x1b]);
            }
            self.frames.extend_from_slice(&[0x0c, 7, 8, 0x90, 1]);
            self.close(e);
            self.common[which] = Some(e as u32 - 4);
            e as u32 - 4
        });
        let e = self.entry();
        self.frames.extend_from_slice(&(e as u32 - common).to_le_bytes());
        self.address(start);
        self.frames.extend_from_slice(&(f.code.len() as u32).to_le_bytes());
        match table {
            Some(t) => {
                self.frames.push(4);
                self.address(t);
            }
            None => self.frames.push(0),
        }
        let mut at = 0;
        let o = &mut self.frames;
        for &(to, c) in f.frame {
            match to - at {
                0 => {}
                d @ 1..64 => o.push(0x40 | d as u8),
                d @ 64..256 => o.extend_from_slice(&[2, d as u8]),
                d @ 256..65536 => {
                    o.push(3);
                    o.extend_from_slice(&(d as u16).to_le_bytes());
                }
                d => {
                    o.push(4);
                    o.extend_from_slice(&d.to_le_bytes());
                }
            }
            at = to;
            match c {
                Change::Size(n) => {
                    o.push(0x0e);
                    uleb(o, n as u64);
                }
                Change::Base(r) => o.extend_from_slice(&[0x0d, r]),
                Change::BaseAndSize(r, n) => {
                    o.extend_from_slice(&[0x0c, r]);
                    uleb(o, n as u64);
                }
                Change::Saved(r, n) => {
                    o.push(0x80 | r);
                    uleb(o, n as u64 / 8);
                }
                Change::Remember => o.push(0x0a),
                Change::Restore => o.push(0x0b),
            }
        }
        self.close(e);
    }
}

/// The table that `rust_eh_personality` reads. An address without an entry stops the program, so all calls are in it.
pub fn exceptions(calls: &[Call], o: &mut Vec<u8>) {
    o.clear();
    let mut handler = false;
    let mut k = 0;
    while k < calls.len() {
        // Neighbours with the same way out share an entry. What lies between them cannot throw.
        let (c, mut end) = (calls[k], calls[k].end);
        k += 1;
        while k < calls.len() && calls[k].pad == c.pad {
            end = calls[k].end;
            k += 1;
        }
        let (pad, action) = match c.pad {
            Pad::None => (0, 0),
            Pad::Cleanup(p) => (p, 0),
            Pad::Handler(p) => (p, 1),
        };
        handler |= action == 1;
        for v in [c.start, end - c.start, pad, action] {
            uleb(o, v as u64);
        }
    }
    let sites = o.len();
    if !handler {
        let mut header = [0u8; 16];
        header[0] = 0xff;
        header[1] = 0xff;
        header[2] = 1;
        let mut n = sites as u64;
        let mut hlen = 3;
        while n >= 128 {
            header[hlen] = n as u8 | 128;
            n >>= 7;
            hlen += 1;
        }
        header[hlen] = n as u8;
        hlen += 1;
        o.resize(sites + hlen, 0);
        o.copy_within(0..sites, hlen);
        o[..hlen].copy_from_slice(&header[..hlen]);
        return;
    }
    // One action (type 1, no other) and one type: null, which stands for everything. The types end on a multiple of 4 and their
    // distance stands in front, so the padding is found by trying.
    let mut size = [0u8; 10];
    let mut n = sites as u64;
    let mut size_len = 0;
    loop {
        let b = (n & 0x7f) as u8;
        n >>= 7;
        if n == 0 {
            size[size_len] = b;
            size_len += 1;
            break;
        }
        size[size_len] = b | 0x80;
        size_len += 1;
    }
    let body = 1 + size_len + sites + 2;
    let mut pad = 0usize;
    let mut distance = [0u8; 10];
    let distance_len;
    loop {
        let mut d = body + pad + 4;
        let mut len = 0;
        loop {
            let b = (d & 0x7f) as u8;
            d >>= 7;
            if d == 0 {
                distance[len] = b;
                len += 1;
                break;
            }
            distance[len] = b | 0x80;
            len += 1;
        }
        if (2 + len + body + pad) % 4 == 0 {
            distance_len = len;
            break;
        }
        pad += 1;
    }
    let header_len = 2 + distance_len + 1 + size_len;
    let tail_len = 2 + pad + 4;
    o.resize(sites + header_len + tail_len, 0);
    o.copy_within(0..sites, header_len);
    let mut at = 0;
    o[at] = 0xff;
    at += 1;
    o[at] = 0x9b;
    at += 1;
    o[at..at + distance_len].copy_from_slice(&distance[..distance_len]);
    at += distance_len;
    o[at] = 1;
    at += 1;
    o[at..at + size_len].copy_from_slice(&size[..size_len]);
    at += size_len;
    debug_assert_eq!(at, header_len);
    let tail = header_len + sites;
    o[tail] = 1;
    o[tail + 1] = 0;
}
