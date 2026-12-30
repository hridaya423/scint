//! The linker's copy holds line programs, relocations and one skeleton per unit.
//! The paired DWO contains only indices and offsets local to that unit.
use super::*;
use std::sync::OnceLock;

/// A debugger-visible path after remapping and the separate ELF object to write.
pub struct Split {
    pub name: String,
    pub data: OnceLock<Vec<u8>>,
}

#[derive(Default)]
struct Lists {
    offsets: Vec<u32>,
    bytes: Vec<u8>,
}

impl Lists {
    fn start(&mut self) -> u64 {
        let index = self.offsets.len();
        self.offsets.push(self.bytes.len() as u32);
        index as u64
    }

    fn encode(&self) -> Vec<u8> {
        let mut out = vec![0, 0, 0, 0, 5, 0, 8, 0];
        let count = self.offsets.len() as u32;
        out.extend_from_slice(&count.to_le_bytes());
        for at in &self.offsets {
            out.extend_from_slice(&(4 * count + at).to_le_bytes());
        }
        out.extend_from_slice(&self.bytes);
        close(&mut out, 0);
        out
    }
}

pub(super) struct State {
    output: Arc<Split>,
    v5: bool,
    addresses: Vec<Rel>,
    base: Option<(Sym, u32)>,
    offsets: Vec<u8>,
    ranges: Lists,
    locations: Lists,
}

impl State {
    pub(super) fn new(output: Arc<Split>, head: [u32; 3], version: u8) -> Self {
        let v5 = version >= 5;
        let mut state = Self {
            output, v5, addresses: Vec::new(), base: None,
            offsets: if v5 { vec![0, 0, 0, 0, 5, 0, 0, 0] } else { vec![] },
            ranges: Lists::default(), locations: Lists::default(),
        };
        for at in head {
            state.string(at);
        }
        state
    }

    pub(super) fn string(&mut self, at: u32) -> u32 {
        let i = self.offsets.len() / 4 - if self.v5 { 2 } else { 0 };
        self.offsets.extend_from_slice(&at.to_le_bytes());
        i as u32
    }

    pub(super) fn address(&mut self, sym: Sym, add: u32, kind: Kind) -> u64 {
        let n = self.addresses.len() as u32;
        // A function and its discontiguous lexical scopes share one base index.
        if add == 0 && kind == Kind::Abs64 {
            if let Some((s, index)) = self.base && s == sym {
                return index as u64;
            }
            self.base = Some((sym, n));
        }
        self.addresses.push(Rel { at: n * 8, kind, sym, add: i64::from(add) });
        n as u64
    }

    pub(super) fn global(&mut self, out: &mut Vec<u8>, sym: Sym, tls: bool) {
        let n = self.address(sym, 0, if tls { Kind::DtpOff64 } else { Kind::Abs64 });
        let size = out.len();
        // A TLS location indexes an offset, other globals index addresses.
        let op = if self.v5 { 0xa1 } else { 0xfb };
        out.extend_from_slice(&[0, op + tls as u8]);
        uleb(out, n);
        if tls {
            out.push(0xe0);
        }
        out[size] = (out.len() - size - 1) as u8;
    }

    pub(super) fn ranges(&mut self, sym: Sym, ranges: &[(u32, u32)]) -> u64 {
        let i = self.ranges.start();
        let address = self.address(sym, 0, Kind::Abs64);
        let out = &mut self.ranges.bytes;
        out.push(1); // DW_RLE_base_addressx
        uleb(out, address);
        for &(a, b) in ranges {
            out.push(4);
            uleb(out, a as u64);
            uleb(out, b as u64);
        }
        out.push(0);
        i
    }

    pub(super) fn location(&mut self, info: &mut Vec<u8>, sym: Sym, a: u32, b: u32, place: &[u8]) {
        let address = self.address(sym, a, Kind::Abs64);
        if self.v5 {
            uleb(info, self.locations.start());
        } else {
            info.extend_from_slice(&(self.locations.bytes.len() as u32).to_le_bytes());
        }
        let out = &mut self.locations.bytes;
        out.push(3); // DW_LLE_startx_length
        uleb(out, address);
        if self.v5 {
            uleb(out, (b - a) as u64);
            uleb(out, place.len() as u64);
        } else {
            out.extend_from_slice(&(b - a).to_le_bytes());
            out.extend_from_slice(&u16::try_from(place.len()).unwrap().to_le_bytes());
        }
        out.extend_from_slice(place);
        out.push(0);
    }

    pub(super) fn header(&self) -> Vec<u8> {
        // Producer, language, source name and DWO name. DWARF 4 puts the signature
        // in the root DIE, DWARF 5 puts it in the split compile unit header.
        if self.v5 {
            let mut out = vec![0, 0, 0, 0, 5, 0, 5, 8, 0, 0, 0, 0];
            out.extend_from_slice(&[0; 8]);
            out.extend_from_slice(&[1, 0, 0x1c, 0, 1, 3]);
            out
        } else {
            let mut out = vec![0, 0, 0, 0, 4, 0, 0, 0, 0, 0, 8, 1, 0, 0x1c, 0, 1, 3];
            out.extend_from_slice(&[0; 8]);
            out
        }
    }

