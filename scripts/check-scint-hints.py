#!/usr/bin/env python3
"""check-scint-hints.py RUSTC CARGO_SOURCE: fails unless RUSTC accepts every --scint= option that this Cargo can pass.
A Cargo and a compiler from different sources stop a build with "unknown Scint hint". Run it in the package step
and at the start of every gate script. RUSTC is a path or a rustup toolchain name; CARGO_SOURCE is the Cargo tree."""
import pathlib, re, shutil, subprocess, sys

if len(sys.argv) != 3:
    sys.exit(__doc__)
rustc, source = sys.argv[1], pathlib.Path(sys.argv[2])
command = [rustc] if shutil.which(rustc) else ['rustc', '+' + rustc]
files = {path: path.read_text() for path in (source / 'src').rglob('*.rs')}
known = next((m[1] for text in files.values() if (m := re.search(r'const KNOWN: &\[&\[u8\]\] = &\[(.*?)\];', text, re.S))), None)
if known is None:
    sys.exit(f'no list of known hints in {source}: update this script')
hints = set(re.findall(r'b"([^"]+)"', known))
for text in files.values():
    code = re.split(r'(?m)^\s*(?:pub(?:\(crate\))? )?mod tests? \{', text)[0]
    code = re.sub(r'supports_metadata_hint\([^;]*?"--scint=[^"]*"\)', '', code)
    hints.update(re.findall(r'"--scint=([^"{}]+)"', code))
hints = {h + {'temps-dir=': '.', 'thinlto-cache=': '.', 'threads=': '4'}.get(h, '') for h in hints}
if len(hints) < 10 or 'early-start-hash' not in hints:
    sys.exit(f'only {len(hints)} hints found in {source}: update this script')
refused = []
for hint in sorted(hints):
    ran = subprocess.run([*command, '--scint=' + hint, '--print=sysroot'], capture_output=True, text=True)
    if ran.returncode:
        refused.append(f'{hint}: {(ran.stderr.strip().splitlines() or ["exit " + str(ran.returncode)])[0]}')
for line in refused:
    print('REFUSED', line)
print(f'{len(hints) - len(refused)} of {len(hints)} --scint options accepted by {rustc}')
sys.exit(1 if refused else 0)
