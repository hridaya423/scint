//! Keeps compiled doctests between runs of `rustdoc --test`.
//!
//! Each standalone doctest is compiled once to an object file. All objects whose compilation
//! loaded the same crates are linked into one program, which starts the doctest named by the
//! directory it is run from. The tests themselves always run. Anything that cannot be proven
//! unchanged, or cannot share a program, takes the ordinary path in `run_test`.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::fs;
use std::io::Write as _;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{FileExt, MetadataExt};
use std::os::unix::process::ExitStatusExt;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, ExitStatus, Output, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::{SystemTime, UNIX_EPOCH};

use rustc_data_structures::fx::{FxHashMap, FxHashSet};
use rustc_data_structures::memmap::Mmap;
use rustc_data_structures::owned_slice::slice_owned;
use rustc_feature::UnstableFeatures;
use rustc_metadata::creader::MetadataLoader;
use rustc_middle::ty::TyCtxt;
use rustc_span::source_map::FilePathMapping;
use rustc_span::{DUMMY_SP, FileName, RealFileName, SourceFileHash, SourceFileHashAlgorithm};
use rustc_target::spec::Target;
use serde::{Deserialize, Serialize};
use tempfile::{Builder, TempDir};

use super::{ScrapedDocTest, elf};
use crate::html::markdown::{ErrorCodes, LangString};

const FORMAT: &str = "scint-doctests-v6";
/// Jobserver handles differ on every run and do not affect what gets compiled.
const IGNORED_ENV: [&str; 3] = ["CARGO_MAKEFLAGS", "MAKEFLAGS", "MFLAGS"];
/// Variables with these prefixes can change what rustc, LLVM, GCC or the linker does.
const TOOL_PREFIXES: [&str; 14] = [
    "BINUTILS", "CARGO", "COLLECT", "GCC", "GLIBC", "LC_", "LD", "LLD", "LLVM", "MALLOC", "OHM",
    "RUST", "SCINT", "VC",
];
const TOOL_NAMES: [&str; 21] = [
    "CI",
    "CLICOLOR",
    "CLICOLOR_FORCE",
    "COLORTERM",
    "COLUMNS",
    "COMPILER_PATH",
    "CPATH",
    "FORCE_LLD_DIAGNOSTICS_CRASH",
    "HOME",
    "LANG",
    "LANGUAGE",
    "LIBRARY_PATH",
    "LPATH",
    "NO_COLOR",
    "PATH",
    "PWD",
    "SOURCE_DATE_EPOCH",
    "TEMP",
    "TERM",
    "TMP",
    "TMPDIR",
];
/// Exceptions to the prefixes: only the running tests, and crashing compilers, look at these.
const TEST_NAMES: [&str; 6] = [
    "RUST_BACKTRACE",
    "RUST_LIB_BACKTRACE",
    "RUST_LOG",
    "RUST_TEST_NOCAPTURE",
    "RUST_TEST_SHUFFLE",
    "RUST_TEST_THREADS",
];
const DIGITS: &[u8; 62] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
const INDEX_DIGITS: usize = 3;
/// The directories in the cache.
const KINDS: [&str; 10] = ["d", "e", "p", "i", "h", "l", "u", "o", "b", "x"];
const ENTRY: &str = "__scint_doctest_";

type Digest = String;

fn digest(bytes: &[u8]) -> Digest {
    hex(&SourceFileHash::new_in_memory(SourceFileHashAlgorithm::Blake3, bytes))
}

fn hex(hash: &SourceFileHash) -> Digest {
    use std::fmt::Write;
    hash.hash_bytes().iter().fold(String::new(), |mut out, byte| {
        write!(out, "{byte:02x}").unwrap();
        out
    })
}

fn unhex(text: &str) -> Option<Vec<u8>> {
    let byte = |digits: &[u8]| u8::from_str_radix(std::str::from_utf8(digits).ok()?, 16).ok();
    (!text.is_empty() && text.len() % 2 == 0)
        .then(|| text.as_bytes().chunks(2).map(byte).collect())
        .flatten()
}

/// Hashes length-prefixed fields, so moving bytes between fields changes the result.
#[derive(Default)]
struct Fields(Vec<u8>);

impl Fields {
    fn add(&mut self, field: impl AsRef<[u8]>) -> &mut Self {
        let field = field.as_ref();
        self.0.extend_from_slice(&(field.len() as u64).to_le_bytes());
        self.0.extend_from_slice(field);
        self
    }

    fn finish(&self) -> Digest {
        digest(&self.0)
    }
}

/// Identifies a file without reading it. The change time cannot be set by a program.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
struct Stamp {
    dev: u64,
    ino: u64,
    mode: u32,
    size: u64,
    mtime: (i64, i64),
    ctime: (i64, i64),
}

impl Stamp {
    fn of(path: &Path) -> Option<Self> {
        fs::metadata(path).ok().map(|meta| Self::new(&meta))
    }

    fn new(meta: &fs::Metadata) -> Self {
        Self {
            dev: meta.dev(),
            ino: meta.ino(),
            mode: meta.mode(),
            size: meta.size(),
            mtime: (meta.mtime(), meta.mtime_nsec()),
            ctime: (meta.ctime(), meta.ctime_nsec()),
        }
    }

    fn precedes(&self, time: SystemTime) -> bool {
        let changed = i128::from(self.ctime.0) * 1_000_000_000 + i128::from(self.ctime.1);
        time.duration_since(UNIX_EPOCH)
            .is_ok_and(|time| changed + 10_000_000 < time.as_nanos().cast_signed())
    }

    /// A write within the clock's granularity could leave the same stamp behind.
    fn settled(&self) -> bool {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |now| now.as_secs());
        now.cast_signed() > self.ctime.0.max(self.mtime.0) + 1
    }
}

