#![cfg(all(target_os = "linux", target_arch = "x86_64"))]
use object::{Block, Function, Kind, Line, Object, Place, Reach, Rel, Routine, Type, TypeKind, Within};
use std::sync::Arc;

fn word(data: &[u8], at: usize) -> usize {
    u32::from_le_bytes(data[at..at + 4].try_into().unwrap()) as usize
}

fn header<'a>(elf: &'a [u8], name: &str) -> &'a [u8] {
    let headers = &elf[word(elf, 40)..];
    let data = |h: &[u8]| &elf[word(h, 24)..][..word(h, 32)];
    let strings = data(&headers[(word(elf, 60) >> 16) * 64..]);
    headers.chunks_exact(64).find(|h| {
        let s = &strings[word(h, 0)..];
        s.starts_with(name.as_bytes()) && s[name.len()] == 0
    }).unwrap()
}

fn section<'a>(elf: &'a [u8], name: &str) -> &'a [u8] {
    let h = header(elf, name);
    &elf[word(h, 24)..][..word(h, 32)]
}

#[test]
fn file_indices_follow_first_use() {
    let mut o = Object::new(Some((5, ["scint", "a.rs", "/src"])));
    for _ in 0..3 {
        for (n, path) in ["a.rs", "b.rs", "/src", "", "c.rs"].iter().enumerate() {
            assert_eq!(o.file(path), n as u32);
        }
    }
}

#[test]
fn relocation_sections_use_the_final_symbol_table() {
    let mut o = Object::new(None);
    let global = o.symbol("export", Reach::Global);
    let local = o.symbol("private", Reach::Local);
    let first = Rel { at: 0, sym: local, kind: Kind::Abs64, add: 0 };
    let second = Rel { at: 8, sym: global, ..first };
    o.data(global, "export", Place::Writable, 8, &[0; 8], &[first]);
    o.data(local, "private", Place::Writable, 8, &[0; 16], &[first, second]);
    let late = o.symbol("late", Reach::Local);
    o.data(late, "late", Place::Zero, 8, &[0; 8], &[]);
    let elf = o.finish(&[], &[]);
    for name in [".rela.data.export", ".rela.data.private"] {
        let link = word(header(&elf, name), 40);
        assert_eq!(&elf[word(&elf, 40) + link * 64..][..64], header(&elf, ".symtab"));
        assert_eq!(word(section(&elf, name), 12), 1);
    }
    assert_eq!(word(section(&elf, ".rela.data.private"), 36), 3);
}

#[test]
fn dwarf_section_offsets() {
    for version in [4, 5] {
        let mut o = Object::new(Some((version, ["scint", "main.rs", "/src"])));
        let file = o.file("child.rs");
        let r = Arc::new(Routine {
            name: "_example", short: "long_debug_name".into(), file: "child.rs".into(),
            line: 1, within: Within::Unit, result: Some(0), params: vec![], main: false, external: true,
        });
        let routine = Some(o.routine(&r));
        let sym = o.function_symbol(Reach::Global);
        let lines = [
            Line { at: 0, file, line: 1, column: 0 },
            Line { at: 6, file, line: 2, column: 3 },
            Line { at: 150, file, line: 300, column: 129 },
        ];
        let block = Block { ranges: (0, 2), ..Block::default() };
        o.function(&Function {
            sym, name: r.name, routine, code: &[0x90; 180], align: 16, rels: &[], calls: &[], frame: &[],
            lines: &lines, blocks: &[block], variables: &[], pieces: &[(6, 12), (150, 160)], places: &[],
        });
        let ty = Type { name: "u8".into(), within: Within::Unit, kind: TypeKind::Base { encoding: 7, size: 1 } };
        let elf = o.finish(&[(0, Arc::new(ty))], &[]);
        let line = section(&elf, ".debug_line");
        let header = if version == 4 { 10 } else { 12 };
        let start = header + word(line, header - 4);
        assert_eq!(word(section(&elf, ".rela.debug_line"), 0), start + 3);
        assert_eq!(&line[start..start + 3], &[0, 9, 2]);
        assert_eq!(&line[start + 11..], &[18, 5, 3, 10, 103, 5, 129, 1, 3, 170, 2, 2, 144, 1, 18, 2, 30, 0, 1, 1]);

        let aranges = section(&elf, ".rela.debug_aranges");
        assert_eq!((word(aranges, 0), word(aranges, 24)), (16, 6));
        let ranges = if version == 4 { ".rela.debug_ranges" } else { ".rela.debug_rnglists" };
        let rels = section(&elf, ranges);
        let offsets: Vec<_> = rels.chunks_exact(24).map(|r| (word(r, 0), word(r, 16))).collect();
        let (first, piece) = if version == 4 { (0, 32) } else { (13, 30) };
        assert_eq!(offsets, [(first, 0), (first + 8, 180), (if version == 4 { 40 } else { 31 }, 0)]);

        let info = section(&elf, ".debug_info");
        let rels = section(&elf, ".rela.debug_info");
        let last = rels.last_chunk::<24>().unwrap();
        assert_eq!(word(last, 16), piece);
        assert_eq!(&info[word(last, 0) - 1..], &[40, 0, 0, 0, 0, 0, 0, 0]);
        for name in [".debug_line", ".debug_info", ".debug_aranges"] {
            let data = section(&elf, name);
            assert_eq!(word(data, 0) + 4, data.len());
        }
    }
}
