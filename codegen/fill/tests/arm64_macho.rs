#![cfg(all(target_arch = "aarch64", target_os = "macos"))]

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU32, Ordering};

static NEXT: AtomicU32 = AtomicU32::new(0);

struct Temp(PathBuf);

impl Temp {
    fn new(name: &str) -> Self {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("fill-arm64-macho-{}-{name}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Temp(dir)
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join("fixtures")
}

fn dylib() -> PathBuf {
    if let Some(p) = std::env::var_os("FILL_ARM64_MACHO_DYLIB") {
        let p = PathBuf::from(p);
        assert!(p.is_file(), "FILL_ARM64_MACHO_DYLIB is not a file: {}", p.display());
        return p;
    }
    let exe = std::env::current_exe().unwrap();
    for dir in exe.ancestors().skip(1) {
        for rel in ["libfill.dylib", "deps/libfill.dylib"] {
            let p = dir.join(rel);
            if p.is_file() {
                return p;
            }
        }
    }
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    for rel in ["target/debug/libfill.dylib", "target/release/libfill.dylib"] {
        let p = manifest.join(rel);
        if p.is_file() {
            return p;
        }
    }
    panic!("libfill.dylib not found; run this test through cargo test --manifest-path fill/Cargo.toml");
}

fn rustc_command() -> Command {
    let tool = std::env::var("FILL_TEST_RUSTC").unwrap_or_else(|_| "rustc +1.100.0".into());
    let mut parts = tool.split_whitespace();
    let mut cmd = Command::new(parts.next().expect("empty FILL_TEST_RUSTC"));
    for part in parts {
        cmd.arg(part);
    }
    cmd
}

struct Compiled {
    out: PathBuf,
    log: String,
    stderr: String,
}

fn compile(dir: &Path, name: &str, fixture: &str, extra: &[String], ours: bool) -> Compiled {
    compile_with_cgus(dir, name, fixture, extra, ours, "1")
}

fn compile_with_cgus(dir: &Path, name: &str, fixture: &str, extra: &[String], ours: bool, cgus: &str) -> Compiled {
    let source = fixtures().join(fixture);
    assert!(source.is_file(), "missing fixture {}", source.display());
    let file = if extra.iter().any(|a| a == "--crate-type=rlib") {
        format!("lib{name}.rlib")
    } else {
        name.to_string()
    };
    let out = dir.join(file);
    let log_path = dir.join(format!("{name}.log"));
    let mut cmd = rustc_command();
    cmd.arg("--target=aarch64-apple-darwin")
        .arg(format!("--crate-name={name}"))
        .arg("-C")
        .arg("opt-level=0")
        .arg("-C")
        .arg(format!("codegen-units={cgus}"))
        .args(extra)
        .arg(&source)
        .arg("-o")
        .arg(&out);
    if ours {
        cmd.env("RUSTC_BOOTSTRAP", "1")
            .env("FILL_LOG", &log_path)
            .arg(format!("-Zcodegen-backend={}", dylib().display()));
    } else {
        cmd.env_remove("RUSTC_BOOTSTRAP")
            .env_remove("FILL_LOG");
    }
    let output: Output = cmd.output().expect("failed to run rustc");
    let log = std::fs::read_to_string(&log_path).unwrap_or_default();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(
        output.status.success(),
        "compile of {fixture} failed: {stderr}\nlog:\n{log}"
    );
    assert!(out.is_file(), "no output binary for {fixture}");
    Compiled { out, log, stderr }
}

fn emitted_ours(log: &str) -> usize {
    log.lines()
        .filter_map(|l| l.split('\t').collect::<Vec<_>>().get(1..3).map(|p| (p[0], p[1])))
        .filter(|(_, why)| *why == "ours")
        .map(|(count, _)| count.parse::<usize>().unwrap())
        .sum()
}

fn run(out: &Path) -> Output {
    Command::new(out).output().expect("failed to run compiled binary")
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn xcrun_tool(name: &str) -> PathBuf {
    let out = Command::new("xcrun").args(["--find", name]).output().expect("failed to run xcrun");
    assert!(out.status.success(), "xcrun cannot find {name}");
    PathBuf::from(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn all_ours(log: &str, context: &str) {
    assert!(!log.is_empty(), "{context}: no FILL_LOG output");
    assert!(
        log.lines().any(|l| !l.contains("-llvm") && l.ends_with("\tours")),
        "{context}: main codegen unit was not compiled by the arm64 backend:\n{log}"
    );
}

#[test]
fn rust_dev_path_is_ours() {
    let temp = Temp::new("dev");
    let built = compile(&temp.0, "dev", "dev.rs", &[], true);
    all_ours(&built.log, "dev.rs");
    let output = run(&built.out);
    assert!(output.status.success(), "dev.rs failed: {}", stderr(&output));
    let expected = include_str!("fixtures/dev.out");
    assert_eq!(stdout(&output), expected, "log:\n{}", built.log);
}

#[test]
fn debug_remap_dsym_and_lldb() {
    let temp = Temp::new("debug");
    let fixture_dir = fixtures();
    let remap = format!("--remap-path-prefix={}=/remapped", fixture_dir.display());
    let debug = vec!["-C".to_string(), "debuginfo=2".to_string(), remap];
    let built = compile(&temp.0, "dbg", "debug.rs", &debug, true);
    all_ours(&built.log, "debug.rs");
    let output = run(&built.out);
    assert!(output.status.success(), "debug.rs failed: {}", stderr(&output));
    assert_eq!(stdout(&output), "debug result 123\n");

    let dsym = built.out.with_file_name("dbg.dSYM").join("Contents/Resources/DWARF/dbg");
    assert!(dsym.is_file(), "rustc did not produce dSYM at {}", dsym.display());
    let dwarf = xcrun_tool("llvm-dwarfdump");

    let verify = Command::new(&dwarf).arg("--verify").arg(&dsym).output().expect("failed to run llvm-dwarfdump");
    let verify_text = format!("{}{}", String::from_utf8_lossy(&verify.stdout), String::from_utf8_lossy(&verify.stderr));
    assert!(verify.status.success() && verify_text.contains("No errors"), "dSYM verify failed:\n{verify_text}");

    let info = Command::new(&dwarf).arg("--debug-info").arg(&dsym).output().expect("failed to run llvm-dwarfdump");
    assert!(info.status.success());
    let info_text = String::from_utf8_lossy(&info.stdout);
    assert!(info_text.contains("/remapped/debug.rs"), "remapped source path missing from DWARF");
    assert!(
        !info_text.contains(&format!("{}/debug.rs", fixture_dir.display())),
        "unremapped source path leaked into DWARF"
    );

    let lldb = Command::new("/usr/bin/lldb")
        .args([
            "-b",
            "-o",
            &format!("target create {}", built.out.display()),
            "-o",
            "breakpoint set -n compute",
            "-o",
            "run",
            "-o",
            "frame variable a",
            "-o",
            "frame variable b",
            "-o",
            "quit",
        ])
        .output();
    let lldb = match lldb {
        Ok(o) if o.status.success() => o,
        _ => {
            let out = Command::new(xcrun_tool("lldb"))
                .args([
                    "-b",
                    "-o",
                    &format!("target create {}", built.out.display()),
                    "-o",
                    "breakpoint set -n compute",
                    "-o",
                    "run",
                    "-o",
                    "frame variable a",
                    "-o",
                    "frame variable b",
                    "-o",
                    "quit",
                ])
                .output()
                .expect("failed to run lldb");
            out
        }
    };
    let text = format!("{}{}", stdout(&lldb), stderr(&lldb));
    assert!(text.contains("a = 14") && text.contains("b = 27"), "lldb did not show parameter values at line 3:\n{text}");
}

#[test]
fn unsupported_abi_fails_closed() {
    let cases = [
        ("abi_variadic", "abi_variadic.rs", "variadic signature on arm64-darwin", "8 value=42\n"),
        ("abi_hfa", "abi_hfa.rs", "aggregate cast", "hfa 2.50 4.50 7.00\n"),
        ("abi_mixed", "abi_mixed.rs", "aggregate cast", "mixed 9.5\n"),
    ];
    for (name, fixture, reason, expected) in cases {
        let temp = Temp::new(name);
        let built = compile(&temp.0, name, fixture, &[], true);
        assert!(
            built.log.contains(reason) && built.log.contains("arm64-darwin"),
            "{fixture}: expected fallback reason {reason:?}, log:\n{}",
            built.log
        );
        assert!(!built.log.lines().any(|l| l.ends_with("\tours")), "{fixture}: unexpectedly compiled by arm64 backend:\n{}", built.log);
        let output = run(&built.out);
        assert!(output.status.success(), "{fixture} failed: {}", stderr(&output));
        assert_eq!(stdout(&output), expected, "log:\n{}", built.log);
    }
}

#[test]
fn rust_abi_cross_llvm() {
    let temp = Temp::new("abi_cross");
    let lib = compile(&temp.0, "abi_lib", "abi_lib.rs", &["--crate-type=rlib".to_string()], false);
    assert!(lib.stderr.is_empty() || !lib.stderr.contains("error"), "stock lib compile stderr:\n{}", lib.stderr);
    let rlib = lib.out;
    assert!(rlib.is_file(), "missing built rlib at {}", rlib.display());
    let extra = vec![
        "--extern".to_string(),
        format!("abi_lib={}", rlib.display()),
        "-L".to_string(),
        format!("dependency={}", temp.0.display()),
    ];
    let client = compile(&temp.0, "abi_client", "abi_client.rs", &extra, true);
    all_ours(&client.log, "abi_client.rs");
    let output = run(&client.out);
    assert!(output.status.success(), "abi_client failed: {}\nlog:\n{}", stderr(&output), client.log);
    assert_eq!(stdout(&output), "abi client ok 73\n", "log:\n{}", client.log);
}

#[test]
fn tls_panic_and_debug_tls_fallback() {
    let temp = Temp::new("runtime");
    let built = compile(&temp.0, "runtime", "runtime.rs", &[], true);
    all_ours(&built.log, "runtime.rs");
    let output = run(&built.out);
    assert!(output.status.success(), "runtime failed: {}", stderr(&output));
    assert_eq!(stdout(&output), "runtime ok tls=13 log=[\"dropped\"]\n", "log:\n{}", built.log);

    let debug = vec!["-C".to_string(), "debuginfo=2".to_string()];
    let dbg = compile(&temp.0, "runtime_dbg", "runtime.rs", &debug, true);
    assert!(dbg.log.contains("DtpOff64"), "debug TLS should fall back for an unsupported debug relocation, log:\n{}", dbg.log);
    assert!(!dbg.log.lines().any(|l| l.ends_with("\tours")), "debug TLS unexpectedly compiled by arm64 backend:\n{}", dbg.log);
    let dbg_out = run(&dbg.out);
    assert!(dbg_out.status.success(), "runtime_dbg failed: {}", stderr(&dbg_out));
    assert_eq!(stdout(&dbg_out), "runtime ok tls=13 log=[\"dropped\"]\n");
}

#[test]
fn split_codegen_units_panic_and_abi_probe() {
    let temp = Temp::new("abi_split");
    let c_src = fixtures().join("abi_unwind.c");
    let c_obj = temp.0.join("calls.o");
    let cc = Command::new("cc")
        .args(["-O2", "-c"])
        .arg(&c_src)
        .arg("-o")
        .arg(&c_obj)
        .output()
        .expect("failed to run cc");
    assert!(
        cc.status.success(),
        "cc failed for {}: {}{}",
        c_src.display(),
        String::from_utf8_lossy(&cc.stdout),
        String::from_utf8_lossy(&cc.stderr)
    );
    let extra = vec![
        "--edition=2024".to_string(),
        "-C".to_string(),
        format!("link-arg={}", c_obj.display()),
    ];
    let built = compile_with_cgus(&temp.0, "abi_unwind", "abi_unwind.rs", &extra, true, "256");
    assert!(built.log.lines().count() > 1, "expected split codegen units, log:\n{}", built.log);
    assert!(emitted_ours(&built.log) > 0, "expected some Scint codegen units, log:\n{}", built.log);
    assert!(
        built.log.contains("an aggregate cast argument on arm64-darwin"),
        "expected the C aggregate signature to fail closed, log:\n{}",
        built.log
    );
    let output = run(&built.out);
    assert!(output.status.success(), "abi_unwind failed: {}\nlog:\n{}", stderr(&output), built.log);
    assert_eq!(stdout(&output), "257 ABI calls and unwind passed\n", "log:\n{}", built.log);
}

#[test]
fn packed_small_stack_args_with_llvm_mix() {
    let temp = Temp::new("stack_args");
    let built = compile(&temp.0, "stack_args", "stack_args.rs", &[], true);
    assert!(
        built.log.contains("\t3\ta changing frame on arm64-darwin"),
        "expected the three stack argument helpers to stay on LLVM, log:\n{}",
        built.log
    );
    assert!(emitted_ours(&built.log) > 0, "expected a Scint codegen unit, log:\n{}", built.log);
    let output = run(&built.out);
    assert!(output.status.success(), "stack_args failed: {}", stderr(&output));
    let stock = compile(&temp.0, "stack_args_stock", "stack_args.rs", &[], false);
    let stock_output = run(&stock.out);
    assert!(stock_output.status.success(), "stock stack_args failed: {}", stderr(&stock_output));
    assert_eq!(stdout(&output), stdout(&stock_output), "log:\n{}", built.log);
    assert!(
        stdout(&output).ends_with("sums 136 136 226\n"),
        "unexpected stack argument results:\n{}",
        stdout(&output)
    );
}

#[test]
fn split_debuginfo_unpacked_debug_objects_and_lldb() {
    let temp = Temp::new("unpacked");
    let fixture_dir = fixtures();
    let remap = format!("--remap-path-prefix={}=/remapped", fixture_dir.display());
    let extra = vec![
        "-C".to_string(),
        "debuginfo=2".to_string(),
        "-C".to_string(),
        "split-debuginfo=unpacked".to_string(),
        remap,
    ];
    let built = compile(&temp.0, "dbg_unpacked", "debug.rs", &extra, true);
    all_ours(&built.log, "debug.rs unpacked");
    let output = run(&built.out);
    assert!(output.status.success(), "dbg_unpacked failed: {}", stderr(&output));
    assert_eq!(stdout(&output), "debug result 123\n", "log:\n{}", built.log);

    let objects: Vec<PathBuf> = std::fs::read_dir(&temp.0)
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|e| e == "o"))
        .collect();
    assert!(!objects.is_empty(), "split-debuginfo=unpacked kept no object file in {}", temp.0.display());
    let dwarf = xcrun_tool("llvm-dwarfdump");
    for obj in &objects {
        let verify = Command::new(&dwarf).arg("--verify").arg(obj).output().expect("failed to run llvm-dwarfdump");
        let verify_text = format!("{}{}", String::from_utf8_lossy(&verify.stdout), String::from_utf8_lossy(&verify.stderr));
        assert!(verify.status.success() && verify_text.contains("No errors"), "unpacked object verify failed:\n{verify_text}");
        let info = Command::new(&dwarf).arg("--debug-info").arg(obj).output().expect("failed to run llvm-dwarfdump");
        assert!(info.status.success());
        let info_text = String::from_utf8_lossy(&info.stdout);
        assert!(info_text.contains("/remapped/debug.rs"), "remapped source path missing from unpacked DWARF");
        assert!(
            !info_text.contains(&format!("{}/debug.rs", fixture_dir.display())),
            "unremapped source path leaked into unpacked DWARF"
        );
    }

    let nm = Command::new("nm").args(["-ap"]).arg(&built.out).output().expect("failed to run nm");
    assert!(nm.status.success());
    let nm_text = String::from_utf8_lossy(&nm.stdout);
    assert!(nm_text.contains("OSO") && nm_text.contains(".o"), "unpacked binary has no OSO debug map:\n{nm_text}");

    let manual = temp.0.join("manual.dSYM");
    let dsymutil = Command::new(xcrun_tool("dsymutil"))
        .arg(&built.out)
        .arg("-o")
        .arg(&manual)
        .output()
        .expect("failed to run dsymutil");
    assert!(
        dsymutil.status.success(),
        "dsymutil failed on unpacked binary: {}",
        String::from_utf8_lossy(&dsymutil.stderr)
    );

    let lldb = Command::new("/usr/bin/lldb")
        .args([
            "-b",
            "-o",
            &format!("target create {}", built.out.display()),
            "-o",
            "breakpoint set -n compute",
            "-o",
            "run",
            "-o",
            "frame variable a",
            "-o",
            "frame variable b",
            "-o",
            "quit",
        ])
        .output();
    let lldb = match lldb {
        Ok(o) if o.status.success() => o,
        _ => Command::new(xcrun_tool("lldb"))
            .args([
                "-b",
                "-o",
                &format!("target create {}", built.out.display()),
                "-o",
                "breakpoint set -n compute",
                "-o",
                "run",
                "-o",
                "frame variable a",
                "-o",
                "frame variable b",
                "-o",
                "quit",
            ])
            .output()
            .expect("failed to run lldb"),
    };
    let lldb_text = format!("{}{}", stdout(&lldb), stderr(&lldb));
    assert!(lldb_text.contains("a = 14") && lldb_text.contains("b = 27"), "lldb did not use unpacked object debug info:\n{lldb_text}");

    let packed_extra = vec![
        "-C".to_string(),
        "debuginfo=2".to_string(),
        "-C".to_string(),
        "split-debuginfo=packed".to_string(),
    ];
    let packed = compile(&temp.0, "dbg_packed", "debug.rs", &packed_extra, true);
    assert!(
        packed.log.contains("debug info in files of its own"),
        "split-debuginfo=packed should stay on LLVM, log:\n{}",
        packed.log
    );
    assert!(!packed.log.lines().any(|l| l.ends_with("\tours")), "packed unexpectedly compiled by arm64 backend:\n{}", packed.log);
    let packed_out = run(&packed.out);
    assert!(packed_out.status.success(), "dbg_packed failed: {}", stderr(&packed_out));
    assert_eq!(stdout(&packed_out), "debug result 123\n");

    let zero_extra = vec![
        "-C".to_string(),
        "debuginfo=0".to_string(),
        "-C".to_string(),
        "split-debuginfo=unpacked".to_string(),
    ];
    let zero = compile(&temp.0, "dev_unpacked_zero", "dev.rs", &zero_extra, true);
    all_ours(&zero.log, "dev.rs unpacked without debug info");
    let zero_out = run(&zero.out);
    assert!(zero_out.status.success(), "dev_unpacked_zero failed: {}", stderr(&zero_out));
    assert_eq!(stdout(&zero_out), include_str!("fixtures/dev.out"), "log:\n{}", zero.log);
}

#[test]
fn baseline_scalar_features_stay_on_arm64() {
    let temp = Temp::new("features");
    let built = compile(&temp.0, "features", "target_feature_baseline.rs", &[], true);
    assert!(emitted_ours(&built.log) > 0, "{}", built.log);
    assert!(built.log.lines().all(|l| l.ends_with("\tours")), "{}", built.log);
    let output = run(&built.out);
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(stdout(&output).trim(), "baseline 121");
}

#[test]
fn extra_arm64_feature_stays_on_llvm() {
    let temp = Temp::new("nonbaseline");
    let flags = ["--crate-type=rlib".into(), "-Cembed-bitcode=no".into()];
    let built = compile(&temp.0, "nonbaseline", "target_feature_nonbaseline.rs", &flags, true);
    assert!(built.log.contains("target features on arm64-darwin"), "{}", built.log);
}

#[test]
fn target_feature_intrinsic_falls_back() {
    let temp = Temp::new("target_feature_intrinsic");
    let built = compile(&temp.0, "target_feature_intrinsic", "target_feature_intrinsic.rs", &[], true);
    assert!(
        built.log.contains("llvm.aarch64.neon.tbl1"),
        "expected the NEON intrinsic function to stay on LLVM, log:\n{}",
        built.log
    );
    let output = run(&built.out);
    assert!(output.status.success(), "target_feature_intrinsic failed: {}", stderr(&output));
    let stock = compile(&temp.0, "target_feature_intrinsic_stock", "target_feature_intrinsic.rs", &[], false);
    let stock_output = run(&stock.out);
    assert!(stock_output.status.success(), "stock target_feature_intrinsic failed: {}", stderr(&stock_output));
    assert_eq!(stdout(&output), stdout(&stock_output), "log:\n{}", built.log);
}