/// Something a compilation or link observed, checked again before its result is reused.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
enum Input {
    /// A tool or system file.
    Stamp(PathBuf, Option<Stamp>),
    /// A project file.
    Content(PathBuf, Option<Digest>),
    /// The part of a library that other crates' code generation can observe.
    Interface(PathBuf, Digest),
    /// Libraries in a search directory with one of the given name prefixes, or all of them.
    Libraries(PathBuf, Vec<String>, Digest),
    /// Where a program name leads.
    Program(OsString, Option<PathBuf>),
    /// A variable that the source names.
    Variable(String, Option<OsString>),
    /// Something a procedural macro opened or looked up.
    Seen(PathBuf, Option<Stamp>),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Entry {
    status: i32,
    stderr: Vec<u8>,
    inputs: Digest,
    /// The object and the crates it was compiled against.
    object: Option<(Digest, Vec<PathBuf>)>,
    /// The library of merged doctests that the object runs.
    bundle: Option<Digest>,
    /// A procedural macro may have read something unknown, so no later run can use this.
    #[serde(skip)]
    opaque: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Linked {
    /// Every object in link order.
    objects: Vec<Digest>,
    inputs: Digest,
    program: Digest,
    /// The stored program, exactly as this left it.
    stamp: Option<Stamp>,
}

/// The doctests of a crate, as found in its source.
#[derive(Serialize, Deserialize)]
struct Extracted {
    inputs: Digest,
    crate_name: String,
    no_crate_inject: bool,
    tests: Vec<ExtractedTest>,
}

#[derive(Serialize, Deserialize)]
struct ExtractedTest {
    path: PathBuf,
    line: usize,
    langstr: String,
    text: String,
    name: String,
    global_crate_attrs: Vec<String>,
}

#[derive(Clone)]
struct Program {
    path: PathBuf,
    index: usize,
    /// Only one doctest runs this program.
    own: bool,
}

pub(super) struct Found {
    paths: Vec<PathBuf>,
    variables: Vec<String>,
    tests: Vec<ExtractedTest>,
    receipt: Option<String>,
}

type Seen = (PathBuf, Option<Stamp>);

/// What the compiler did for one doctest.
#[derive(Clone)]
pub(super) struct Compiled {
    status: i32,
    stderr: Vec<u8>,
    program: Option<Program>,
    /// The project files behind this, as they were before any doctest started.
    files: Vec<Arc<Vec<Seen>>>,
}

impl Compiled {
    pub(super) fn output(&self) -> Output {
        Output {
            status: ExitStatus::from_raw(self.status),
            stdout: Vec::new(),
            stderr: self.stderr.clone(),
        }
    }

    pub(super) fn has_program(&self) -> bool {
        self.program.is_some()
    }

    /// Puts the program in a new directory with the usual name. Its last characters select the
    /// doctest, so neither the arguments nor the environment differ from an ordinary run.
    pub(super) fn place(&self, name: &str) -> Option<(TempDir, PathBuf)> {
        let program = self.program.as_ref()?;
        let base = DIGITS.len();
        let suffix: String = (0..INDEX_DIGITS)
            .rev()
            .map(|digit| char::from(DIGITS[program.index / base.pow(digit as u32) % base]))
            .collect();
        let dir =
            Builder::new().prefix("rustdoctest").rand_bytes(3).suffix(&suffix).tempdir().ok()?;
        let path = dir.path().join(name);
        // The thread of the doctest then removes its program, rather than one thread all of them.
        let place = if program.own { fs::rename } else { fs::hard_link };
        place(&program.path, &path).ok()?;
        Some((dir, path))
    }
}

/// A standalone doctest that this run may execute.
pub(super) struct Request {
    pub(super) name: String,
    pub(super) ignored: bool,
    pub(super) args: Vec<String>,
    pub(super) env: Vec<(String, OsString)>,
    pub(super) code: String,
    /// Compiled for its result only.
    pub(super) no_program: bool,
}

pub(super) struct Settings {
    pub(super) dir: PathBuf,
    pub(super) rustc: PathBuf,
    pub(super) args_file: PathBuf,
    pub(super) sysroot: PathBuf,
    pub(super) target: Target,
    pub(super) target_args: Vec<String>,
    pub(super) externs: Vec<(String, PathBuf)>,
    pub(super) search: Vec<PathBuf>,
    pub(super) native_search: Vec<PathBuf>,
    pub(super) linker: OsString,
}

pub(crate) struct Cache {
    settings: Settings,
    started: SystemTime,
    cwd: PathBuf,
    base: Digest,
    known: Mutex<FxHashMap<Input, bool>>,
    sets: Mutex<FxHashMap<Digest, bool>>,
    requests: Mutex<Vec<Request>>,
    digests: Mutex<FxHashMap<(PathBuf, Stamp), Option<Digest>>>,
    interfaces: Mutex<FxHashMap<(PathBuf, Stamp), Option<Digest>>>,
    stamps: Mutex<BTreeMap<PathBuf, (Stamp, Digest)>>,
    new_stamps: AtomicUsize,
    stored: AtomicUsize,
    linker_inputs: OnceLock<Option<Vec<Input>>>,
    results: OnceLock<FxHashMap<Digest, Compiled>>,
    /// Doctests that get compiled when their turn comes.
    pending: OnceLock<FxHashMap<Digest, Request>>,
    /// Whether doctests may have changed files since they were looked at.
    doctests_ran: AtomicBool,
    /// Holds the programs that this run links into test directories.
    programs: Mutex<Option<TempDir>>,
    /// Copies programs into the cache while the doctests run.
    saving: Mutex<Vec<JoinHandle<Option<()>>>>,
}

impl Cache {
    pub(super) fn new(settings: Settings) -> Option<Self> {
        let started = SystemTime::now();
        let cwd = std::env::current_dir().ok()?;
        let args = fs::read(&settings.args_file).ok()?;
        // A response file or plugin can lead to inputs that nothing here would check.
        let text = String::from_utf8(args.clone()).ok()?;
        if text.lines().any(|line| {
            line.starts_with('@')
                || line.starts_with("-C")
                    && ["@", "lto", "plugin", "save-temps", "profile", "script", "prefer-dynamic"]
                        .iter()
                        .any(|word| line.contains(word))
        }) {
            return None;
        }
        // A doctest may remove the directories, and nothing may bring them back after that.
        for kind in KINDS {
            fs::create_dir_all(settings.dir.join(kind)).ok()?;
        }
        let mut env: Vec<_> = std::env::vars_os()
            .filter(|(name, _)| !IGNORED_ENV.iter().any(|ignored| name == ignored))
            .collect();
        env.sort();
        // Other variables only matter to a compilation that names them.
        env.retain(|(name, _)| name.to_str().is_none_or(read_by_tools));
        let mut fields = Fields::default();
        fields.add(FORMAT).add(rustc_interface::util::rustc_version_str().unwrap_or_default());
        fields.add(settings.rustc.as_os_str().as_bytes()).add(cwd.as_os_str().as_bytes());
        fields.add(&args);
        for arg in &settings.target_args {
            fields.add(arg);
        }
        for (name, value) in &env {
            fields.add(name.as_bytes()).add(value.as_bytes());
        }
        // The toolchain is one input: replacing any part of it starts over.
        for path in toolchain_files(&settings) {
            fields.add(path.as_os_str().as_bytes()).add(format!("{:?}", Stamp::of(&path)?));
        }
        let stamps = fs::read(settings.dir.join("stamps"))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Some(Self {
            base: fields.finish(),
            settings,
            started,
            cwd,
            known: Mutex::default(),
            sets: Mutex::default(),
            requests: Mutex::default(),
            digests: Mutex::default(),
            interfaces: Mutex::default(),
            stamps: Mutex::new(stamps),
            new_stamps: AtomicUsize::new(0),
            stored: AtomicUsize::new(0),
            linker_inputs: OnceLock::new(),
            results: OnceLock::new(),
            pending: OnceLock::new(),
            doctests_ran: AtomicBool::new(false),
            programs: Mutex::new(None),
            saving: Mutex::default(),
        })
    }

    fn key(&self, args: &[String], env: &[(String, OsString)], code: &str) -> Digest {
        let mut fields = Fields::default();
        fields.add(&self.base).add(args.len().to_le_bytes());
        for arg in args {
            fields.add(arg);
        }
        for (name, value) in env {
            fields.add(name).add(value.as_bytes());
        }
        fields.add(code).finish()
    }

    /// The result `prepare` found or produced for this command, or a new one. A doctest that ran
    /// since `prepare` may have changed what the compiler would read now.
    pub(super) fn get(
        &self,
        args: &[String],
        env: &[(String, OsString)],
        code: &str,
    ) -> Option<Compiled> {
        let key = self.key(args, env, code);
        if let Some(request) = self.pending.get().and_then(|pending| pending.get(&key)) {
            let own = self.program_dir()?.join(&key);
            let entry = self.compile(&key, request, Some(&own))?;
            let program = own.exists().then_some(Program { path: own, index: 0, own: true });
            // Only the ordinary path can say why there is no program.
            if program.is_none() && entry.status == 0 && !request.no_program {
                return None;
            }
            let (status, stderr) = (entry.status, entry.stderr);
            return Some(Compiled { status, stderr, program, files: Vec::new() });
        }
        let compiled = self.results.get()?.get(&key)?;
        let mut files = compiled.files.iter().flat_map(|files| files.iter());
        files.all(|(path, stamp)| Stamp::of(path) == *stamp).then(|| compiled.clone())
    }

    /// Looks at every file again if a merged program has run.
    fn look_again(&self) {
        if self.doctests_ran.swap(false, Ordering::Relaxed) {
            self.known.lock().unwrap().clear();
            self.sets.lock().unwrap().clear();
        }
    }

    /// Identifies the extraction by the whole command line, except for what only libtest reads.
    fn extraction_key(&self) -> Option<Digest> {
        let mut fields = Fields::default();
        fields.add("extraction").add(&self.base);
        let mut args = std::env::args_os().skip(1);
        while let Some(arg) = args.next() {
            if arg == "--test-args" {
                args.next();
            } else if arg.as_bytes().starts_with(b"@") || arg == "--remap-path-prefix" {
                return None;
            } else if !arg.as_bytes().starts_with(b"--test-args=") {
                fields.add(arg.as_bytes());
            }
        }
        Some(fields.finish())
    }

    /// Returns the crate's name, whether it opted out of `extern crate`, and its doctests.
    pub(super) fn extracted(&self) -> Option<(String, bool, Vec<ScrapedDocTest>)> {
        let path = self.path("d", &self.extraction_key()?);
        let stored: Extracted = serde_json::from_slice(&fs::read(&path).ok()?).ok()?;
        if !self.inputs_hold(&stored.inputs) {
            return None;
        }
        touch(&path);
        let codes = ErrorCodes::from(UnstableFeatures::from_environment(None).is_nightly_build());
        let tests = stored.tests.into_iter().map(|test| ScrapedDocTest {
            filename: FileName::Real(
                FilePathMapping::empty().to_real_filename(&RealFileName::empty(), test.path),
            ),
            line: test.line,
            langstr: LangString::parse_original(&test.langstr, codes),
            text: test.text,
            name: test.name,
            span: DUMMY_SP,
            code_mappings: Vec::new(),
            global_crate_attrs: test.global_crate_attrs,
        });
        Some((stored.crate_name, stored.no_crate_inject, tests.collect()))
    }

    pub(super) fn describe(&self, tcx: TyCtxt<'_>, tests: &[ScrapedDocTest]) -> Option<Found> {
        let tests = tests
            .iter()
            .map(|test| {
                let FileName::Real(_) = &test.filename else { return None };
                Some(ExtractedTest {
                    path: test.path(),
                    line: test.line,
                    langstr: test.langstr.original.clone(),
                    text: test.text.clone(),
                    name: test.name.clone(),
                    global_crate_attrs: test.global_crate_attrs.clone(),
                })
            })
            .collect::<Option<Vec<_>>>()?;
        let files = tcx.sess.source_map().files();
        #[allow(rustc::potential_query_instability)]
        let mut variables: Vec<String> =
            tcx.sess.env_depinfo.borrow().iter().map(|(name, _)| name.to_string()).collect();
        variables.sort();
        let mut paths: Vec<PathBuf> = files
            .iter()
            .filter(|file| file.is_real_file() && !file.is_imported())
            .map(|file| PathBuf::from(file.name.prefer_local_unconditionally().to_string()))
            .collect();
        #[allow(rustc::potential_query_instability)]
        paths.extend(tcx.sess.file_depinfo.borrow().iter().map(|(path, _)| path.as_str().into()));
        for &krate in tcx.crates(()) {
            let source = tcx.used_crate_source(krate);
            paths.extend(
                [&source.dylib, &source.rlib, &source.rmeta].into_iter().flatten().cloned(),
            );
        }
        let sess = tcx.sess;
        let receipt = if sess.proc_macro_observed_foreign_bytes.load(Ordering::Relaxed)
            || sess.untrackable_proc_macro_source.load(Ordering::Relaxed)
        {
            None
        } else {
            rustc_session::macro_observer::receipt()
        };
        Some(Found { paths, variables, tests, receipt })
    }

    pub(super) fn store_extracted(&self, found: Found, crate_name: &str, no_crate_inject: bool) {
        let store = || {
            let (mut inputs, crates) = self.inputs(found.paths, true, self.started, |_| false)?;
            inputs.extend(self.macro_inputs(&crates, found.receipt.as_deref(), self.started)?);
            inputs.extend(found.variables.iter().map(|name| variable(name)));
            let extracted = Extracted {
                inputs: self.store_inputs(&inputs)?,
                crate_name: crate_name.to_owned(),
                no_crate_inject,
                tests: found.tests,
            };
            self.store("d", &self.extraction_key()?, &serde_json::to_vec(&extracted).ok()?)
        };
        let _ = store();
    }

    pub(super) fn request(&self, request: Request) {
        // A program that finds itself could notice the other doctests in it.
        if !["current_exe", "arg0", "/proc/"].iter().any(|word| request.code.contains(word)) {
            self.requests.lock().unwrap().push(request);
        }
    }

    /// Compiles what is new and links what changed, before any test starts.
    pub(super) fn prepare(&self, selected: impl Fn(&Request) -> bool, threads: usize) {
        self.look_again();
        let mut requests = std::mem::take(&mut *self.requests.lock().unwrap());
        requests.retain(selected);
        let key = |request: &Request| self.key(&request.args, &request.env, &request.code);
        if threads == 1 {
            requests.retain(|request| !self.path("u", &key(request)).exists());
        }
        let keys: Vec<Digest> = requests.iter().map(key).collect();
        let entries: Vec<Mutex<Option<Entry>>> =
            keys.iter().map(|key| Mutex::new(self.entry(key))).collect();
        let missing: Vec<usize> =
            (0..requests.len()).filter(|&i| entries[i].lock().unwrap().is_none()).collect();
        // Linking one program for many doctests has to wait for all of them. A few are faster
        // when each gets its own.
        let later = missing.len() <= threads;
        if !later {
            let next = AtomicUsize::new(0);
            std::thread::scope(|scope| {
                scope.spawn(|| self.linker_inputs());
                for _ in 0..threads {
                    scope.spawn(|| {
                        while let Some(&i) = missing.get(next.fetch_add(1, Ordering::Relaxed)) {
                            *entries[i].lock().unwrap() =
                                self.compile(&keys[i], &requests[i], None);
                        }
                    });
                }
            });
        }

        let entries: Vec<Option<Entry>> =
            entries.into_iter().map(|entry| entry.into_inner().unwrap()).collect();
        let mut groups: BTreeMap<&[PathBuf], BTreeSet<&Digest>> = BTreeMap::new();
        for (object, crates) in entries.iter().flatten().filter_map(|entry| entry.object.as_ref()) {
            groups.entry(crates).or_default().insert(object);
        }
        let programs: FxHashMap<&[PathBuf], (PathBuf, FxHashMap<Digest, usize>, Digest)> = groups
            .into_iter()
            .filter_map(|(crates, objects)| Some((crates, self.program(crates, &objects, &[])?)))
            .collect();

        let seen = |paths: Vec<PathBuf>| {
            let files = paths.into_iter().map(|path| (Stamp::of(&path), path));
            Arc::new(files.map(|(stamp, path)| (path, stamp)).collect::<Vec<Seen>>())
        };
        let mut sets = FxHashMap::default();
        let mut files_of = |name: &Digest| {
            let files = || self.project_files(name).map(seen);
            sets.entry(name.clone()).or_insert_with(files).clone()
        };
        let mut results = FxHashMap::default();
        for (i, entry) in entries.iter().enumerate() {
            let (key, request) = (keys[i].clone(), &requests[i]);
            let Some(entry) = entry else { continue };
            // Only a single thread fixes which doctests run before this is compiled.
            if entry.opaque && threads == 1 {
                continue;
            }
            // Without its inputs nobody could tell whether another doctest changes them.
            let Some(files) = files_of(&entry.inputs) else { continue };
            let mut files = vec![files];
            let program = match &entry.object {
                Some((object, crates)) => {
                    let Some((path, order, linked)) = programs.get(crates.as_slice()) else {
                        continue;
                    };
                    files.extend(files_of(linked));
                    Some(Program { path: path.clone(), index: order[object], own: false })
                }
                // Only the ordinary path can say why this has no object.
                None if entry.status == 0 && !request.no_program => continue,
                None => None,
            };
            let (status, stderr) = (entry.status, entry.stderr.clone());
            let compiled = Compiled { status, stderr, program, files };
            results.insert(key, compiled);
        }
        let _ = self.results.set(results);
        if later {
            let mut requests: Vec<_> = requests.into_iter().map(Some).collect();
            let pending =
                missing.into_iter().map(|i| (keys[i].clone(), requests[i].take().unwrap()));
            let _ = self.pending.set(pending.collect());
        }
    }

    fn entry(&self, key: &str) -> Option<Entry> {
        let path = self.path("e", key);
        let entry: Entry = serde_json::from_slice(&fs::read(&path).ok()?).ok()?;
        if !self.inputs_hold(&entry.inputs) {
            return None;
        }
        let kept = |path: PathBuf| path.is_file();
        if entry.object.as_ref().is_some_and(|(object, _)| !kept(self.path("o", object)))
            || entry.bundle.as_ref().is_some_and(|bundle| !kept(self.bundle(bundle)))
        {
            return None;
        }
        touch(&path);
        Some(entry)
    }

    /// Runs the compiler like `run_test` does, but keeps the object file, and only links a
    /// program where `own` asks for one.
    fn compile(&self, key: &str, request: &Request, own: Option<&Path>) -> Option<Entry> {
        let started = SystemTime::now();
        let dir = Builder::new().prefix("rustdoctest").tempdir().ok()?;
        let object = dir.path().join("rust_out.o");
        let depinfo = dir.path().join("deps");
        let mut command = Command::new(&self.settings.rustc);
        command.arg(format!("@{}", self.settings.args_file.display())).args(&request.args);
        command.args(["--scint=binary-dep-depinfo", "--scint=macro-receipt", "--crate-type=bin"]);
        // Two doctests define many of the same functions. The crate's identity keeps them apart.
        command.arg(format!("-Cmetadata={}", &key[..32]));
        if request.no_program {
            command.arg("-o").arg(dir.path().join("rust_out"));
            if !request.args.iter().any(|arg| arg.starts_with("--emit")) {
                command.arg("--emit=link");
            }
        } else {
            command.arg("--out-dir").arg(dir.path());
            command.arg(format!("--emit=obj={}", object.display()));
            if let Some(own) = own {
                link_too(&mut command, own);
            }
        }
        command.arg(format!("--emit=dep-info={}", depinfo.display())).arg("-");
        for (name, value) in &request.env {
            command.env(name, value);
        }
        let output = feed(command, &request.code)?;
        let status = output.status.into_raw();
        let mut entry = Entry {
            status,
            stderr: output.stderr,
            inputs: Digest::new(),
            object: None,
            bundle: None,
            opaque: false,
        };
        // A signal says nothing about the next attempt, and no caller expects it here.
        let mut success = match output.status.code()? {
            0 => true,
            1 => false,
            _ => return None,
        };
        let mut only_objects = true;
        if !success && !request.no_program && object.exists() {
            // Only the link failed. The ordinary path has to report that each time.
            (success, only_objects) = (true, false);
            entry.status = 0;
            entry.stderr.clear();
        }
        // Without a program the ordinary path has to link this one, or fail doing so.
        let inputs = if success || !missed_file(&entry.stderr) {
            self.compile_inputs(&depinfo, success, started, |_| false)
        } else {
            None
        };
        if success && !request.no_program {
            let (_, crates, _) = inputs.as_ref()?;
            // Remember an object that must stay alone too. It always takes the ordinary path.
            entry.object = only_objects
                .then(|| self.store_object(&object))
                .flatten()
                .map(|object| (object, crates.clone()));
        }
        let Some((inputs, _, opaque)) = inputs else { return Some(entry) };
        entry.opaque = opaque;
        let _ = self.store_inputs(&inputs).and_then(|inputs| {
            entry.inputs = inputs;
            if opaque {
                return self.store("u", key, &[]);
            }
            self.store("e", key, &serde_json::to_vec(&entry).ok()?)
        });
        Some(entry)
    }

    fn bundle(&self, name: &str) -> PathBuf {
        self.path("b", &format!("lib{name}.rlib"))
    }

    /// The program for a set of merged doctests, or the failure to merge them.
    pub(super) fn merged(
        &self,
        args: &[String],
        runner_dirs: &[PathBuf],
        edition: &str,
        code: &str,
        runner: &str,
    ) -> Option<Compiled> {
        self.look_again();
        // They run after this, whichever way they are compiled.
        self.doctests_ran.store(true, Ordering::Relaxed);
        // The bundle's source is a temporary file that a doctest could look for.
        if ["file!", "current_exe", "arg0", "/proc/"].iter().any(|word| code.contains(word)) {
            return None;
        }
        let name = format!("doctest_bundle_{edition}");
        let runner_dirs: Vec<_> = runner_dirs
            .iter()
            .flat_map(|dir| [OsString::from("-L"), dir.clone().into_os_string()])
            .collect();
        let mut env = vec![(name.clone(), runner.into())];
        env.extend(runner_dirs.iter().map(|dir| (String::new(), dir.clone())));
        let key = self.key(args, &env, code);
        let entry = match self.entry(&key) {
            Some(entry) => entry,
            None => self.compile_merged(&key, args, &runner_dirs, &name, code, runner)?,
        };
        let program = match (&entry.object, &entry.bundle) {
            (Some((object, crates)), Some(bundle)) => {
                let extra = [(name, self.bundle(bundle))];
                let own = self.program_dir()?.join(&key);
                if own.exists() {
                    let _ = self.keep_program(crates, object, &extra, &own);
                    Some(Program { path: own, index: 0, own: false })
                } else {
                    let (path, order, _) =
                        self.program(crates, &BTreeSet::from([object]), &extra)?;
                    Some(Program { path, index: order[object], own: false })
                }
            }
            _ => None,
        };
        Some(Compiled { status: entry.status, stderr: Vec::new(), program, files: Vec::new() })
    }

    fn compile_merged(
        &self,
        key: &str,
        args: &[String],
        runner_dirs: &[OsString],
        name: &str,
        code: &str,
        runner: &str,
    ) -> Option<Entry> {
        let started = SystemTime::now();
        let dir = Builder::new().prefix("rustdoctest").tempdir().ok()?;
        let compiler = |source: &Path, depinfo: &Path| {
            let mut command = Command::new(&self.settings.rustc);
            command.arg(format!("@{}", self.settings.args_file.display())).args(args);
            command.args(["--error-format=short", "--scint=binary-dep-depinfo"]);
            command.arg("--scint=macro-receipt");
            command.arg("--out-dir").arg(dir.path());
            command.arg(format!("--emit=dep-info={}", depinfo.display())).arg(source);
            command
        };
        let depinfo = dir.path().join("deps");
        let source = dir.path().join(format!("{name}.rs"));
        let library = dir.path().join(format!("lib{name}.rlib"));
        fs::write(&source, code).ok()?;
        let mut command = compiler(&source, &depinfo);
        command.arg("--crate-type=lib").arg(format!("--emit=link={}", library.display()));
        // Otherwise the bundle would name the exact build of each library below it.
        command.arg("--scint=public-api-hash");
        let output = feed(command, "")?;
        let status = output.status.into_raw();
        let mut entry = Entry {
            status,
            stderr: Vec::new(),
            inputs: Digest::new(),
            object: None,
            bundle: None,
            opaque: false,
        };
        let own = |path: &Path| path.starts_with(dir.path());
        let success = match output.status.code()? {
            0 => true,
            1 => false,
            _ => return None,
        };
        if !success && missed_file(&output.stderr) {
            return None;
        }
        let (mut inputs, _, opaque) = self.compile_inputs(&depinfo, success, started, own)?;
        entry.opaque = opaque;
        if success {
            let bytes = fs::read(&library).ok()?;
            let bundle = digest(&bytes);
            self.store("b", &format!("lib{bundle}.rlib"), &bytes)?;
            let started = SystemTime::now();
            let source = dir.path().join(format!("{}.rs", name.replace("bundle", "runner")));
            let object = dir.path().join("rust_out.o");
            fs::write(&source, runner).ok()?;
            let mut command = compiler(&source, &depinfo);
            let library = self.bundle(&bundle);
            command.env("RUSTC_BOOTSTRAP", "1").args(runner_dirs).arg("--crate-type=bin");
            command.arg(format!("--extern={name}={}", library.display()));
            command.arg(format!("-Cmetadata={}", &key[..32]));
            command.arg(format!("--emit=obj={}", object.display()));
            link_too(&mut command, &self.program_dir()?.join(key));
            let output = std::thread::scope(|scope| {
                scope.spawn(|| self.linker_inputs());
                feed(command, "")
            })?;
            if !output.status.success() {
                return None;
            }
            let (more, crates, opaque) =
                self.compile_inputs(&depinfo, true, started, |path| own(path) || path == library)?;
            inputs.extend(
                more.into_iter().filter(|input| !inputs.contains(input)).collect::<Vec<_>>(),
            );
            entry.opaque |= opaque;
            entry.object = Some((self.store_object(&object)?, crates));
            entry.bundle = Some(bundle);
        }
        if entry.opaque {
            return Some(entry);
        }
        entry.inputs = self.store_inputs(&inputs)?;
        self.store("e", key, &serde_json::to_vec(&entry).ok()?)?;
        Some(entry)
    }

    /// Keeps an object under the digest of its original bytes.
    fn store_object(&self, path: &Path) -> Option<Digest> {
        let bytes = fs::read(path).ok()?;
        let name = digest(&bytes);
        self.store("o", &name, &elf::rename_main(&bytes, &entry_symbol(&name))?)?;
        Some(name)
    }

    /// The files a compilation read, the crates it loaded, and whether a macro may have read more.
    fn compile_inputs(
        &self,
        depinfo: &Path,
        success: bool,
        started: SystemTime,
        own: impl Fn(&Path) -> bool,
    ) -> Option<(Vec<Input>, Vec<PathBuf>, bool)> {
        let text = fs::read_to_string(depinfo).ok()?;
        let (mut inputs, crates) = self.inputs(parse_depinfo(&text)?, success, started, own)?;
        let names = text.lines().filter_map(|line| line.strip_prefix("# env-dep:"));
        inputs.extend(names.map(|dep| variable(dep.split('=').next().unwrap_or(dep))));
        let receipt = text.lines().find_map(|line| line.strip_prefix("# scint-macros-v2:"));
        let macros = self.macro_inputs(&crates, receipt, started);
        let opaque = macros.is_none();
        inputs.extend(macros.unwrap_or_default());
        Some((inputs, crates, opaque))
    }

    /// What the procedural macros read besides their input, if the compiler watched all of it.
    fn macro_inputs(
        &self,
        crates: &[PathBuf],
        receipt: Option<&str>,
        started: SystemTime,
    ) -> Option<Vec<Input>> {
        if crates.iter().all(|path| {
            path.starts_with(&self.settings.sysroot)
                || path.extension().is_none_or(|extension| extension != "so")
        }) {
            return Some(Vec::new());
        }
        let receipt = receipt?;
        let mut inputs = Vec::new();
        if receipt == "pure" {
            return Some(inputs);
        }
        for part in receipt.split(';') {
            if let Some(list) = part.strip_prefix("env:") {
                inputs.extend(
                    list.split(',').map(|item| variable(item.split('=').next().unwrap_or(item))),
                );
            } else {
                for name in part.strip_prefix("file:")?.split(',') {
                    let path = self.cwd.join(OsString::from_vec(unhex(name)?));
                    let stamp = Stamp::of(&path);
                    if stamp.as_ref().is_some_and(|stamp| !stamp.precedes(started)) {
                        return None;
                    }
                    inputs.push(Input::Seen(path, stamp));
                }
            }
        }
        Some(inputs)
    }

    fn inputs(
        &self,
        paths: Vec<PathBuf>,
        success: bool,
        started: SystemTime,
        own: impl Fn(&Path) -> bool,
    ) -> Option<(Vec<Input>, Vec<PathBuf>)> {
        let mut inputs = Vec::new();
        let mut crates = Vec::new();
        let mut prefixes = BTreeSet::new();
        for path in paths {
            let path = self.cwd.join(path);
            let library =
                path.extension().is_some_and(|ext| ext == "rlib" || ext == "rmeta" || ext == "so");
            if library {
                crates.push(path.clone());
            }
            if path.starts_with(&self.settings.sysroot) || own(&path) {
                continue;
            }
            if library {
                let name = path.file_name()?.to_str()?;
                prefixes.insert(name.split(['-', '.']).next()?.to_owned());
            }
            // Diagnostics can quote a dependency's source, which its interface leaves out.
            if library && success && path.extension().is_some_and(|ext| ext != "so") {
                inputs.push(Input::Interface(path.clone(), self.interface(&path)?));
            } else {
                inputs.push(Input::Content(path.clone(), Some(self.content(&path)?)));
            }
            // The compiler may have read this before or after a change made meanwhile.
            if !Stamp::of(&path)?.precedes(started) {
                return None;
            }
            // `mod name;` must find exactly one of two files.
            if path.extension().is_some_and(|ext| ext == "rs") {
                let other = if path.file_name()? == "mod.rs" {
                    path.parent()?.with_extension("rs")
                } else {
                    path.with_extension("").join("mod.rs")
                };
                inputs.push(Input::Content(other, None));
            }
        }
        let prefixes: Vec<String> =
            if success { prefixes.into_iter().collect() } else { Vec::new() };
        if !success || !prefixes.is_empty() {
            for dir in &self.settings.search {
                let names = libraries(dir, &prefixes);
                inputs.push(Input::Libraries(dir.clone(), prefixes.clone(), names));
            }
        }
        crates.sort();
        Some((inputs, crates))
    }

    fn program_key(&self, crates: &[PathBuf], extra: &[(String, PathBuf)]) -> Digest {
        let mut fields = Fields::default();
        fields.add(&self.base).add(crates.len().to_le_bytes());
        for path in crates {
            fields.add(path.as_os_str().as_bytes());
        }
        for (name, path) in extra {
            fields.add(name).add(path.as_os_str().as_bytes());
        }
        fields.finish()
    }

    /// Keeps a program that rustc linked for one doctest alone.
    fn keep_program(
        &self,
        crates: &[PathBuf],
        object: &Digest,
        extra: &[(String, PathBuf)],
        program: &Path,
    ) -> Option<()> {
        let inputs = self.link_inputs(&program.with_extension("d"), program.parent()?)?;
        let inputs = self.store_inputs(&inputs)?;
        self.save(program, self.program_key(crates, extra), vec![object.clone()], inputs)
    }

    /// Copies a program into the cache in the background, because no doctest has to wait for it.
    fn save(&self, from: &Path, key: Digest, objects: Vec<Digest>, inputs: Digest) -> Option<()> {
        let mut fields = Fields::default();
        fields.add(&key).add(&inputs);
        objects.iter().for_each(|object| {
            fields.add(object);
        });
        let name = fields.finish();
        let (program, record) = (self.path("x", &name), self.path("p", &key));
        let from = from.to_owned();
        self.stored.fetch_add(1, Ordering::Relaxed);
        self.saving.lock().unwrap().push(std::thread::spawn(move || {
            let file = tempfile::NamedTempFile::new_in(program.parent()?).ok()?;
            fs::copy(from, file.path()).ok()?;
            file.persist(&program).ok()?;
            let stamp = Some(Stamp::of(&program)?);
            let linked = Linked { objects, inputs, program: name, stamp };
            write_file(&record, &serde_json::to_vec(&linked).ok()?)
        }));
        Some(())
    }

    /// Finds or links a program with at least these objects.
    fn program(
        &self,
        crates: &[PathBuf],
        objects: &BTreeSet<&Digest>,
        extra: &[(String, PathBuf)],
    ) -> Option<(PathBuf, FxHashMap<Digest, usize>, Digest)> {
        let key = self.program_key(crates, extra);
        let record = self.path("p", &key);
        let previous: Option<Linked> =
            fs::read(&record).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok());
        let holds = previous.as_ref().is_some_and(|linked| self.inputs_hold(&linked.inputs));
        if holds
            && let Some(linked) = &previous
            && objects.iter().all(|object| linked.objects.contains(object))
            && let Some(path) = self.stage(linked)
        {
            touch(&record);
            return Some((path, positions(&linked.objects), linked.inputs.clone()));
        }

        // Keep the other tests of a filtered run linked when their objects are still current.
        let mut all: Vec<Digest> = objects.iter().map(|&object| object.clone()).collect();
        if holds && let Some(linked) = previous {
            all.extend(
                linked
                    .objects
                    .into_iter()
                    .filter(|o| !objects.contains(o) && self.path("o", o).is_file()),
            );
            if all.len() > 2 * objects.len() + 256 {
                all.truncate(objects.len());
            }
        }
        if all.len() >= DIGITS.len().pow(INDEX_DIGITS as u32) {
            return None;
        }
        let (linked, inputs) = std::thread::scope(|scope| {
            scope.spawn(|| self.linker_inputs());
            self.link(crates, &all, extra)
        })?;
        {
            let file = fs::OpenOptions::new().read(true).write(true).open(&linked).ok()?;
            // SAFETY: The linker has exited, and nobody else knows this file.
            let bytes = unsafe { Mmap::map(file.try_clone().ok()?).ok()? };
            for (at, name) in elf::restore_main(&bytes, ENTRY)? {
                file.write_all_at(&name, at as u64).ok()?;
            }
        }
        let path = self.program_dir()?.join(&key);
        fs::rename(&linked, &path).ok()?;
        let inputs = inputs.and_then(|inputs| self.store_inputs(&inputs));
        if let Some(inputs) = inputs.clone() {
            let _ = self.save(&path, key, all.clone(), inputs);
        }
        Some((path, positions(&all), inputs.unwrap_or_default()))
    }

    fn link(
        &self,
        crates: &[PathBuf],
        objects: &[Digest],
        extra: &[(String, PathBuf)],
    ) -> Option<(PathBuf, Option<Vec<Input>>)> {
        for path in crates {
            if path.starts_with(&self.settings.sysroot) {
                continue;
            }
            match path.extension()?.to_str()? {
                // Code that runs before main, or replaces a function, would reach every doctest.
                "rlib" => elf::archive_is_passive(&fs::read(path).ok()?).then_some(())?,
                "rmeta" => {}
                _ => {
                    // A macro is not part of the program. A shared library would be.
                    let name = path.file_name()?;
                    if crates
                        .iter()
                        .any(|other| other != path && other.file_stem() == path.file_stem())
                        || name.to_str()?.contains(".so.")
                    {
                        return None;
                    }
                }
            }
        }
        let dir = self.program_dir()?;
        let source = dir.join("doctests.rs");
        let depfile = dir.join("link.d");
        let program = dir.join("linked");
        fs::write(&source, self.driver(crates, objects, extra)).ok()?;
        // The names of the objects are long. Rustc itself falls back to a response file.
        let mut args = String::new();
        for object in objects {
            args.push_str("-Clink-arg=");
            args.push_str(self.path("o", object).to_str()?);
            args.push('\n');
        }
        let args_file = dir.join("objects");
        fs::write(&args_file, args).ok()?;
        let mut command = Command::new(&self.settings.rustc);
        command
            .arg(format!("@{}", self.settings.args_file.display()))
            .args(&self.settings.target_args)
            .args([
                "--edition=2021",
                "--crate-name=rust_out",
                "--crate-type=bin",
                "--cap-lints=allow",
            ])
            // The driver jumps to the doctest, which leaves it out of backtraces.
            .args(["-Copt-level=3", "-Cdebuginfo=0"])
            .arg(format!("@{}", args_file.display()))
            .arg(format!("-Clink-arg=-Wl,--dependency-file={}", depfile.display()))
            .args(extra.iter().map(|(name, path)| format!("--extern={name}={}", path.display())))
            .arg("-o")
            .arg(&program)
            .arg(&source)
            // Only for `extern crate test`. The driver contains no user code.
            .env("RUSTC_BOOTSTRAP", "1");
        let output = feed(command, "")?;
        // Say nothing: the ordinary path repeats each compilation and reports what is wrong.
        if !output.status.success() || !output.stderr.is_empty() {
            return None;
        }
        Some((program, self.link_inputs(&depfile, dir.as_path())))
    }

    fn driver(
        &self,
        crates: &[PathBuf],
        objects: &[Digest],
        extra: &[(String, PathBuf)],
    ) -> String {
        use std::fmt::Write;
        let mut source = String::from("#![no_main]\n#![allow(warnings)]\n");
        if crates.iter().any(|path| {
            path.starts_with(&self.settings.sysroot)
                && path.file_name().is_some_and(|name| name.as_bytes().starts_with(b"libtest-"))
        }) {
            source.push_str("#![feature(test)]\nextern crate test;\n");
        }
        // Cargo names a crate once for its rlib and once for its metadata.
        let mut declared = FxHashSet::default();
        for (name, path) in self.settings.externs.iter().chain(extra) {
            let stem = path.with_extension("");
            if !declared.contains(name)
                && crates.iter().any(|loaded| {
                    loaded.with_extension("") == stem
                        && loaded.extension().is_some_and(|ext| ext != "so")
                })
            {
                writeln!(source, "extern crate {name};").unwrap();
                declared.insert(name);
            }
        }
        source.push_str("type Main = unsafe extern \"C\" fn(i32, *const *const u8) -> i32;\n");
        source.push_str("unsafe extern \"C\" {\n");
        for object in objects {
            writeln!(source, "fn {}(c: i32, v: *const *const u8) -> i32;", entry_symbol(object))
                .unwrap();
        }
        writeln!(source, "}}\nstatic TESTS: [Main; {}] = [", objects.len()).unwrap();
        for object in objects {
            writeln!(source, "{},", entry_symbol(object)).unwrap();
        }
        source.push_str("];\n");
        writeln!(source, "const DIGITS: usize = {INDEX_DIGITS};").unwrap();
        source.push_str(
            r#"
#[unsafe(no_mangle)]
pub unsafe extern "C" fn main(argc: i32, argv: *const *const u8) -> i32 {
    unsafe {
        let name = *argv;
        let mut end = 0usize;
        let mut slash = 0usize;
        while *name.wrapping_add(end) != 0 {
            if *name.wrapping_add(end) == b'/' {
                slash = end;
            }
            end = end.wrapping_add(1);
        }
        let mut index = 0usize;
        let mut at = slash.wrapping_sub(DIGITS);
        while at < slash {
            let digit = match *name.wrapping_add(at) {
                byte @ b'A'..=b'Z' => byte.wrapping_sub(b'A'),
                byte @ b'a'..=b'z' => byte.wrapping_sub(b'a').wrapping_add(26),
                byte => byte.wrapping_sub(b'0').wrapping_add(52),
            };
            index = index.wrapping_mul(62).wrapping_add(digit as usize);
            at = at.wrapping_add(1);
        }
        TESTS[index](argc, argv)
    }
}
"#,
        );
        source
    }

    /// Everything the C compiler driver and the linker looked at.
    fn link_inputs(&self, depfile: &Path, dir: &Path) -> Option<Vec<Input>> {
        let mut inputs = Vec::new();
        for path in parse_depinfo(&fs::read_to_string(depfile).ok()?)? {
            let path = self.cwd.join(path);
            // The linker also lists the temporary objects of the driver.
            if path.starts_with(&self.settings.sysroot)
                || path.starts_with(dir)
                || path.starts_with(&self.settings.dir)
                || !path.exists()
            {
                continue;
            }
            if path.extension().is_some_and(|ext| ext == "rlib") {
                inputs.push(Input::Content(path.clone(), Some(self.content(&path)?)));
            } else {
                inputs.push(Input::Stamp(path.clone(), Some(Stamp::of(&path)?)));
            }
        }
        inputs.extend(self.linker_inputs()?.iter().cloned());
        Some(inputs)
    }

    /// The tools behind the linker, and the places where they look for more.
    fn linker_inputs(&self) -> Option<&Vec<Input>> {
        let find = || {
            let mut fields = Fields::default();
            fields.add("linker").add(&self.base).add(self.settings.linker.as_bytes());
            for dir in &self.settings.native_search {
                fields.add(dir.as_os_str().as_bytes());
            }
            let key = fields.finish();
            // Every tool and directory in the last answer is looked at again.
            if let Ok(name) = fs::read_to_string(self.path("l", &key))
                && self.inputs_hold(&name)
                && let Some(inputs) = self.read_inputs(&name)
            {
                touch(&self.path("l", &key));
                return Some(inputs);
            }
            let inputs = self.find_linker_inputs()?;
            let _ = self.store_inputs(&inputs).and_then(|n| self.store("l", &key, n.as_bytes()));
            Some(inputs)
        };
        self.linker_inputs.get_or_init(find).as_ref()
    }

    fn find_linker_inputs(&self) -> Option<Vec<Input>> {
        let mut inputs = Vec::new();
        let linker = &self.settings.linker;
        let program = find_program(linker)?;
        // A script can do anything. GCC says where it looks.
        if !fs::read(&program).ok()?.starts_with(b"\x7fELF") {
            return None;
        }
        inputs.push(Input::Program(linker.clone(), Some(program.clone())));
        inputs.push(Input::Stamp(program.clone(), Some(Stamp::of(&program)?)));
        for tool in ["collect2", "ld"] {
            let output =
                Command::new(&program).arg(format!("-print-prog-name={tool}")).output().ok()?;
            let name = PathBuf::from(String::from_utf8(output.stdout).ok()?.trim());
            let path = find_program(name.as_os_str())?;
            if tool == "collect2" && !name.is_absolute() {
                return None;
            }
            inputs.push(Input::Program(name.into_os_string(), Some(path.clone())));
            inputs.push(Input::Stamp(path.clone(), Some(Stamp::of(&path)?)));
        }
        let output = Command::new(&program).arg("-print-search-dirs").output().ok()?;
        let mut found = false;
        for line in String::from_utf8(output.stdout).ok()?.lines() {
            let Some((kind, list)) = line.split_once(": ") else { continue };
            if kind == "install" {
                let install = Path::new(list);
                inputs.push(Input::Stamp(install.to_owned(), Stamp::of(install)));
                let specs = install.join("specs");
                inputs.push(Input::Stamp(specs.clone(), Stamp::of(&specs)));
                found = true;
            } else {
                for path in std::env::split_paths(list.trim_start_matches('=')) {
                    inputs.push(Input::Stamp(path.clone(), Stamp::of(&path)));
                }
            }
        }
        for dir in &self.settings.native_search {
            inputs.push(Input::Libraries(dir.clone(), Vec::new(), libraries(dir, &[])));
        }
        found.then_some(inputs)
    }

    fn inputs_hold(&self, name: &str) -> bool {
        if let Some(&holds) = self.sets.lock().unwrap().get(name) {
            return holds;
        }
        let holds =
            self.read_inputs(name).is_some_and(|inputs| inputs.iter().all(|i| self.holds(i)));
        if holds {
            touch(&self.path("i", name));
        }
        self.sets.lock().unwrap().insert(name.to_owned(), holds);
        holds
    }

    fn read_inputs(&self, name: &str) -> Option<Vec<Input>> {
        let bytes = fs::read(self.path("i", name)).ok()?;
        (digest(&bytes) == name).then(|| serde_json::from_slice(&bytes).ok()).flatten()
    }

    /// The inputs that a doctest could change, without the system's own files.
    fn project_files(&self, name: &str) -> Option<Vec<PathBuf>> {
        let inputs = self.read_inputs(name)?.into_iter().filter_map(|input| match input {
            Input::Content(path, _)
            | Input::Interface(path, _)
            | Input::Libraries(path, ..)
            | Input::Seen(path, _) => Some(path),
            Input::Stamp(path, _) => self.is_native(&path).then_some(path),
            Input::Program(..) | Input::Variable(..) => None,
        });
        Some(inputs.collect())
    }

    fn is_native(&self, path: &Path) -> bool {
        self.settings.native_search.iter().any(|dir| path.starts_with(dir))
    }

    fn holds(&self, input: &Input) -> bool {
        if let Some(&holds) = self.known.lock().unwrap().get(input) {
            return holds;
        }
        let holds = match input {
            Input::Stamp(path, stamp) | Input::Seen(path, stamp) => Stamp::of(path) == *stamp,
            Input::Content(path, None) => fs::symlink_metadata(path).is_err(),
            Input::Content(path, content) => self.content(path) == *content,
            Input::Interface(path, hash) => self.interface(path).as_ref() == Some(hash),
            Input::Libraries(dir, prefixes, names) => libraries(dir, prefixes) == *names,
            Input::Program(name, path) => find_program(name) == *path,
            Input::Variable(name, value) => std::env::var_os(name) == *value,
        };
        self.known.lock().unwrap().insert(input.clone(), holds);
        holds
    }

    fn content(&self, path: &Path) -> Option<Digest> {
        let key = (path.to_owned(), Stamp::of(path)?);
        if let Some(known) = self.digests.lock().unwrap().get(&key) {
            return known.clone();
        }
        let content = self.read_content(path);
        self.digests.lock().unwrap().insert(key, content.clone());
        content
    }

    fn read_content(&self, path: &Path) -> Option<Digest> {
        let file = fs::File::open(path).ok()?;
        let meta = file.metadata().ok()?;
        if !meta.is_file() {
            return None;
        }
        let stamp = Stamp::new(&meta);
        if let Some((known, content)) = self.stamps.lock().unwrap().get(path)
            && *known == stamp
        {
            return Some(content.clone());
        }
        let content = hex(&SourceFileHash::new(SourceFileHashAlgorithm::Blake3, &file).ok()?);
        if Stamp::new(&file.metadata().ok()?) != stamp {
            return None;
        }
        if stamp.settled() {
            self.stamps.lock().unwrap().insert(path.to_owned(), (stamp, content.clone()));
            self.new_stamps.fetch_add(1, Ordering::Relaxed);
        }
        Some(content)
    }

    fn interface(&self, path: &Path) -> Option<Digest> {
        let key = (path.to_owned(), Stamp::of(path)?);
        if let Some(known) = self.interfaces.lock().unwrap().get(&key) {
            return known.clone();
        }
        // Remember the interface of these exact bytes, which are cheaper to recognize.
        let interface = self.content(path).and_then(|content| {
            let name = digest(format!("{}{content}", self.base).as_bytes());
            if let Ok(known) = fs::read_to_string(self.path("h", &name)) {
                touch(&self.path("h", &name));
                return Some(known);
            }
            let loader = rustc_codegen_ssa::back::metadata::DefaultMetadataLoader;
            let metadata = if path.extension().is_some_and(|ext| ext == "rmeta") {
                // SAFETY: Compilers replace metadata files and never write into them.
                let map = unsafe { Mmap::map(fs::File::open(path).ok()?).ok()? };
                Ok(slice_owned(map, std::ops::Deref::deref))
            } else {
                loader.get_rlib_metadata(&self.settings.target, path)
            };
            let version = rustc_interface::util::rustc_version_str()?;
            let interface = rustc_metadata::fs::public_hash(metadata.ok()?, version)?;
            let _ = self.store("h", &name, interface.as_bytes());
            Some(interface)
        });
        self.interfaces.lock().unwrap().insert(key, interface.clone());
        interface
    }

    fn path(&self, kind: &str, name: &str) -> PathBuf {
        self.settings.dir.join(kind).join(name)
    }

    fn store(&self, kind: &str, name: &str, bytes: &[u8]) -> Option<()> {
        write_file(&self.path(kind, name), bytes)?;
        self.stored.fetch_add(1, Ordering::Relaxed);
        Some(())
    }

    fn store_inputs(&self, inputs: &[Input]) -> Option<Digest> {
        let bytes = serde_json::to_vec(inputs).ok()?;
        let name = digest(&bytes);
        self.store("i", &name, &bytes)?;
        Some(name)
    }

    fn save_stamps(&self) {
        if self.new_stamps.load(Ordering::Relaxed) == 0 {
            return;
        }
        let mut stamps = self.stamps.lock().unwrap().clone();
        stamps.retain(|path, _| path.exists());
        if let Ok(bytes) = serde_json::to_vec(&stamps)
            && let Ok(mut file) = tempfile::NamedTempFile::new_in(&self.settings.dir)
            && file.write_all(&bytes).is_ok()
        {
            let _ = file.persist(self.settings.dir.join("stamps"));
        }
    }

    fn program_dir(&self) -> Option<PathBuf> {
        let mut dir = self.programs.lock().unwrap();
        if dir.is_none() {
            *dir = Some(Builder::new().prefix("rustdoctest").tempdir().ok()?);
        }
        Some(dir.as_ref()?.path().to_owned())
    }

    /// Copies a program next to the test directories if nobody has touched it.
    fn stage(&self, linked: &Linked) -> Option<PathBuf> {
        let path = self.program_dir()?.join(&linked.program);
        if path.exists() {
            return Some(path);
        }
        let stored = self.path("x", &linked.program);
        let untouched = || Stamp::of(&stored).filter(|stamp| Some(stamp) == linked.stamp.as_ref());
        untouched()?;
        fs::copy(&stored, &path).ok()?;
        untouched()?;
        let mode = std::os::unix::fs::PermissionsExt::from_mode(0o777 & !umask());
        fs::set_permissions(&path, mode).ok()?;
        Some(path)
    }

    pub(super) fn close(&self) {
        for saving in std::mem::take(&mut *self.saving.lock().unwrap()) {
            let _ = saving.join();
        }
        self.programs.lock().unwrap().take();
        self.save_stamps();
        if self.stored.load(Ordering::Relaxed) != 0 {
            self.collect_garbage();
        }
    }

    /// Removes what no run has used for a while. Every hit renews its files.
    fn collect_garbage(&self) {
        const MAX_AGE: u64 = 7 * 24 * 60 * 60;
        let mut objects = BTreeSet::new();
        let mut programs = BTreeSet::new();
        for kind in KINDS {
            for file in fs::read_dir(self.settings.dir.join(kind)).into_iter().flatten().flatten() {
                let Ok(meta) = file.metadata() else { continue };
                let age = meta.modified().ok().and_then(|time| time.elapsed().ok());
                let age = age.map_or(0, |age| age.as_secs());
                let name = file.file_name().into_string().unwrap_or_default();
                let keep = match kind {
                    // A concurrent run may be about to refer to a new object.
                    "o" | "b" => age < 60 || objects.contains(&name),
                    "x" => age < 60 || programs.contains(&name),
                    _ => age < MAX_AGE,
                };
                if !keep {
                    let _ = fs::remove_file(file.path());
                } else if kind == "e" {
                    let entry = fs::read(file.path()).ok();
                    let entry = entry.and_then(|b| serde_json::from_slice::<Entry>(&b).ok());
                    if let Some(entry) = entry {
                        objects.extend(entry.object.map(|(name, _)| name));
                        objects.extend(entry.bundle.map(|name| format!("lib{name}.rlib")));
                    }
                } else if kind == "p" {
                    let linked = fs::read(file.path()).ok();
                    let linked = linked.and_then(|b| serde_json::from_slice::<Linked>(&b).ok());
                    if let Some(linked) = linked {
                        programs.insert(linked.program);
                    }
                }
            }
        }
    }
}

fn positions(objects: &[Digest]) -> FxHashMap<Digest, usize> {
    objects.iter().cloned().enumerate().map(|(index, object)| (object, index)).collect()
}

fn entry_symbol(object: &str) -> String {
    format!("{ENTRY}{}", &object[..32])
}

/// Renews a file at most once an hour.
fn touch(path: &Path) {
    if let Ok(file) = fs::File::open(path)
        && let Ok(meta) = file.metadata()
        && meta.modified().is_ok_and(|time| time.elapsed().is_ok_and(|age| age.as_secs() > 3600))
    {
        let _ = file.set_modified(SystemTime::now());
    }
}

fn umask() -> u32 {
    // SAFETY: No test is running yet, so nothing else creates files in between.
    unsafe {
        let mask = libc::umask(0o022);
        libc::umask(mask);
        mask
    }
}

fn read_by_tools(name: &str) -> bool {
    !TEST_NAMES.contains(&name)
        && (TOOL_NAMES.contains(&name)
            || TOOL_PREFIXES.iter().any(|prefix| name.starts_with(prefix)))
}

fn variable(name: &str) -> Input {
    Input::Variable(name.to_owned(), std::env::var_os(name))
}

fn write_file(path: &Path, bytes: &[u8]) -> Option<()> {
    let mut file = tempfile::NamedTempFile::new_in(path.parent()?).ok()?;
    file.write_all(bytes).ok()?;
    file.persist(path).ok()?;
    Some(())
}

fn link_too(command: &mut Command, program: &Path) {
    command
        .arg(format!("--emit=link={}", program.display()))
        .arg(format!("-Clink-arg=-Wl,--dependency-file={}.d", program.display()));
}

fn feed(mut command: Command, input: &str) -> Option<Output> {
    let mut child =
        command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().ok()?;
    let _ = child.stdin.take()?.write_all(input.as_bytes());
    child.wait_with_output().ok()
}

/// Whether a compilation failed over a file that its dependency information leaves out.
fn missed_file(stderr: &[u8]) -> bool {
    let text = String::from_utf8_lossy(stderr);
    ["couldn't read", "E0583", "E0584", "os error", "utf-8", "UTF-8"]
        .iter()
        .any(|word| text.contains(word))
}

fn find_program(name: &std::ffi::OsStr) -> Option<PathBuf> {
    let path = Path::new(name);
    if path.components().count() > 1 {
        return path.is_file().then(|| path.to_owned());
    }
    std::env::split_paths(&std::env::var_os("PATH")?).map(|dir| dir.join(path)).find(|path| {
        fs::metadata(path).is_ok_and(|meta| meta.is_file() && meta.mode() & 0o111 != 0)
    })
}

fn libraries(dir: &Path, prefixes: &[String]) -> Digest {
    let mut names: Vec<_> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|file| file.file_name().into_vec())
        .filter(|name| {
            name.starts_with(b"lib")
                && [&b".rlib"[..], b".rmeta", b".so", b".a"].iter().any(|ext| name.ends_with(ext))
                && (prefixes.is_empty()
                    || prefixes.iter().any(|prefix| {
                        name.strip_prefix(prefix.as_bytes())
                            .is_some_and(|rest| rest.starts_with(b"-") || rest.starts_with(b"."))
                    }))
        })
        .collect();
    names.sort();
    let mut fields = Fields::default();
    for name in names {
        fields.add(name);
    }
    fields.finish()
}

