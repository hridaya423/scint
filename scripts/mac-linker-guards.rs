use std::env;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::Command as ProcessCommand;

fn find_executable_in_path(path: &OsStr, name: &str) -> Option<PathBuf> {
    env::split_paths(path).map(|dir| dir.join(name)).find(|candidate| {
        fs::metadata(candidate)
            .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
    })
}

fn apple_sdk_version(sdk: &Path) -> Option<String> {
    let text = fs::read_to_string(sdk.join("SDKSettings.json")).ok()?;
    let key = "\"Version\"";
    let after_key = &text[text.find(key)? + key.len()..];
    let after_colon = after_key.trim_start().strip_prefix(':')?.trim_start();
    let quoted = after_colon.strip_prefix('"')?;
    let version = &quoted[..quoted.find('"')?];
    if version.is_empty()
        || version.len() > 32
        || !version.bytes().all(|byte| byte.is_ascii_digit() || byte == b'.')
    {
        return None;
    }
    Some(version.to_string())
}

fn fast_apple_sdk_root() -> Option<PathBuf> {
    if env::var_os("SDKROOT").is_some() || env::var_os("TOOLCHAINS").is_some() {
        return None;
    }
    let parent_path = env::var_os("PATH")?;
    if find_executable_in_path(parent_path.as_os_str(), "xcrun")
        != Some(PathBuf::from("/usr/bin/xcrun"))
    {
        return None;
    }
    if find_executable_in_path(parent_path.as_os_str(), "cc")
        != Some(PathBuf::from("/usr/bin/cc"))
    {
        return None;
    }
    let developer_dir = match env::var_os("DEVELOPER_DIR") {
        Some(dir) => {
            let dir = PathBuf::from(dir);
            if !dir.is_absolute() || dir == Path::new("/") {
                return None;
            }
            dir
        }
        None => {
            let dir = fs::read_link("/var/db/xcode_select_link").ok()?;
            if !dir.is_absolute() {
                return None;
            }
            dir
        }
    };
    let canonical_developer_dir = fs::canonicalize(&developer_dir).ok()?;
    if canonical_developer_dir != developer_dir || !canonical_developer_dir.is_dir() {
        return None;
    }
    let developer_dir = canonical_developer_dir;
    let (sdk, versioned) = if developer_dir.ends_with("Contents/Developer") {
        let sdk_dir = developer_dir.join("Platforms/MacOSX.platform/Developer/SDKs");
        (sdk_dir.join("MacOSX.sdk"), true)
    } else if developer_dir.ends_with("CommandLineTools") {
        (developer_dir.join("SDKs/MacOSX.sdk"), false)
    } else {
        return None;
    };
    if !fs::metadata(&sdk).is_ok_and(|meta| meta.is_dir()) {
        return None;
    }
    let sdk_canonical = fs::canonicalize(&sdk).ok()?;
    if !sdk_canonical.starts_with(&developer_dir)
        || !sdk.join("SDKSettings.json").exists()
        || !sdk.join("usr/lib/libSystem.tbd").exists()
    {
        return None;
    }
    if versioned {
        let version = apple_sdk_version(&sdk)?;
        let versioned = sdk.with_file_name(format!("MacOSX{version}.sdk"));
        if fs::canonicalize(&versioned).ok()? != sdk_canonical {
            return None;
        }
        Some(versioned)
    } else {
        Some(sdk)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Cc {
    Yes,
    No,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Lld {
    Yes,
    No,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum LinkerFlavor {
    Darwin(Cc, Lld),
    Gnu(Cc, Lld),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Os {
    MacOs,
    Linux,
}

#[derive(Default)]
struct FakeFeatures {
    enabled: Vec<String>,
    disabled: Vec<String>,
}

#[derive(Default)]
struct FakeCg {
    linker: Option<PathBuf>,
    linker_flavor: Option<LinkerFlavor>,
    linker_features: FakeFeatures,
    link_args: Vec<String>,
}

struct FakeTarget {
    linker: Option<PathBuf>,
    os: Os,
    arch: &'static str,
    link_env: Vec<(String, String)>,
}

impl Default for FakeTarget {
    fn default() -> Self {
        Self { linker: None, os: Os::MacOs, arch: "aarch64", link_env: Vec::new() }
    }
}

#[derive(Default)]
struct FakeOpts {
    cg: FakeCg,
}

struct FakeSession {
    opts: FakeOpts,
    target: FakeTarget,
    host_arch: &'static str,
    crt_static: bool,
}

impl Default for FakeSession {
    fn default() -> Self {
        Self {
            opts: FakeOpts::default(),
            target: FakeTarget::default(),
            host_arch: "aarch64",
            crt_static: false,
        }
    }
}

#[derive(Clone, Default)]
struct FakeCommand {
    program: OsString,
    args: Vec<OsString>,
    env: Vec<(OsString, OsString)>,
    exec_program: Option<OsString>,
    exec_args: Option<Vec<OsString>>,
}

impl FakeCommand {
    fn new(program: &str) -> Self {
        Self { program: OsString::from(program), ..Self::default() }
    }

    fn get_args(&self) -> &[OsString] {
        &self.args
    }

    fn get_env(&self, key: &OsStr) -> Option<&OsStr> {
        self.env.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v.as_os_str())
    }

    fn set_exec_program(&mut self, program: OsString) {
        self.exec_program = Some(program);
    }

    fn set_exec_args(&mut self, args: Vec<OsString>) {
        self.exec_args = Some(args);
    }

    fn command(&self) -> (&OsStr, &[OsString]) {
        (self.program.as_os_str(), &self.args)
    }

    fn command_for_exec(&self) -> (&OsStr, &[OsString]) {
        (
            self.exec_program.as_deref().unwrap_or(self.program.as_os_str()),
            self.exec_args.as_deref().unwrap_or(&self.args),
        )
    }

    fn take_args(&mut self) -> Vec<OsString> {
        self.exec_args = None;
        std::mem::take(&mut self.args)
    }
}

trait FakeLinker {
    fn cmd(&mut self) -> &mut FakeCommand;
}

struct TestLinker {
    command: FakeCommand,
}

impl FakeLinker for TestLinker {
    fn cmd(&mut self) -> &mut FakeCommand {
        &mut self.command
    }
}

fn fast_apple_cc_program(
    sess: &FakeSession,
    cmd: &FakeCommand,
    linker_path: &Path,
    flavor: LinkerFlavor,
) -> Option<PathBuf> {
    if !matches!(flavor, LinkerFlavor::Darwin(Cc::Yes, Lld::No))
        || linker_path != Path::new("cc")
        || sess.opts.cg.linker.is_some()
        || sess.opts.cg.linker_flavor.is_some()
        || !sess.opts.cg.linker_features.enabled.is_empty()
        || !sess.opts.cg.linker_features.disabled.is_empty()
        || sess.target.linker.is_some()
        || sess.target.os != Os::MacOs
        || sess.target.arch != sess.host_arch
        || !sess.target.link_env.is_empty()
        || env::var_os("TOOLCHAINS").is_some()
    {
        return None;
    }

    let sdkroot = Path::new(cmd.get_env(OsStr::new("SDKROOT"))?);
    if !sdkroot.is_absolute() || !sdkroot.is_dir() {
        return None;
    }
    let link_path = cmd.get_env(OsStr::new("PATH"))?;
    if find_executable_in_path(link_path, "cc") != Some(PathBuf::from("/usr/bin/cc")) {
        return None;
    }
    let parent_path = env::var_os("PATH")?;
    if find_executable_in_path(parent_path.as_os_str(), "xcrun")
        != Some(PathBuf::from("/usr/bin/xcrun"))
    {
        return None;
    }

    let developer_dir = match env::var_os("DEVELOPER_DIR") {
        Some(dir) => {
            let dir = PathBuf::from(dir);
            if !dir.is_absolute() || dir == Path::new("/") {
                return None;
            }
            dir
        }
        None => {
            let dir = fs::read_link("/var/db/xcode_select_link").ok()?;
            if !dir.is_absolute() {
                return None;
            }
            dir
        }
    };
    let developer_dir = fs::canonicalize(developer_dir).ok()?;
    if !developer_dir.is_dir() {
        return None;
    }
    let clang = if developer_dir.ends_with("Contents/Developer") {
        developer_dir.join("Toolchains/XcodeDefault.xctoolchain/usr/bin/clang")
    } else if developer_dir.ends_with("CommandLineTools") {
        developer_dir.join("usr/bin/clang")
    } else {
        return None;
    };
    let clang = fs::canonicalize(clang).ok()?;
    if !clang.starts_with(&developer_dir) {
        return None;
    }
    let metadata = fs::metadata(&clang).ok()?;
    if !metadata.is_file() || metadata.permissions().mode() & 0o111 == 0 {
        return None;
    }
    Some(clang)
}

fn dir_may_shadow_apple_system_lib(dir: &Path) -> bool {
    const NAMES: &[&str] = &[
        "libSystem.tbd",
        "libSystem.B.tbd",
        "libSystem.dylib",
        "libSystem.a",
        "libc.tbd",
        "libc.dylib",
        "libc.a",
        "libc.so",
        "libm.tbd",
        "libm.dylib",
        "libm.a",
        "libm.so",
    ];
    NAMES.iter().any(|name| fs::symlink_metadata(dir.join(name)).is_ok())
}

fn apple_system_lib_exec_args(command: &FakeCommand) -> Option<Vec<OsString>> {
    let args = command.get_args();
    let is_arg = |arg: &OsString, expected: &str| arg.as_os_str() == OsStr::new(expected);
    if args
        .windows(3)
        .filter(|window| {
            is_arg(&window[0], "-lSystem") && is_arg(&window[1], "-lc") && is_arg(&window[2], "-lm")
        })
        .count()
        != 1
    {
        return None;
    }
    if args
        .iter()
        .filter(|arg| is_arg(arg, "-lSystem") || is_arg(arg, "-lc") || is_arg(arg, "-lm"))
        .count()
        != 3
    {
        return None;
    }
    if env::var_os("LIBRARY_PATH").is_some() {
        return None;
    }

    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if is_arg(arg, "-L") {
            let dir = iter.next()?;
            if dir_may_shadow_apple_system_lib(Path::new(dir)) {
                return None;
            }
        } else if let Some(text) = arg.to_str() {
            if let Some(dir) = text.strip_prefix("-L") {
                if !dir.is_empty() && dir_may_shadow_apple_system_lib(Path::new(dir)) {
                    return None;
                }
            }
            if text.starts_with("-Wl,")
                && (text.contains("-L")
                    || text.contains("-lSystem")
                    || text.contains("-lc")
                    || text.contains("-lm"))
            {
                return None;
            }
        }
    }

    let sdkroot = Path::new(command.get_env(OsStr::new("SDKROOT"))?);
    if !sdkroot.is_absolute() {
        return None;
    }
    let lib_dir = sdkroot.join("usr/lib");
    let system = fs::canonicalize(lib_dir.join("libSystem.tbd")).ok()?;
    let c = fs::canonicalize(lib_dir.join("libc.tbd")).ok()?;
    let m = fs::canonicalize(lib_dir.join("libm.tbd")).ok()?;
    if system != c || system != m || !system.is_file() {
        return None;
    }

    Some(
        args.iter()
            .filter(|arg| !is_arg(arg, "-lc") && !is_arg(arg, "-lm"))
            .cloned()
            .collect(),
    )
}

fn maybe_dedup_apple_system_libs(
    cmd: &mut dyn FakeLinker,
    sess: &FakeSession,
    flavor: LinkerFlavor,
    _crate_type: &str,
) {
    if !matches!(flavor, LinkerFlavor::Darwin(Cc::Yes, Lld::No))
        || sess.target.os != Os::MacOs
        || sess.target.arch != sess.host_arch
        || sess.crt_static
        || sess.opts.cg.linker.is_some()
        || sess.opts.cg.linker_flavor.is_some()
        || !sess.opts.cg.link_args.is_empty()
        || !sess.opts.cg.linker_features.enabled.is_empty()
        || !sess.opts.cg.linker_features.disabled.is_empty()
        || sess.target.linker.is_some()
        || !sess.target.link_env.is_empty()
        || env::var_os("TOOLCHAINS").is_some()
    {
        return;
    }
    let command = cmd.cmd();
    if let Some(exec_args) = apple_system_lib_exec_args(command) {
        command.set_exec_args(exec_args);
    }
}

fn base_args() -> Vec<OsString> {
    [
        "/tmp/a.o",
        "-lSystem",
        "-lc",
        "-lm",
        "-arch",
        "arm64",
        "-L",
        "/tmp/no-such-dir",
        "-o",
        "/tmp/out",
        "-Wl,-dead_strip",
        "-nodefaultlibs",
    ]
    .iter()
    .map(OsString::from)
    .collect()
}

fn cmd_with(args: Vec<OsString>, sdkroot: &Path) -> FakeCommand {
    let mut cmd = FakeCommand::new("cc");
    cmd.args = args;
    cmd.env = vec![
        ("SDKROOT".into(), sdkroot.as_os_str().to_owned()),
        ("PATH".into(), OsString::from("/usr/bin:/bin")),
    ];
    cmd
}

fn xcrun_sdk(developer_dir: Option<&str>) -> String {
    let mut cmd = ProcessCommand::new("/usr/bin/xcrun");
    cmd.args(["--sdk", "macosx", "--show-sdk-path"]);
    if let Some(dir) = developer_dir {
        cmd.env("DEVELOPER_DIR", dir);
    }
    let out = cmd.output().unwrap();
    assert!(out.status.success());
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

fn xcrun_find_clang(developer_dir: Option<&str>) -> Option<PathBuf> {
    let mut cmd = ProcessCommand::new("/usr/bin/xcrun");
    cmd.args(["--find", "clang"]);
    if let Some(dir) = developer_dir {
        cmd.env("DEVELOPER_DIR", dir);
    }
    let out = cmd.output().ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8(out.stdout).ok()?;
    fs::canonicalize(text.trim()).ok()
}

fn save_env(key: &str) -> Option<OsString> {
    env::var_os(key)
}

fn restore_env(key: &str, value: Option<OsString>) {
    match value {
        Some(value) => env::set_var(key, value),
        None => env::remove_var(key),
    }
}

fn main() {
    let saved_developer = save_env("DEVELOPER_DIR");
    let saved_toolchains = save_env("TOOLCHAINS");
    let saved_sdkroot = save_env("SDKROOT");
    let saved_library_path = save_env("LIBRARY_PATH");
    let saved_path = save_env("PATH");
    env::remove_var("DEVELOPER_DIR");
    env::remove_var("TOOLCHAINS");
    env::remove_var("SDKROOT");
    env::remove_var("LIBRARY_PATH");
    let clean_path = OsString::from("/usr/bin:/bin:/usr/sbin:/sbin");
    env::set_var("PATH", &clean_path);

    let mut failures = 0usize;
    let mut check = |name: &str, ok: bool| {
        if !ok {
            failures += 1;
        }
        println!("{} {}", if ok { "PASS" } else { "FAIL" }, name);
    };

    // Default active developer directory matches xcrun's path exactly.
    let original_sdk = fast_apple_sdk_root();
    let expected = xcrun_sdk(None);
    check(
        "default fast SDK path equals xcrun",
        original_sdk.as_ref().map(|p| p.to_str().unwrap()) == Some(expected.as_str()),
    );
    println!("  fast={:?} xcrun={}", original_sdk, expected);

    // CommandLineTools layout matches xcrun's generic SDK path exactly.
    if Path::new("/Library/Developer/CommandLineTools").is_dir() {
        env::set_var("DEVELOPER_DIR", "/Library/Developer/CommandLineTools");
        let clt = fast_apple_sdk_root();
        let expected_clt = xcrun_sdk(Some("/Library/Developer/CommandLineTools"));
        check(
            "CLT fast SDK path equals xcrun",
            clt.as_ref().map(|p| p.to_str().unwrap()) == Some(expected_clt.as_str()),
        );
        println!("  clt={:?} xcrun={}", clt, expected_clt);
        if let Some(clt_sdk) = clt.clone() {
            let args = base_args();
            let command = cmd_with(args.clone(), &clt_sdk);
            let exec = apple_system_lib_exec_args(&command);
            check(
                "dedup strips only -lc and -lm under CLT SDK",
                exec == Some(
                    args.iter()
                        .filter(|a| a.as_os_str() != "-lc" && a.as_os_str() != "-lm")
                        .cloned()
                        .collect(),
                ),
            );
        }
        env::remove_var("DEVELOPER_DIR");
    }

    // Guard rejection cases.
    env::set_var("TOOLCHAINS", "com.apple.dt.toolchain.XcodeDefault");
    check("TOOLCHAINS rejects SDK fast path", fast_apple_sdk_root().is_none());
    env::remove_var("TOOLCHAINS");
    env::set_var("SDKROOT", "/Library/Developer/CommandLineTools/SDKs/MacOSX.sdk");
    check("SDKROOT rejects SDK fast path", fast_apple_sdk_root().is_none());
    env::remove_var("SDKROOT");

    let path = env::var_os("PATH").unwrap();
    let fake_dir = fs::canonicalize(env::temp_dir())
        .unwrap()
        .join(format!("scint-guard-test-{}", std::process::id()));
    let _ = fs::remove_dir_all(&fake_dir);
    fs::create_dir_all(&fake_dir).unwrap();
    let fake_xcrun = fake_dir.join("xcrun");
    fs::write(&fake_xcrun, "#!/bin/sh\n").unwrap();
    fs::set_permissions(&fake_xcrun, fs::Permissions::from_mode(0o755)).unwrap();
    let mut shadow_path = OsString::from(fake_dir.as_os_str());
    shadow_path.push(":");
    shadow_path.push(&path);
    env::set_var("PATH", &shadow_path);
    check("shadow xcrun rejects SDK fast path", fast_apple_sdk_root().is_none());
    env::set_var("PATH", &path);
    fs::remove_file(&fake_xcrun).unwrap();
    let fake_cc = fake_dir.join("cc");
    fs::write(&fake_cc, "#!/bin/sh\n").unwrap();
    fs::set_permissions(&fake_cc, fs::Permissions::from_mode(0o755)).unwrap();
    env::set_var("PATH", &shadow_path);
    check("shadow cc rejects SDK fast path", fast_apple_sdk_root().is_none());
    env::set_var("PATH", &path);
    fs::remove_file(&fake_cc).unwrap();
    env::set_var("DEVELOPER_DIR", "/tmp/not-a-developer-dir");
    check("unknown DEVELOPER_DIR rejects SDK fast path", fast_apple_sdk_root().is_none());
    env::set_var("DEVELOPER_DIR", "/");
    check("root DEVELOPER_DIR rejects SDK fast path", fast_apple_sdk_root().is_none());
    env::set_var("DEVELOPER_DIR", "relative/Developer");
    check("relative DEVELOPER_DIR rejects SDK fast path", fast_apple_sdk_root().is_none());
    env::remove_var("DEVELOPER_DIR");

    // Fake Xcode layout: exact versioned alias selected; malformed metadata falls back.
    let fake_dev = fake_dir.join("Fake.app/Contents/Developer");
    let fake_sdks = fake_dev.join("Platforms/MacOSX.platform/Developer/SDKs");
    let fake_sdk = fake_sdks.join("MacOSX.sdk");
    fs::create_dir_all(fake_sdk.join("usr/lib")).unwrap();
    fs::write(fake_sdk.join("SDKSettings.json"), "{\"Version\":\"99.5\"}").unwrap();
    fs::write(fake_sdk.join("usr/lib/libSystem.tbd"), "").unwrap();
    symlink("MacOSX.sdk", fake_sdks.join("MacOSX99.5.sdk")).unwrap();
    env::set_var("DEVELOPER_DIR", &fake_dev);
    let fake = fast_apple_sdk_root();
    check(
        "fake Xcode layout selects versioned SDK alias",
        fake == Some(fake_sdks.join("MacOSX99.5.sdk")),
    );
    fs::write(fake_sdk.join("SDKSettings.json"), "{\"Version\":\"bad/../\"}").unwrap();
    check("malformed SDK version falls back", fast_apple_sdk_root().is_none());
    fs::write(fake_sdk.join("SDKSettings.json"), "{\"Version\":\"99.5\"}").unwrap();
    fs::remove_file(fake_sdks.join("MacOSX99.5.sdk")).unwrap();
    symlink("/tmp", fake_sdks.join("MacOSX99.5.sdk")).unwrap();
    check("mismatched versioned alias falls back", fast_apple_sdk_root().is_none());
    env::remove_var("DEVELOPER_DIR");

    // Library dedup guards need a real canonical alias SDK.
    let real_sdk = original_sdk.clone().expect("default SDK");
    let base = base_args();
    let command = cmd_with(base.clone(), &real_sdk);
    check(
        "default args under real SDK dedup",
        apple_system_lib_exec_args(&command).is_some(),
    );

    let mut extra_lc = base.clone();
    extra_lc.insert(0, "-lc".into());
    check(
        "extra -lc rejects dedup",
        apple_system_lib_exec_args(&cmd_with(extra_lc, &real_sdk)).is_none(),
    );
    let mut reversed = base.clone();
    reversed[1] = "-lc".into();
    reversed[2] = "-lm".into();
    reversed[3] = "-lSystem".into();
    check(
        "nonconsecutive default libs reject dedup",
        apple_system_lib_exec_args(&cmd_with(reversed, &real_sdk)).is_none(),
    );
    let mut missing_system = base.clone();
    missing_system.remove(1);
    check(
        "missing -lSystem rejects dedup",
        apple_system_lib_exec_args(&cmd_with(missing_system, &real_sdk)).is_none(),
    );
    let shadow_dir = fake_dir.join("shadow");
    fs::create_dir_all(&shadow_dir).unwrap();
    fs::write(shadow_dir.join("libc.tbd"), "fake").unwrap();
    let mut shadow = base.clone();
    shadow.push(format!("-L{}", shadow_dir.display()).into());
    check(
        "attached -L libc shadow rejects dedup",
        apple_system_lib_exec_args(&cmd_with(shadow, &real_sdk)).is_none(),
    );
    let mut shadow_sep = base.clone();
    shadow_sep.push("-L".into());
    shadow_sep.push(shadow_dir.as_os_str().to_owned());
    check(
        "separate -L libc shadow rejects dedup",
        apple_system_lib_exec_args(&cmd_with(shadow_sep, &real_sdk)).is_none(),
    );
    let mut wl = base.clone();
    wl.push("-Wl,-L,tmp".into());
    check(
        "-Wl,-L rejects dedup",
        apple_system_lib_exec_args(&cmd_with(wl, &real_sdk)).is_none(),
    );
    let mut wl_lib = base.clone();
    wl_lib.push("-Wl,-lc".into());
    check(
        "-Wl,-lc rejects dedup",
        apple_system_lib_exec_args(&cmd_with(wl_lib, &real_sdk)).is_none(),
    );
    let mut no_sdk = cmd_with(base.clone(), &real_sdk);
    no_sdk.env.clear();
    check(
        "missing SDKROOT rejects dedup",
        apple_system_lib_exec_args(&no_sdk).is_none(),
    );
    let relative_sdk = FakeCommand {
        args: base.clone(),
        env: vec![("SDKROOT".into(), "relative/sdk".into())],
        ..FakeCommand::default()
    };
    check(
        "relative SDKROOT rejects dedup",
        apple_system_lib_exec_args(&relative_sdk).is_none(),
    );
    env::set_var("LIBRARY_PATH", "/tmp");
    check(
        "LIBRARY_PATH rejects dedup",
        apple_system_lib_exec_args(&command).is_none(),
    );
    env::remove_var("LIBRARY_PATH");

    let fake_sdk_lib = fake_dir.join("separate-sdk/usr/lib");
    fs::create_dir_all(&fake_sdk_lib).unwrap();
    fs::write(fake_sdk_lib.join("libSystem.tbd"), "system").unwrap();
    fs::write(fake_sdk_lib.join("libc.tbd"), "different").unwrap();
    symlink("libSystem.tbd", fake_sdk_lib.join("libm.tbd")).unwrap();
    check(
        "distinct libc file rejects dedup",
        apple_system_lib_exec_args(&cmd_with(base.clone(), &fake_dir.join("separate-sdk"))).is_none(),
    );

    // Guarded direct clang execution: positive layouts and every fallback.
    let flavor = LinkerFlavor::Darwin(Cc::Yes, Lld::No);
    let cc_cmd = cmd_with(base.clone(), &real_sdk);
    let cc_sess = FakeSession::default();
    let fast_clang = fast_apple_cc_program(&cc_sess, &cc_cmd, Path::new("cc"), flavor);
    let xcrun_clang = xcrun_find_clang(None);
    check(
        "default cc fast path selects xcrun clang",
        fast_clang.is_some() && fast_clang == xcrun_clang,
    );
    println!("  clang={:?} xcrun={:?}", fast_clang, xcrun_clang);

    if Path::new("/Library/Developer/CommandLineTools").is_dir() {
        env::set_var("DEVELOPER_DIR", "/Library/Developer/CommandLineTools");
        let clt_clang = fast_apple_cc_program(&cc_sess, &cc_cmd, Path::new("cc"), flavor);
        let xcrun_clt_clang = xcrun_find_clang(Some("/Library/Developer/CommandLineTools"));
        check(
            "CLT cc fast path selects xcrun clang",
            clt_clang.is_some() && clt_clang == xcrun_clt_clang,
        );
        println!("  clt clang={:?} xcrun={:?}", clt_clang, xcrun_clt_clang);
        env::remove_var("DEVELOPER_DIR");
    }

    let fake_xcode_clang =
        fake_dir.join("Fast.app/Contents/Developer/Toolchains/XcodeDefault.xctoolchain/usr/bin/clang");
    fs::create_dir_all(fake_xcode_clang.parent().unwrap()).unwrap();
    fs::write(&fake_xcode_clang, "#!/bin/sh\n").unwrap();
    fs::set_permissions(&fake_xcode_clang, fs::Permissions::from_mode(0o755)).unwrap();
    env::set_var("DEVELOPER_DIR", fake_dir.join("Fast.app/Contents/Developer"));
    check(
        "fake Xcode layout selects clang",
        fast_apple_cc_program(&cc_sess, &cc_cmd, Path::new("cc"), flavor)
            == Some(fs::canonicalize(&fake_xcode_clang).unwrap()),
    );
    env::remove_var("DEVELOPER_DIR");

    let fake_clt_clang = fake_dir.join("CommandLineTools/usr/bin/clang");
    fs::create_dir_all(fake_clt_clang.parent().unwrap()).unwrap();
    fs::write(&fake_clt_clang, "#!/bin/sh\n").unwrap();
    fs::set_permissions(&fake_clt_clang, fs::Permissions::from_mode(0o755)).unwrap();
    env::set_var("DEVELOPER_DIR", fake_dir.join("CommandLineTools"));
    check(
        "fake CLT layout selects clang",
        fast_apple_cc_program(&cc_sess, &cc_cmd, Path::new("cc"), flavor)
            == Some(fs::canonicalize(&fake_clt_clang).unwrap()),
    );
    env::remove_var("DEVELOPER_DIR");

    check(
        "wrong flavor rejects cc fast path",
        fast_apple_cc_program(
            &cc_sess,
            &cc_cmd,
            Path::new("cc"),
            LinkerFlavor::Darwin(Cc::No, Lld::No),
        )
        .is_none()
            && fast_apple_cc_program(
                &cc_sess,
                &cc_cmd,
                Path::new("cc"),
                LinkerFlavor::Darwin(Cc::Yes, Lld::Yes),
            )
            .is_none()
            && fast_apple_cc_program(
                &cc_sess,
                &cc_cmd,
                Path::new("cc"),
                LinkerFlavor::Gnu(Cc::Yes, Lld::No),
            )
            .is_none(),
    );
    check(
        "non-cc linker path rejects cc fast path",
        fast_apple_cc_program(&cc_sess, &cc_cmd, Path::new("/usr/bin/cc"), flavor).is_none(),
    );

    let mut sess = FakeSession::default();
    sess.opts.cg.linker = Some(PathBuf::from("cc"));
    check(
        "-C linker rejects cc fast path",
        fast_apple_cc_program(&sess, &cc_cmd, Path::new("cc"), flavor).is_none(),
    );
    let mut sess = FakeSession::default();
    sess.opts.cg.linker_flavor = Some(flavor);
    check(
        "-C linker-flavor rejects cc fast path",
        fast_apple_cc_program(&sess, &cc_cmd, Path::new("cc"), flavor).is_none(),
    );
    let mut sess = FakeSession::default();
    sess.opts.cg.linker_features.enabled.push("x".into());
    check(
        "enabled linker feature rejects cc fast path",
        fast_apple_cc_program(&sess, &cc_cmd, Path::new("cc"), flavor).is_none(),
    );
    let mut sess = FakeSession::default();
    sess.opts.cg.linker_features.disabled.push("x".into());
    check(
        "disabled linker feature rejects cc fast path",
        fast_apple_cc_program(&sess, &cc_cmd, Path::new("cc"), flavor).is_none(),
    );
    let mut sess = FakeSession::default();
    sess.target.linker = Some(PathBuf::from("cc"));
    check(
        "target linker rejects cc fast path",
        fast_apple_cc_program(&sess, &cc_cmd, Path::new("cc"), flavor).is_none(),
    );
    let mut sess = FakeSession::default();
    sess.target.os = Os::Linux;
    check(
        "non-macOS target rejects cc fast path",
        fast_apple_cc_program(&sess, &cc_cmd, Path::new("cc"), flavor).is_none(),
    );
    let mut sess = FakeSession::default();
    sess.target.arch = "x86_64";
    check(
        "arch mismatch rejects cc fast path",
        fast_apple_cc_program(&sess, &cc_cmd, Path::new("cc"), flavor).is_none(),
    );
    let mut sess = FakeSession::default();
    sess.target.link_env.push(("FOO".into(), "bar".into()));
    check(
        "target link_env rejects cc fast path",
        fast_apple_cc_program(&sess, &cc_cmd, Path::new("cc"), flavor).is_none(),
    );
    env::set_var("TOOLCHAINS", "com.apple.dt.toolchain.XcodeDefault");
    check(
        "TOOLCHAINS rejects cc fast path",
        fast_apple_cc_program(&cc_sess, &cc_cmd, Path::new("cc"), flavor).is_none(),
    );
    env::remove_var("TOOLCHAINS");

    let mut no_sdk_cmd = FakeCommand::new("cc");
    no_sdk_cmd.env = vec![("PATH".into(), OsString::from("/usr/bin:/bin"))];
    check(
        "missing SDKROOT rejects cc fast path",
        fast_apple_cc_program(&cc_sess, &no_sdk_cmd, Path::new("cc"), flavor).is_none(),
    );
    check(
        "relative SDKROOT rejects cc fast path",
        fast_apple_cc_program(
            &cc_sess,
            &cmd_with(base.clone(), Path::new("relative/sdk")),
            Path::new("cc"),
            flavor,
        )
        .is_none(),
    );
    let not_dir = fake_dir.join("not-a-dir");
    fs::write(&not_dir, "x").unwrap();
    check(
        "non-directory SDKROOT rejects cc fast path",
        fast_apple_cc_program(
            &cc_sess,
            &cmd_with(base.clone(), &not_dir),
            Path::new("cc"),
            flavor,
        )
        .is_none(),
    );

    let shadow_cc = fake_dir.join("cc");
    fs::write(&shadow_cc, "#!/bin/sh\n").unwrap();
    fs::set_permissions(&shadow_cc, fs::Permissions::from_mode(0o755)).unwrap();
    let mut shadow_cc_cmd = cmd_with(base.clone(), &real_sdk);
    shadow_cc_cmd.env.retain(|(k, _)| k != "PATH");
    shadow_cc_cmd.env.push((
        "PATH".into(),
        OsString::from(format!("{}:/usr/bin:/bin", fake_dir.display())),
    ));
    check(
        "child PATH shadow cc rejects cc fast path",
        fast_apple_cc_program(&cc_sess, &shadow_cc_cmd, Path::new("cc"), flavor).is_none(),
    );
    fs::remove_file(&shadow_cc).unwrap();

    let shadow_xcrun = fake_dir.join("xcrun");
    fs::write(&shadow_xcrun, "#!/bin/sh\n").unwrap();
    fs::set_permissions(&shadow_xcrun, fs::Permissions::from_mode(0o755)).unwrap();
    env::set_var(
        "PATH",
        OsString::from(format!("{}:/usr/bin:/bin", fake_dir.display())),
    );
    check(
        "parent PATH shadow xcrun rejects cc fast path",
        fast_apple_cc_program(&cc_sess, &cc_cmd, Path::new("cc"), flavor).is_none(),
    );
    env::set_var("PATH", &clean_path);
    fs::remove_file(&shadow_xcrun).unwrap();

    env::set_var("DEVELOPER_DIR", "/tmp/not-a-developer-dir");
    check(
        "unknown DEVELOPER_DIR rejects cc fast path",
        fast_apple_cc_program(&cc_sess, &cc_cmd, Path::new("cc"), flavor).is_none(),
    );
    env::set_var("DEVELOPER_DIR", "/");
    check(
        "root DEVELOPER_DIR rejects cc fast path",
        fast_apple_cc_program(&cc_sess, &cc_cmd, Path::new("cc"), flavor).is_none(),
    );
    env::set_var("DEVELOPER_DIR", "relative/Developer");
    check(
        "relative DEVELOPER_DIR rejects cc fast path",
        fast_apple_cc_program(&cc_sess, &cc_cmd, Path::new("cc"), flavor).is_none(),
    );
    env::remove_var("DEVELOPER_DIR");

    let non_exec_clang =
        fake_dir.join("NoExec.app/Contents/Developer/Toolchains/XcodeDefault.xctoolchain/usr/bin/clang");
    fs::create_dir_all(non_exec_clang.parent().unwrap()).unwrap();
    fs::write(&non_exec_clang, "#!/bin/sh\n").unwrap();
    fs::set_permissions(&non_exec_clang, fs::Permissions::from_mode(0o644)).unwrap();
    env::set_var("DEVELOPER_DIR", fake_dir.join("NoExec.app/Contents/Developer"));
    check(
        "non-executable clang rejects cc fast path",
        fast_apple_cc_program(&cc_sess, &cc_cmd, Path::new("cc"), flavor).is_none(),
    );
    env::remove_var("DEVELOPER_DIR");

    let escape_clang =
        fake_dir.join("Escape.app/Contents/Developer/Toolchains/XcodeDefault.xctoolchain/usr/bin/clang");
    fs::create_dir_all(escape_clang.parent().unwrap()).unwrap();
    symlink("/usr/bin/true", &escape_clang).unwrap();
    env::set_var("DEVELOPER_DIR", fake_dir.join("Escape.app/Contents/Developer"));
    check(
        "clang escaping developer dir rejects cc fast path",
        fast_apple_cc_program(&cc_sess, &cc_cmd, Path::new("cc"), flavor).is_none(),
    );
    env::remove_var("DEVELOPER_DIR");

    // Session-level dedup guards and visible/exec argument split.
    let mut linker = TestLinker { command: cmd_with(base.clone(), &real_sdk) };
    maybe_dedup_apple_system_libs(&mut linker, &FakeSession::default(), flavor, "bin");
    check(
        "default session dedup sets hidden exec args",
        linker.command.exec_args.is_some() && linker.command.get_args() == base.as_slice(),
    );

    let mut sess = FakeSession::default();
    sess.crt_static = true;
    let mut linker = TestLinker { command: cmd_with(base.clone(), &real_sdk) };
    maybe_dedup_apple_system_libs(&mut linker, &sess, flavor, "bin");
    check("crt-static rejects dedup", linker.command.exec_args.is_none());

    let mut sess = FakeSession::default();
    sess.opts.cg.link_args.push("-Wl,-x".into());
    let mut linker = TestLinker { command: cmd_with(base.clone(), &real_sdk) };
    maybe_dedup_apple_system_libs(&mut linker, &sess, flavor, "bin");
    check("link-args reject dedup", linker.command.exec_args.is_none());

    let mut sess = FakeSession::default();
    sess.opts.cg.linker = Some(PathBuf::from("cc"));
    let mut linker = TestLinker { command: cmd_with(base.clone(), &real_sdk) };
    maybe_dedup_apple_system_libs(&mut linker, &sess, flavor, "bin");
    check("-C linker rejects dedup", linker.command.exec_args.is_none());

    let mut sess = FakeSession::default();
    sess.opts.cg.linker_flavor = Some(flavor);
    let mut linker = TestLinker { command: cmd_with(base.clone(), &real_sdk) };
    maybe_dedup_apple_system_libs(&mut linker, &sess, flavor, "bin");
    check("-C linker-flavor rejects dedup", linker.command.exec_args.is_none());

    let mut sess = FakeSession::default();
    sess.opts.cg.linker_features.enabled.push("x".into());
    let mut linker = TestLinker { command: cmd_with(base.clone(), &real_sdk) };
    maybe_dedup_apple_system_libs(&mut linker, &sess, flavor, "bin");
    check("enabled linker feature rejects dedup", linker.command.exec_args.is_none());

    let mut sess = FakeSession::default();
    sess.opts.cg.linker_features.disabled.push("x".into());
    let mut linker = TestLinker { command: cmd_with(base.clone(), &real_sdk) };
    maybe_dedup_apple_system_libs(&mut linker, &sess, flavor, "bin");
    check("disabled linker feature rejects dedup", linker.command.exec_args.is_none());

    let mut sess = FakeSession::default();
    sess.target.linker = Some(PathBuf::from("cc"));
    let mut linker = TestLinker { command: cmd_with(base.clone(), &real_sdk) };
    maybe_dedup_apple_system_libs(&mut linker, &sess, flavor, "bin");
    check("target linker rejects dedup", linker.command.exec_args.is_none());

    let mut sess = FakeSession::default();
    sess.target.link_env.push(("FOO".into(), "bar".into()));
    let mut linker = TestLinker { command: cmd_with(base.clone(), &real_sdk) };
    maybe_dedup_apple_system_libs(&mut linker, &sess, flavor, "bin");
    check("target link_env rejects dedup", linker.command.exec_args.is_none());

    let mut sess = FakeSession::default();
    sess.target.os = Os::Linux;
    let mut linker = TestLinker { command: cmd_with(base.clone(), &real_sdk) };
    maybe_dedup_apple_system_libs(&mut linker, &sess, flavor, "bin");
    check("non-macOS target rejects dedup", linker.command.exec_args.is_none());

    let mut sess = FakeSession::default();
    sess.target.arch = "x86_64";
    let mut linker = TestLinker { command: cmd_with(base.clone(), &real_sdk) };
    maybe_dedup_apple_system_libs(&mut linker, &sess, flavor, "bin");
    check("arch mismatch rejects dedup", linker.command.exec_args.is_none());

    let mut linker = TestLinker { command: cmd_with(base.clone(), &real_sdk) };
    maybe_dedup_apple_system_libs(
        &mut linker,
        &FakeSession::default(),
        LinkerFlavor::Darwin(Cc::No, Lld::No),
        "bin",
    );
    check("wrong flavor rejects dedup", linker.command.exec_args.is_none());

    env::set_var("TOOLCHAINS", "com.apple.dt.toolchain.XcodeDefault");
    let mut linker = TestLinker { command: cmd_with(base.clone(), &real_sdk) };
    maybe_dedup_apple_system_libs(&mut linker, &FakeSession::default(), flavor, "bin");
    check("TOOLCHAINS rejects dedup", linker.command.exec_args.is_none());
    env::remove_var("TOOLCHAINS");

    let mut cmd = FakeCommand::new("cc");
    cmd.args = base.clone();
    let visible_before = cmd.command().1.to_vec();
    cmd.set_exec_program(OsString::from("/path/to/clang"));
    cmd.set_exec_args(vec![OsString::from("a.o")]);
    check(
        "visible command ignores exec program and args",
        cmd.command().0 == OsStr::new("cc") && cmd.command().1 == visible_before.as_slice(),
    );
    check(
        "exec command uses hidden program and args",
        cmd.command_for_exec().0 == OsStr::new("/path/to/clang")
            && cmd.command_for_exec().1 == [OsString::from("a.o")].as_slice(),
    );
    let taken = cmd.take_args();
    check(
        "take_args clears hidden exec args",
        taken == visible_before && cmd.exec_args.is_none() && cmd.command_for_exec().1.is_empty(),
    );

    fs::remove_dir_all(&fake_dir).unwrap();
    restore_env("DEVELOPER_DIR", saved_developer);
    restore_env("TOOLCHAINS", saved_toolchains);
    restore_env("SDKROOT", saved_sdkroot);
    restore_env("LIBRARY_PATH", saved_library_path);
    restore_env("PATH", saved_path);

    if failures == 0 {
        println!("ALL GUARD CHECKS PASSED");
    } else {
        eprintln!("{} GUARD CHECKS FAILED", failures);
        std::process::exit(1);
    }
}
