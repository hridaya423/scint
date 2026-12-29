#![cfg(target_os = "windows")]

use object::{Change::*, *};
use std::sync::Arc;

fn build() -> Vec<u8> {
    let mut o = Object::new(Some((4, ["producer", "main.rs", "/work/dir"])));
    let main = o.file("main.rs");
    let lib = o.file("src/lib.rs");
    let abs = o.file("/abs/path.rs");
    let mut checks = Checksums::new();
    checks.insert(Arc::from("main.rs"), Some((1, vec![1; 16])));
    checks.insert(Arc::from("src/lib.rs"), Some((2, vec![2; 20])));
    checks.insert(Arc::from("/abs/path.rs"), Some((3, vec![3; 32])));
    o.set_checksums(checks);
    let routine = Arc::new(Routine {
        name: "routine_long_name",
        short: Name::from("routine_long_name"),
        file: Arc::from("src/lib.rs"),
        line: 7,
        within: Within::Unit,
        result: None,
        params: Vec::new(),
        main: false,
        external: true,
    });
    let routine = o.routine(&routine);
    let syms: Vec<Sym> = (0..4).map(|_| o.function_symbol(Reach::Hidden)).collect();
    let code = vec![0x90u8; 128];
    for k in 0..4 {
        let rels = [Rel { at: 4, kind: Kind::Pc32, sym: syms[(k + 1) % 4], add: -4 }];
        let lines = [
            Line { at: 30, file: lib, line: 9, column: 1 },
            Line { at: 10, file: main, line: 2, column: 0 },
            Line { at: 10, file: main, line: 3, column: 0 },
            Line { at: 20, file: abs, line: 4, column: 2 },
            Line { at: 20, file: lib, line: 5, column: 2 },
            Line { at: 40, file: main, line: 0, column: 0 },
            Line { at: 200, file: main, line: 1, column: 0 },
            Line { at: 50, file: 99, line: 1, column: 0 },
            Line { at: 60, file: abs, line: 6, column: 0 },
        ];
        let name = format!("func_{k}");
        o.function(&Function {
            sym: syms[k],
            name: &name,
            routine: (k % 2 == 0).then_some(routine),
            blocks: &[],
            variables: &[],
            pieces: &[],
            places: &[],
            code: &code,
            align: 16,
            rels: &rels,
            calls: &[],
            lines: &lines,
            frame: &[(1, Size(16)), (1, Saved(3, 16)), (5, Size(48))],
        });
    }
    assert_eq!(o.error(), None);
    o.finish(&[], &[])
}

#[test]
fn coff_debug_output_is_deterministic_and_well_formed() {
    let a = build();
    let b = build();
    assert_eq!(a, b);
    assert_eq!(u16::from_le_bytes([a[0], a[1]]), 0x8664);
    let sections = u16::from_le_bytes([a[2], a[3]]) as usize;
    assert!(sections >= 4);
    let symtab = u32::from_le_bytes(a[8..12].try_into().unwrap()) as usize;
    assert!(symtab > 20 + 40 * sections && symtab < a.len());
    let u32_at = |data: &[u8], i| u32::from_le_bytes(data[i..i + 4].try_into().unwrap()) as usize;
    let mut tables = 0;
    let mut checksums = 0;
    let mut strings = 0;
    for header in a[20..].chunks_exact(40).take(sections) {
        if &header[..8] != b".debug$S" {
            continue;
        }
        let start = u32_at(header, 20);
        let data = &a[start..start + u32_at(header, 16)];
        assert_eq!(u32_at(data, 0), 4);
        let mut items = &data[4..];
        while !items.is_empty() {
            let kind = u32_at(items, 0);
            let len = u32_at(items, 4);
            let body = &items[8..8 + len];
            match kind {
                0xf2 => {
                    let lines: Vec<_> = body[12..].chunks_exact(4).map(|x| u32_at(x, 0)).collect();
                    assert_eq!(lines, [
                        0, 2, 28, 0, 2, 10, 2,
                        24, 2, 28, 20, 5, 30, 9,
                        52, 2, 28, 20, 4, 60, 6,
                    ]);
                    tables += 1;
                }
                0xf3 => {
                    assert!(body.starts_with(b"\0/work/dir\\main.rs\0/work/dir\\src/lib.rs\0/abs/path.rs\0"));
                    strings += 1;
                }
                0xf4 => {
                    for (at, offset, kind, len) in [(0, 1, 1, 16), (24, 19, 2, 20), (52, 40, 3, 32)] {
                        assert_eq!(u32_at(body, at), offset);
                        assert_eq!(&body[at + 4..at + 6], &[len as u8, kind]);
                        assert_eq!(&body[at + 6..at + 6 + len], vec![kind; len]);
                    }
                    checksums += 1;
                }
                _ => {}
            }
            items = &items[8 + len..];
        }
    }
    assert_eq!((tables, checksums, strings), (4, 1, 1));
}