fn toolchain_files(settings: &Settings) -> Vec<PathBuf> {
    let mut files = vec![settings.rustc.clone()];
    files.extend(std::env::current_exe().ok());
    let lib = settings.sysroot.join("lib");
    let target = lib.join("rustlib").join(settings.target.llvm_target.as_ref());
    for dir in [&lib, &target.join("lib"), &target.join("bin"), &target.join("bin/gcc-ld")] {
        for file in fs::read_dir(dir).into_iter().flatten().flatten() {
            if file.path().is_file() {
                files.push(file.path());
            }
        }
    }
    files.sort();
    files
}

/// Reads the prerequisites from the empty rules that follow the real one.
fn parse_depinfo(text: &str) -> Option<Vec<PathBuf>> {
    let mut paths = Vec::new();
    for line in text.lines() {
        if line.starts_with('#') {
            continue;
        }
        let Some(path) = line.strip_suffix(':') else { continue };
        if path.contains("ohm-untracked-relink-inputs") || path.contains("foreign-span") {
            return None;
        }
        let path = path.replace("\\ ", " ").replace("\\:", ":").replace("$$", "$");
        if path.contains('\\') {
            return None;
        }
        let path = PathBuf::from(path);
        // Keep `..`: it may cross a symlink.
        paths.push(path.components().filter(|part| *part != Component::CurDir).collect());
    }
    Some(paths)
}

pub(super) fn supported(target: &Target) -> bool {
    cfg!(all(target_os = "linux", target_env = "gnu", target_endian = "little"))
        && target.llvm_target.as_ref() == rustc_session::config::host_tuple()
}
