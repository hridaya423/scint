#!/usr/bin/env bash
# Checks SCINT_PARALLEL_TESTS=1 (test programs side by side) against stock Cargo's behavior.
# Usage: scripts/test-parallel-tests.sh TOOLCHAIN [STOCK]        Linux only, about 30 s, offline.
#   PROJECTS="DIR..." also compares the output for real projects (their dependencies must be there).
set -euo pipefail
new=${1:?toolchain} stock=${2:-1.100.0}
unset SCINT_PARALLEL_TESTS RUST_TEST_THREADS RUST_TEST_NOCAPTURE CARGO_TARGET_DIR
export TERM=xterm CARGO_NET_OFFLINE=true CARGO_TERM_COLOR=never CARGO_INCREMENTAL=0
work=$(mktemp -d); trap 'rm -rf "$work"' EXIT
ok() { echo "ok    ${SECONDS}s $1"; }
bad() { echo "FAIL  $1"; touch "$work/failed"; }
check() { local what=$1; shift; if "$@"; then ok "$what"; else bad "$what"; fi; }

# Times, hashes and the order of tests inside one program differ between any two runs of stock too.
normal() {
    sed -E '/Blocking waiting for file lock|failed beside other test programs and passed alone|^note: it runs alone for the next 10 runs/d; s/finished in [0-9.]+s/finished in T/; s/(ran in|compilation took) [0-9.]+s/\1 T/g; s/\([^ ]*\/([^\/ ]+)-[0-9a-f]{16}\)/(\1)/; s/`[^ ]*\/([^\/ ]+)-[0-9a-f]{16}/`\1/; s/in [0-9.]+s$/in T/; s/thread (.*) \([0-9]+\) panicked/thread \1 panicked/' "$1" |
        python3 -c '
import re, sys
block = []
def flush():
    sys.stdout.writelines(sorted(block)); block.clear()
for line in sys.stdin:
    if re.match(r"test .* \.\.\. ", line): block.append(line)
    else: flush(); sys.stdout.write(line)
flush()'
}
# project NAME: tests a to f; each program logs its start and end with a time.
project() {
    mkdir -p "$work/$1/src" "$work/$1/tests"; cd "$work/$1"
    printf '[package]\nname = "%s"\nversion = "0.1.0"\nedition = "2024"\n' "$1" >Cargo.toml
    cat >src/lib.rs <<'R'
//! ```
//! assert_eq!(2, 1 + 1);
//! ```
use std::{fs::File, io::Write, time::*};
pub fn log(what: &str) {
    let at = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    if let Some(path) = std::env::var_os("LOG") {
        let line = format!("{at} {what}\n");
        File::options().append(true).create(true).open(path).unwrap().write_all(line.as_bytes()).unwrap();
    }
}
pub fn work(name: &str, ms: u64) {
    log(&format!("start {name}"));
    std::thread::sleep(Duration::from_millis(ms));
    log(&format!("end {name}"));
}
#[test] fn unit() { work("lib", 50); }
R
}
simple() { for t in "$@"; do echo "#[test] fn $t() { println!(\"hidden\"); eprintln!(\"hidden\"); $(basename "$PWD")::work(\"$t\", 300); }" >"tests/$t.rs"; done; }
# run OUT TOOLCHAIN ARGS...: stdout and stderr into one file, exit code beside it
run() { local out=$1 tool=$2 rc=0; shift 2; cargo "+$tool" test "$@" >"$out" 2>&1 </dev/null || rc=$?; echo "exit $rc" >>"$out"; }
par() { SCINT_PARALLEL_TESTS=1 run "$@"; }
# Largest number of programs between their start and end line at one moment.
peak() { sort -n "$1" | awk '$2=="start"{n++; if(n>m)m=n} $2=="end"{n--} END{print m+0}'; }
cat >"$work/terminal.py" <<'P'
import os, pty, signal, sys, time, subprocess
how, tag, want, *cmd = sys.argv[1:]
pid, fd = pty.fork()
if pid == 0:
    signal.signal(signal.SIGINT, signal.SIG_DFL)  # ignored in the background jobs of some shells
    os.execvp(cmd[0], cmd)
out = b""
import select
def count(): return int(subprocess.run(["pgrep", "-fc", "^" + tag], capture_output=True, text=True).stdout or 0)
def pump(t):
    global out
    if select.select([fd], [], [], t)[0]:
        try: out += os.read(fd, 65536)
        except OSError: return False
    return True
end = time.time() + 30; since = None; open_ = True
while time.time() < end:
    open_ = pump(.05)
    if not open_: break
    if count() >= int(want) and since is None: since = time.time()
    if since and time.time() - since > .4: break