    fn abbreviations(&self, common: &[u8], scoped: &[u8]) -> Vec<u8> {
        let string = if self.v5 { 0x1a } else { 0x1f02 };
        let mut out = vec![1, 0x11, 1, 0x25];
        uleb(&mut out, string);
        out.extend_from_slice(&[0x13, 5, 3]);
        uleb(&mut out, string);
        uleb(&mut out, if self.v5 { 0x76 } else { 0x2130 });
        uleb(&mut out, string);
        if !self.v5 {
            out.extend_from_slice(&[0xb1, 0x42, 7]);
        }
        out.extend_from_slice(&[0, 0]);
        // All codes, tags, attributes and forms in the shared table fit in one byte.
        for mut table in [common, scoped] {
            while table[0] != 0 {
                let unit = table[0] == 1;
                if !unit {
                    out.extend_from_slice(&table[..3]);
                }
                table = &table[3..];
                while table[0] != 0 {
                    if !unit {
                        out.push(table[0]);
                        let form = match (table[0], table[1]) {
                            (_, 0x0e) => string,
                            (0x11, 1) => if self.v5 { 0x1b } else { 0x1f01 },
                            (0x55, 0x17) if self.v5 => 0x23,
                            (2, 0x17) if self.v5 => 0x22,
                            (_, form) => form as u64,
                        };
                        uleb(&mut out, form);
                    }
                    table = &table[2..];
                }
                if !unit {
                    out.extend_from_slice(&[0, 0]);
                }
                table = &table[2..];
            }
        }
        out.push(0);
        out
    }

    pub(super) fn finish<S: Sink>(mut self, sink: &mut S, info: &mut [u8], own: &[u8], strings: &[u8], directory: &str, common: &[u8], scoped: &[u8], lines: Sym, ranges: Sym) -> Sym {
        let mut hash = std::hash::DefaultHasher::new();
        for data in [strings, &*info, own, &self.locations.bytes, &self.ranges.bytes] {
            hash.write_usize(data.len());
            hash.write(data);
        }
        let id = hash.finish().max(1).to_le_bytes();
        let at = if self.v5 { 12 } else { 17 };
        info[at..at + 8].copy_from_slice(&id);
        let abbrev = self.abbreviations(common, scoped);
        if self.v5 {
            close(&mut self.offsets, 0);
        }
        #[cfg(not(target_os = "windows"))]
        {
            let mut object = Object::new(None);
            let mut put = |name, parts: &[&[u8]]| {
                let n = object.name(&[".rela", name]);
                object.section_of(n, PROGBITS, 0x80000000, 1, parts, std::iter::empty());
            };
            put(".debug_str.dwo", &[strings]);
            put(".debug_str_offsets.dwo", &[&self.offsets]);
            put(".debug_info.dwo", &[info, own, &[0]]);
            put(".debug_abbrev.dwo", &[&abbrev]);
            if !self.ranges.bytes.is_empty() {
                put(".debug_rnglists.dwo", &[&self.ranges.encode()]);
            }
            if !self.locations.bytes.is_empty() {
                if self.v5 {
                    put(".debug_loclists.dwo", &[&self.locations.encode()]);
                } else {
                    put(".debug_loc.dwo", &[&self.locations.bytes]);
                }
            }
            assert!(self.output.data.set(object.finish(&[], &[])).is_ok());
        }

        let mut addresses = if self.v5 { vec![0, 0, 0, 0, 5, 0, 8, 0] } else { vec![] };
        let base = addresses.len();
        addresses.resize(base + self.addresses.len() * 8, 0);
        if self.v5 {
            close(&mut addresses, 0);
        }
        let addr = sink.parts(".debug_addr", &[&addresses], shifted(&self.addresses, base as u32));
        let specs: &[u8] = if self.v5 {
            &[1, 0x4a, 0, 0x10, 0x17, 0x1b, 8, 0x76, 8, 0x11, 1, 0x55, 0x17, 0x73, 0x17, 0, 0, 0]
        } else {
            &[1, 0x11, 0, 0x10, 0x17, 0x1b, 8, 0xb0, 0x42, 8, 0xb1, 0x42, 7, 0xb2, 0x42, 0x17, 0x11, 1, 0x55, 0x17, 0xb3, 0x42, 0x17, 0, 0, 0]
        };
        let abbrev = sink.section(".debug_abbrev", specs, &[]);
        let mut unit = vec![0; 4];
        let mut rels = Vec::new();
        let mut word = |out: &mut Vec<u8>, sym, add| {
            rels.push(Rel { at: out.len() as u32, kind: Kind::Abs32, sym, add });
            out.extend_from_slice(&[0; 4]);
        };
        if self.v5 {
            unit.extend_from_slice(&[5, 0, 4, 8]);
            word(&mut unit, abbrev, 0);
            unit.extend_from_slice(&id);
        } else {
            unit.extend_from_slice(&[4, 0]);
            word(&mut unit, abbrev, 0);
            unit.push(8);
        }
        unit.push(1);
        word(&mut unit, lines, 0);
        for name in [directory, &self.output.name] {
            unit.extend_from_slice(name.as_bytes());
            unit.push(0);
        }
        if !self.v5 {
            unit.extend_from_slice(&id);
            word(&mut unit, ranges, 0);
        }
        unit.extend_from_slice(&[0; 8]);
        word(&mut unit, ranges, if self.v5 { 12 } else { 0 });
        word(&mut unit, addr, base as i64);
        close(&mut unit, 0);
        sink.section(".debug_info", &unit, &rels)
    }
}
