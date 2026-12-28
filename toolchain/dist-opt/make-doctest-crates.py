#!/usr/bin/env python3
"""make-doctest-crates.py DIR: writes DIR/doc2021 and DIR/doc2024, two crates without dependencies whose doctests train
rustdoc and the compiler. Both have the same 48 doctests: collections, strings, traits, closures, errors, threads, I/O."""
import os, sys
BODIES = [
    "let v: Vec<u32> = (0..{n}).map(|x| x * 2).collect();\nassert_eq!(KRATE::sum(&v), v.iter().sum::<u32>());",
    "use std::collections::HashMap;\nlet mut m = HashMap::new();\nfor w in KRATE::words(\"a b c a {n}\") {{ *m.entry(w).or_insert(0) += 1; }}\nassert_eq!(m[\"a\"], 2);",
    "use KRATE::Shape;\nstruct Square(f64);\nimpl Shape for Square {{ fn area(&self) -> f64 {{ self.0 * self.0 }} }}\nlet all: Vec<Box<dyn Shape>> = vec![Box::new(Square({n}.0)), Box::new(KRATE::Circle {{ radius: 1.0 }})];\nassert!(all.iter().map(|s| s.area()).sum::<f64>() > {n}.0);",
    "fn run() -> Result<(), Box<dyn std::error::Error>> {{\n    let p = KRATE::parse(\"{n}\")?;\n    assert_eq!(p, {n});\n    assert!(KRATE::parse(\"x\").is_err());\n    Ok(())\n}}\nrun().unwrap();",
    "let handles: Vec<_> = (0..4).map(|i| std::thread::spawn(move || KRATE::sum(&[i, {n}]))).collect();\nlet total: u32 = handles.into_iter().map(|h| h.join().unwrap()).sum();\nassert_eq!(total, 6 + 4 * {n});",
    "#[derive(Debug, Clone, PartialEq, Default)]\nstruct Config {{ name: String, size: usize }}\nlet c = Config {{ name: format!(\"n{n}\"), ..Default::default() }};\nassert_eq!(format!(\"{{c:?}}\"), \"Config {{ name: \\\"n{n}\\\", size: 0 }}\");\nassert_eq!(c.clone(), c);",
    "# use std::io::Write;\nlet mut out = Vec::new();\nwriteln!(out, \"{{}}\", KRATE::join(&[\"a\", \"{n}\"], \"-\")).unwrap();\nassert_eq!(String::from_utf8(out).unwrap(), \"a-{n}\\n\");",
    "let mut s = KRATE::Stack::new();\nfor i in 0..{n} {{ s.push(i); }}\nlet top = s.pop();\nassert_eq!(top, ({n}u32).checked_sub(1));\nassert_eq!(s.into_iter().count(), ({n} as usize).saturating_sub(1));",
]
LIB = '''
pub fn sum(v: &[u32]) -> u32 { v.iter().sum() }
pub fn words(text: &str) -> impl Iterator<Item = &str> { text.split_whitespace() }
pub fn parse(text: &str) -> Result<u32, std::num::ParseIntError> { text.trim().parse() }
pub fn join(parts: &[&str], by: &str) -> String { parts.join(by) }
pub trait Shape { fn area(&self) -> f64; }
pub struct Circle { pub radius: f64 }
impl Shape for Circle { fn area(&self) -> f64 { std::f64::consts::PI * self.radius * self.radius } }
#[derive(Debug, Default)]
pub struct Stack<T> { items: Vec<T> }
impl<T> Stack<T> {
    pub fn new() -> Self { Stack { items: Vec::new() } }
    pub fn push(&mut self, item: T) { self.items.push(item) }
    pub fn pop(&mut self) -> Option<T> { self.items.pop() }
}
impl<T> IntoIterator for Stack<T> { type Item = T; type IntoIter = std::vec::IntoIter<T>; fn into_iter(self) -> Self::IntoIter { self.items.into_iter() } }
'''
for edition in (2021, 2024):
    name = f'doc{edition}'; d = f'{sys.argv[1]}/{name}'; os.makedirs(d + '/src', exist_ok=True)
    open(d + '/Cargo.toml', 'w').write(f'[package]\nname = "{name}"\nversion = "0.1.0"\nedition = "{edition}"\n\n[workspace]\n')
    text = '//! Doctests for training.\n'
    for n in range(48):
        body = BODIES[n % len(BODIES)].replace('KRATE', name).format(n=n)
        text += f'/// Item {n}.\n///\n/// ```\n' + ''.join(f'/// {l}\n' for l in body.split('\n')) + f'/// ```\npub fn item_{n}() {{}}\n'
    open(d + '/src/lib.rs', 'w').write(text + LIB)