if not open_: pass
elif how == "key": os.write(fd, b"\x03")
else: os.kill(pid, signal.SIGTERM)
while open_ and pump(5): pass
status = os.waitpid(pid, 0)[1]
time.sleep(.2)
sys.stdout.buffer.write(out.replace(b"\r\n", b"\n").replace(b"^C", b""))
print("signal", os.WTERMSIG(status), "left", count())
P
prepare() { cargo "+$stock" test --no-run --target-dir ts "$@" >/dev/null 2>&1; cargo "+$new" test --no-run --target-dir tn "$@" >/dev/null 2>&1; }
# same WHAT ARGS...: equal output and exit code. DOC= leaves the doc tests out.
same() {
    local what=$1; shift
    [ -n "${DOC-1}" ] || set -- --tests "$@"
    run s.out "$stock" --target-dir ts "$@"
    LOG=$PWD/log par n.out "$new" --target-dir tn "$@"
    if diff <(normal s.out) <(normal n.out) >d.out; then ok "$what"; else bad "$what"; cat d.out; fi
}

group_plain() {
project plain; simple a b c d e; prepare
: >log; same "output, order and exit code of passing programs"
check "programs overlap (peak $(peak log))" [ "$(peak log)" -ge 2 ]
printf '1 8 plain test "a"\n1 9 plain test "b"\nbroken\n' >tn/scint-test-clashes; par n.out "$new" --target-dir tn --tests
check "clean runs side by side count and clear the record" [ "$(cat tn/scint-test-clashes)" = '1 9 plain test "a"' ]
rm tn/scint-test-clashes; : >log; LOG=$PWD/log run off.out "$new" --target-dir tn
check "without the setting they do not" [ "$(peak log)" = 1 ]
DOC=
for args in "--test-threads=1" "--test-threads 1" "--nocapture" "--no-capture"; do
    : >log; same "$args" -- $args
    check "$args runs one after another" [ "$(peak log)" = 1 ]
done
: >log; RUST_TEST_THREADS=1 same "RUST_TEST_THREADS=1"; check "it runs one after another" [ "$(peak log)" = 1 ]
: >log; RUST_TEST_NOCAPTURE=1 same "RUST_TEST_NOCAPTURE=1"; check "it runs one after another" [ "$(peak log)" = 1 ]
same "quiet" -q
same "a filter" a
same "separate streams" -- --exact unit
SCINT_PARALLEL_TESTS=1 cargo "+$new" test --target-dir tn >out 2>err </dev/null
check "stdout holds only the programs' output" bash -c '! grep -q Running out && grep -q "test result" out && ! grep -q "test result" err'
for i in $(seq 64); do echo "#[test] fn t$i() { plain::work(\"many\", 60); }" >>tests/many.rs; done
prepare
: >log; LOG=$PWD/log par m.out "$new" --target-dir tn -- --test-threads=2
check "tests at once stay near the core count ($(peak log) on $(nproc) cores)" [ "$(peak log)" -le $(($(nproc) + 2)) ]

}
group_middle() {
project middle; simple a b d e
echo '#[test] fn fails() { middle::work("c", 100); println!("shown"); assert_eq!(1, 2, "always"); } #[test] fn fine() {}' >tests/c.rs; prepare
: >log; same "a failing program in the middle"
check "nothing of later programs is shown" bash -c '! grep -q "tests/d.rs" n.out'
same "a failing program with --no-fail-fast" --no-fail-fast
check "a real failure is not noted" [ ! -e tn/scint-test-clashes ]
echo '#[test] fn quits() { std::process::exit(7) }' >tests/c.rs; prepare
same "a program that exits with 7"
echo '#[test] fn aborts() { std::process::abort() }' >tests/c.rs; prepare
same "a program that aborts, --no-fail-fast" --no-fail-fast

}
group_port() {
# The reason that this is opt-in: both pass alone, but not at the same time.
project port; DOC=
# b binds 200 ms after a, so that the clash always hits b: the record counts per program.
for t in "a 0" "b 200"; do set -- $t; echo "#[test] fn $1() { std::thread::sleep(std::time::Duration::from_millis($2)); let l = std::net::TcpListener::bind((\"127.0.0.1\", 23917)); port::work(\"$1\", 600); l.expect(\"port in use\"); }" >tests/$1.rs; done; prepare
: >log; LOG=$PWD/log par n.out "$new" --target-dir tn
check "two programs with one port pass" grep -q "exit 0" n.out
check "the clash happened and was repeated alone" bash -c '[ $(grep -c "start" log) = 4 ]'
check "the clash is reported once" [ "$(grep -c 'failed beside other test programs and passed alone' n.out)" = 1 ]
check "the failed attempt itself is not shown" bash -c '! grep -q "port in use" n.out'
check "one clash does not yet make it run alone" bash -c '! grep -q "runs alone" n.out'
: >log; LOG=$PWD/log par n.out "$new" --target-dir tn
check "the second clash does" bash -c 'grep -q "it runs alone for the next 10 runs" n.out && [ $(grep -c start log) = 4 ]'
: >log; same "the next run equals stock"
check "and has no second attempt" bash -c '[ $(grep -c start log) = 3 ]'
for i in 2 3 4 5 6 7 8 9 10; do : >log; LOG=$PWD/log par n.out "$new" --target-dir tn; [ "$(grep -c start log)" = 3 ] || bad "run $i after the second clash"; done
check "ten runs without a clash clear the record" [ ! -s tn/scint-test-clashes ]
: >log; LOG=$PWD/log par n.out "$new" --target-dir tn
check "then the programs are tried side by side again" [ "$(grep -c start log)" = 4 ]

}
group_hang() {
# A hanging program, its child process and a later program that runs beside it all end with Ctrl-C.
project hang; DOC=; simple a; tag=scint-hang-$$
echo "#[test] fn quick() {} #[test] fn stuck() { std::process::Command::new(\"bash\").args([\"-c\", \"exec -a $tag tail -f /dev/null\"]).status().unwrap(); }" >tests/b.rs
echo "#[test] fn later() { std::process::Command::new(\"bash\").args([\"-c\", \"exec -a $tag tail -f /dev/null\"]).status().unwrap(); }" >tests/c.rs; prepare
python3 "$work/terminal.py" key "$tag" 1 cargo "+$stock" test --target-dir ts >s.out
pkill -f "^$tag" || true
SCINT_PARALLEL_TESTS=1 python3 "$work/terminal.py" key "$tag" 2 cargo "+$new" test --target-dir tn >n.out
if diff <(normal s.out) <(normal n.out) | cat -v; then ok "Ctrl-C in a terminal: output, signal and no process left"; else bad "Ctrl-C in a terminal"; fi
check "Ctrl-C leaves nothing" grep -q "signal 2 left 0" n.out
SCINT_PARALLEL_TESTS=1 python3 "$work/terminal.py" term "$tag" 2 cargo "+$new" test --target-dir tn >t.out
check "SIGTERM to Cargo alone leaves nothing" grep -q "signal 15 left 0" t.out
pkill -f "^$tag" || true
# The first failure ends a later program that hangs.
echo '#[test] fn a() { hang::work("a", 600); panic!("no") }' >tests/a.rs
echo '#[test] fn b() {}' >tests/b.rs; prepare
same "a failure ends later programs that hang"
check "with their children" bash -c "! pgrep -f '^$tag' >/dev/null"

}
group_tty() {
# In a terminal the programs see a terminal of the same size and use colors.
project tty; simple a
echo '#[test] fn c() { use std::io::IsTerminal; assert!(std::io::stdout().is_terminal() && std::io::stderr().is_terminal()); }' >tests/c.rs; prepare
for side in "s $stock" "n $new"; do set -- $side
    SCINT_PARALLEL_TESTS=1 python3 "$work/terminal.py" key none 9 cargo "+$2" test --target-dir t$1 >$1.out; done
if diff <(normal s.out) <(normal n.out) | cat -v; then ok "terminal output with colors"; else bad "terminal output with colors"; fi
check "it has colors" grep -q $'\e\[32mok' n.out

}
group_projects() {
for dir in ${PROJECTS:-}; do
    cd "$dir"; t=$work/$(basename "$dir"); mkdir -p "$t"
    for x in s n; do run "$t/$x" "$([ $x = s ] && echo "$stock" || echo "$new")" --no-run --target-dir "$t/t$x"; done
    run "$t/s" "$stock" --no-fail-fast --target-dir "$t/ts"; par "$t/n" "$new" --no-fail-fast --target-dir "$t/tn"
    if diff <(normal "$t/s") <(normal "$t/n"); then ok "$(basename "$dir"): $(grep -c Running "$t/n") programs, $(grep -c '^test .* \.\.\. ' "$t/n") tests, equal; clashes: $(grep -c 'failed beside other' "$t/n" || true)"; else bad "$(basename "$dir")"; fi
done
}
for group in ${GROUPS_ONLY:-plain middle port hang tty projects}; do { (set -e; group_$group) >"$work/$group.txt" 2>&1; [ $? = 0 ] || echo $group >>"$work/failed"; cat "$work/$group.txt"; } & done; wait
[ ! -e "$work/failed" ] && echo "PASS" || { echo "FAILED"; cat "$work/failed"; exit 1; }
