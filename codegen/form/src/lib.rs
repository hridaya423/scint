//! The form between MIR and machine code. One function is a few flat arrays; see FORM.md for the reasons.
pub mod draft;
pub mod late;
pub mod random;
pub mod run;
pub mod text;
pub mod touch;
pub mod verify;
pub mod world;

/// The library in Scint's package. Its name says how it was built; LTO is on.
pub const SHIPPED: bool = cfg!(feature = "shipped");
/// A variable for tests and measurements. The package does not read them: `OPT` or `OFF` can be a user's own.
pub fn switch(name: &str) -> Result<String, std::env::VarError> {
    if SHIPPED { Err(std::env::VarError::NotPresent) } else { std::env::var(name) }
}
pub fn switch_os(name: &str) -> Option<std::ffi::OsString> {
    if SHIPPED { None } else { std::env::var_os(name) }
}

/// An operand: a value, a small integer, an entry of `Body::consts` or an entry of `Body::syms`.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
#[repr(transparent)]
pub struct Ref(pub u32);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Value(u32),
    Int(i32),
    Const(u32),
    Sym(u32),
}

impl Ref {
    pub const NONE: Ref = Ref(u32::MAX);
    pub const fn value(i: u32) -> Ref {
        Ref(i)
    }
    /// Integers of at most 30 bits need no table entry.
    pub const fn int(v: i64) -> Option<Ref> {
        if v >= -(1 << 29) && v < 1 << 29 { Some(Ref(1 << 30 | v as u32 & 0x3fff_ffff)) } else { None }
    }
    pub const fn constant(i: u32) -> Ref {
        Ref(2 << 30 | i)
    }
    pub const fn sym(i: u32) -> Ref {
        Ref(3 << 30 | i)
    }
    pub const fn kind(self) -> Kind {
        let low = self.0 & 0x3fff_ffff;
        match self.0 >> 30 {
            0 => Kind::Value(low),
            1 => Kind::Int((low << 2) as i32 >> 2),
            2 => Kind::Const(low),
            _ => Kind::Sym(low),
        }
    }
}

macro_rules! names {
    ($(#[$m:meta])* $t:ident { $($(#[$n:meta])* $v:ident = $s:literal),* $(,)? }) => {
        $(#[$m])* #[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)] #[repr(u8)] pub enum $t { $($(#[$n])* $v),* }
        impl $t {
            pub const ALL: &[$t] = &[$($t::$v),*];
            pub const fn name(self) -> &'static str { match self { $($t::$v => $s),* } }
            pub fn parse(s: &str) -> Option<$t> { Self::ALL.iter().copied().find(|v| v.name() == s) }
        }
    };
}

pub mod store;
pub mod vector;


names! {
    /// What a value is to the machine. 128-bit integers are two `I64`; everything larger lives in a slot.
    Ty { None = "none", I8 = "i8", I16 = "i16", I32 = "i32", I64 = "i64", Ptr = "ptr", F32 = "f32", F64 = "f64", V128 = "v128", V256 = "v256" }
}

names! {
    Op {
        // Block parameters stand first in their block.
        Param = "param",
        // A second result directly follows the instruction that makes it.
        Second = "second",
        // Stands for `a` everywhere. The next copy of the body drops it.
        Same = "same",
        Add = "add", Sub = "sub", Mul = "mul", UDiv = "udiv", SDiv = "sdiv", URem = "urem", SRem = "srem",
        And = "and", Or = "or", Xor = "xor", Shl = "shl", LShr = "lshr", AShr = "ashr",
        // Two results: the value and the carry or overflow. `aux` 1 = signed, for AddO, SubO, MulO and MulWide.
        AddC = "addc", SubB = "subb", AddO = "addo", SubO = "subo", MulO = "mulo", MulWide = "mulwide",
        // The quotient and, as the second result, the remainder. `aux` 1 = signed.
        DivRem = "divrem",
        FAdd = "fadd", FSub = "fsub", FMul = "fmul", FDiv = "fdiv", FNeg = "fneg",
        // Bits of an integer: zeros at the top, zeros at the bottom, ones, the bytes in reverse. The first two give the width for 0;
        // `aux` 1 promises that `a` is not 0. Sqrt is of a float.
        Clz = "clz", Ctz = "ctz", Pop = "pop", Swap = "swap", Sqrt = "sqrt",
        // b = amount, of any integer type, taken modulo the width.
        RotL = "rotl", RotR = "rotr",
        // Vectors of 16 or 32 bytes; And, Or, Xor and Select take them too. No operand of such a type is a constant: Join makes those.
        // Join: a = low half, b = high half, two I64 for 16 bytes or two V128 for 32. Half: of 16 bytes, `aux` 0 = low, 1 = high; the
        // result is an I64.
        Join = "join", Half = "half",
        // `c` is the number of the lane's `Ty`: I8, I16 or I32. Splat: every lane is `a`. LaneCmp: `aux` is `Cond::Eq` or `Cond::SGt`;
        // a lane is all ones if it holds, or else 0.
        Splat = "splat", LaneCmp = "lane_cmp",
        // The top bits of the 16 or 32 bytes as an I32, the lowest byte first.
        Tops = "tops",
        // An instruction of the processor on vectors: `aux` is its place in `vector::LIST`, `c` its number or 0. One with a single
        // operand has it as `a` and `b`. None of them can fail, but above SSE2 only a function whose `needs` say so may have it.
        Vec = "vec",
        // The condition is in `aux`, a `Cond`. `ty` is the type compared; the result is an I8, 0 or 1.
        Cmp = "cmp", Select = "select",
        // Conversions: `c` is the number of the `Ty` they start from, because `a` may have become a constant.
        ZExt = "zext", SExt = "sext", Trunc = "trunc", Bits = "bits", FExt = "fext", FTrunc = "ftrunc",
        // `aux` 1 = signed. FToI saturates and turns NaN into 0, as `as` does.
        IToF = "itof", FToI = "ftoi",
        // Offset: a + (b << aux) + c, with `c` signed; b has 64 bits.
        SlotAddr = "slot", Offset = "offset",
        // Address of the thread's own copy; a = symbol.
        ThreadAddr = "thread_addr",
        // `c` is a byte offset, `aux` a `Mem`. Load: a = address. Store: a = address, b = value, and `ty` is
        // the type stored.
        Load = "load", Store = "store",
        // a = to, b = from, c = Ref of the size, which may be unknown in a template. `aux`: `Mem`, with OVERLAP if they may overlap.
        Copy = "copy",
        // a = to, b = byte, c = Ref of the size.
        Set = "set",
        // `aux` is an `Atomic`. Rmw: a = address, b = operand; the result is the old value. Its kind says what it does.
        // CmpXchg: a = address, b = expected, c = Ref of the new value; results: the old value, and whether it was replaced.
        Rmw = "rmw", CmpXchg = "cmpxchg", Fence = "fence",
        // Tells the processor that this is a loop that waits.
        Pause = "pause",
        // `c` = number of a slot, whose content is garbage before `live` and after `dead`. Slots that are never live together may
        // share their place in the frame. A slot without marks is live throughout.
        Live = "live", Dead = "dead",
        // For the debugger: from here on the variable `c` of the unit's table has the value `a` (aux 0) or lives at the address `a` (aux 1).
        // It does not keep `a` alive; a value that is gone becomes `_`, "optimized out".
        Watch = "watch",
        // Typed operations: `c` is a type (`Body::types`). Their shape depends on its layout, so the first copy after `fill`
        // expands them, and a final body has none. Aggregates are always addresses of slots.
        // a = address; the result is the number of the variant.
        TagOf = "tag_of",
        // a = address, b = number of the variant.
        SetTag = "set_tag",
        // a = to, b = from.
        Move = "move",
        // a = address. `DropVal` cannot unwind into this function; a drop that can is `invoke` of `Sym::Drop`.
        DropVal = "drop",
        // a, b = addresses of the operands, or values; `aux` = which intrinsic. The result is a machine value, or goes to `a`.
        Intrinsic = "intrinsic",
        // a = callee, b = number in `Body::sigs`, c = list of arguments.
        Call = "call",
        // Switch: `ty` is the type of `a`.
        // Ends of blocks. Edges are lists: block, then the arguments for its parameters.
        // Invoke: as Call, but it ends the block and has the normal and the exception edge after the arguments. `aux` says how many
        // results there are. They exist only on the normal path, so they are the first parameters of the normal block, before those
        // the edge names. The first parameter of a landing block is the exception.
        Invoke = "invoke", Jump = "jump", Branch = "branch", Switch = "switch", Return = "ret", Resume = "resume", Never = "never",
        // Stops the program, as the intrinsic `abort`. `Never` may do anything, because it is never reached.
        Trap = "trap",
        // Address of the initial va_list in this function's frame.
        VaList = "va_list",
    }
}

impl Inst {
    /// The type of the value that this instruction makes.
    pub const fn result(&self) -> Ty {
        match self.op {
            Op::Cmp => Ty::I8,
            Op::Store | Op::Switch => Ty::None,
            _ => self.ty,
        }
    }
    /// The type that a conversion starts from.
    pub const fn from(&self) -> Ty {
        Ty::ALL[self.c as usize]
    }
}

impl Ty {
    pub const fn bytes(self) -> u32 {
        match self {
            Ty::None => 0,
            Ty::I8 => 1,
            Ty::I16 => 2,
            Ty::I32 | Ty::F32 => 4,
            Ty::I64 | Ty::Ptr | Ty::F64 => 8,
            Ty::V128 => 16,
            Ty::V256 => 32,
        }
    }
    /// How many 64-bit words the interpreter and its callers use for a value.
    pub const fn words(self) -> usize {
        match self {
            Ty::None => 0,
            Ty::V128 => 2,
            Ty::V256 => 4,
            _ => 1,
        }
    }
    pub const fn is_int(self) -> bool {
        matches!(self, Ty::I8 | Ty::I16 | Ty::I32 | Ty::I64)
    }
    pub const fn is_float(self) -> bool {
        matches!(self, Ty::F32 | Ty::F64)
    }
}

impl Op {
    pub const fn ends_block(self) -> bool {
        self as u8 >= Op::Invoke as u8 && self as u8 <= Op::Trap as u8
    }
    pub const fn typed(self) -> bool {
        matches!(self, Op::TagOf | Op::SetTag | Op::Move | Op::DropVal | Op::Intrinsic)
    }
    pub const fn converts(self) -> bool {
        matches!(self, Op::ZExt | Op::SExt | Op::Trunc | Op::Bits | Op::FExt | Op::FTrunc | Op::IToF | Op::FToI)
    }
    pub const fn has_second(self) -> bool {
        matches!(self, Op::AddC | Op::SubB | Op::AddO | Op::SubO | Op::MulO | Op::MulWide | Op::DivRem | Op::Call | Op::CmpXchg)
    }
    /// Must stay even if nobody reads the result.
    pub const fn acts(self) -> bool {
        self.ends_block() || matches!(self, Op::Param | Op::Store | Op::Copy | Op::Set | Op::Rmw | Op::CmpXchg | Op::Fence | Op::Pause | Op::Live | Op::Dead | Op::Watch | Op::Call | Op::SetTag | Op::Move | Op::DropVal | Op::Intrinsic)
    }
    /// Which of a, b and c are operands.
    pub const fn operands(self) -> [bool; 3] {
        // Matching on every instruction emitted an indirect branch in the ARM64 scanner.
        const COUNTS: [u8; Op::ALL.len()] = {
            let mut counts = [0; Op::ALL.len()];
            let mut k = 0;
            while k < Op::ALL.len() {
                let op = Op::ALL[k];
                let [a, b, c] = op.fields();
                assert!((!b || a) && (!c || b));
                counts[op as usize] = a as u8 + b as u8 + c as u8;
                k += 1;
            }
            counts
        };
        let n = COUNTS[self as usize];
        [n >= 1, n >= 2, n >= 3]
    }
    const fn fields(self) -> [bool; 3] {
        match self {
            Op::Param | Op::SlotAddr | Op::VaList | Op::Fence | Op::Pause | Op::Live | Op::Dead | Op::Jump | Op::Return | Op::Never | Op::Trap => [false; 3],
            Op::Second | Op::Same | Op::ZExt | Op::SExt | Op::Trunc | Op::Bits | Op::IToF | Op::FToI | Op::FExt | Op::FTrunc | Op::FNeg | Op::Clz | Op::Ctz | Op::Pop | Op::Swap | Op::Sqrt | Op::Half | Op::Splat | Op::Tops | Op::ThreadAddr | Op::Watch => [true, false, false],
            Op::Load | Op::TagOf | Op::DropVal | Op::Call | Op::Invoke | Op::Branch | Op::Switch | Op::Resume => [true, false, false],
            Op::Select | Op::Copy | Op::Set | Op::CmpXchg | Op::AddC | Op::SubB => [true; 3],
            _ => [true, true, false],
        }
    }
    /// `c` is the start of a list in `Body::lists`.
    pub const fn has_list(self) -> bool {
        matches!(self, Op::Call | Op::Invoke | Op::Jump | Op::Branch | Op::Switch | Op::Return)
    }
}

/// `aux` of a load, store, copy or set. A plain load that nobody reads is dropped, a volatile or atomic one is not.
pub struct Mem;
impl Mem {
    /// An `Order`; 0 means not atomic.
    pub const ORDER: u16 = 7;
    pub const VOLATILE: u16 = 8;
    /// The memory never changes while it can be read.
    pub const CONSTANT: u16 = 16;
    pub const OVERLAP: u16 = 32;
    /// The logarithm of the alignment; that of the source of a copy is 4 bits further.
    pub const ALIGN: u32 = 8;
    pub const ALIGN_FROM: u32 = 12;
}

/// Orderings in `aux`, from 1 as in rustc's own list.
pub mod order {
    pub const RELAXED: u16 = 1;
    pub const RELEASE: u16 = 2;
    pub const ACQUIRE: u16 = 3;
    pub const ACQ_REL: u16 = 4;
    pub const SEQ_CST: u16 = 5;
}

/// `aux` of `Rmw`, `CmpXchg` and `Fence`: the ordering, then:
pub struct Atomic;
impl Atomic {
    /// The ordering of a failed `CmpXchg`.
    pub const FAILURE: u32 = 3;
    /// A `CmpXchg` that may fail without reason; a `Fence` only against signal handlers of this thread.
    pub const WEAK: u16 = 64;
    /// AArch64 instruction synchronization, with the full-system domain.
    pub const ISB: u16 = 0x8000;
    pub const VOLATILE: u16 = 128;
    /// The `Change` of an `Rmw`.
    pub const CHANGE: u32 = 8;
}
names! {
    /// Of integers and pointers: unsigned and signed. Of floats: `O` is false if one is NaN, `U` is true.
    Cond {
        Eq = "eq", Ne = "ne", ULt = "ult", ULe = "ule", UGt = "ugt", UGe = "uge", SLt = "slt", SLe = "sle", SGt = "sgt", SGe = "sge",
        OEq = "oeq", ONe = "one", OLt = "olt", OLe = "ole", OGt = "ogt", OGe = "oge", Ord = "ord",
        UEq = "ueq", UNe = "une", FULt = "fult", FULe = "fule", FUGt = "fugt", FUGe = "fuge", Uno = "uno",
    }
}
names! {
    Change { Xchg = "xchg", Add = "add", Sub = "sub", And = "and", Nand = "nand", Or = "or", Xor = "xor", Max = "max", Min = "min", UMax = "umax", UMin = "umin" }
}

names! {
    /// How one machine value travels. rustc's `FnAbi` has decided this; nobody decides it again.
    How {
        Plain = "plain", ZExt = "zext", SExt = "sext",
        /// The address of a place that the callee may use as its own.
        Address = "address",
        /// The address of the place for the result (rdi here, x8 on arm64).
        Result = "result",
        /// The operand is an address; `size` bytes behind it are copied onto the stack.
        Stack = "stack",
    }
}
names! {
    Conv { C = "c", Rust = "rust", Cold = "cold", Tail = "tail", Win64 = "win64", SysV64 = "sysv64", Interrupt = "interrupt" }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Arg {
    pub ty: Ty,
    pub how: How,
    /// The logarithm.
    pub align: u8,
    /// What rustc promises about the memory behind a pointer. `0` promises nothing.
    pub flags: u8,
    pub size: u32,
}
/// The callee does not write through it, nor through anything derived from it, while it runs.
pub const READ_ONLY: u8 = 1;
/// After the call nobody reads or writes the memory through a copy that the callee kept. It may write during the call, and keep the address as a number.
pub const NOT_KEPT: u8 = 2;
/// After the call nobody writes the memory through a copy that the callee kept, but somebody may read it.
pub const KEPT_TO_READ: u8 = 4;

/// The Darwin ABI assigns all parts of an aggregate together.
pub const ARM_CONTINUATION: u8 = 8;
/// One 64- or 128-bit form value in two consecutive s or d registers.
pub const ARM_FLOAT_PAIR: u8 = 16;
/// Unnamed arguments to a Darwin C function start on the stack.
pub const ARM_VARIADIC: u8 = 32;

/// The signature of a call, or of the function itself. Its arguments, then its results, stand in `Body::args` from `first`.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Sig {
    pub conv: Conv,
    pub flags: u8,
    pub args: u16,
    pub results: u16,
    pub first: u32,
}
/// C's `...`: al says how many arguments are in vector registers. Each such call has a signature of its own with all its arguments.
pub const VARIADIC: u8 = 1;
/// No exception leaves the callee, so its calls need no landing block.
pub const NO_UNWIND: u8 = 2;
pub const NO_RETURN: u8 = 4;
/// Only on a definition. In LTO, each function keeps its crate's switch lowering policy.
pub const NO_JUMP_TABLES: u8 = 8;
/// Definition-local, like NO_JUMP_TABLES. A non-leaf decision depends on the final machine calls.
pub const FRAME_POINTER: u8 = 16;
pub const NON_LEAF_FRAME_POINTER: u8 = 32;
/// The defining crate permits AArch64 large system extension atomics.
pub const AARCH64_LSE: u8 = 64;

/// On `ThreadAddr`, the loader assigns the offset before the program starts.
pub const TLS_INITIAL_EXEC: u16 = 1;

/// 16 bytes, four to a cache line. The number of an instruction is the number of its value.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(C)]
pub struct Inst {
    pub op: Op,
    pub ty: Ty,
    /// Condition, memory ordering, wrapping promises; the meaning depends on `op`.
    pub aux: u16,
    pub a: Ref,
    pub b: Ref,
    pub c: u32,
}

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
#[repr(C)]
pub struct Block {
    /// Instructions `start..end`. Blocks follow each other without gaps, and a value stands before all its uses.
    pub start: u32,
    pub end: u32,
    pub params: u16,
    pub cold: u8,
    /// 0, or how it is entered: `CLEANUP` or `HANDLER`.
    pub landing: u8,
}

/// `Block::landing`: runs drops and unwinds further, or ends the search for a handler.
pub const CLEANUP: u8 = 1;
pub const HANDLER: u8 = 2;

/// A constant. In a template it may be a question about a type parameter, answered per copy.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Const {
    Bits(u64),
    SizeOf(u32),
    AlignOf(u32),
    StrideOf(u32),
}

/// A type: a parameter of the template, or the number of a finished type in the unit's table.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Type {
    Param(u32),
    Known(u64),
}

/// A function or a static. `Method` is the method of a type parameter, `Drop` its drop glue.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Sym {
    Global(u64),
    Method(u32, u32),
    Drop(u32),
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Slot {
    pub size: Const,
    pub align: Const,
}

/// What is known about a value. Index 0 of `Body::facts` means nothing is known.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Default, Debug)]
pub struct Fact {
    /// Unsigned and inclusive; `lo > hi` means that the range wraps around.
    pub lo: u64,
    pub hi: u64,
    pub flags: u32,
}
pub const RANGE: u32 = 1;
pub const NOT_NULL: u32 = 2;
/// A parameter of the function. While it runs, memory that is reached through this pointer and written by anyone is reached only
/// through pointers derived from it. It says nothing any more once the body stands inside another function.
pub const ALONE: u32 = 4;
/// What an allocator returned: no other pointer to this memory is in use.
pub const FRESH: u32 = 8;
/// On `Op::Offset`: if the address in `a` is not null, the result is not null.
pub const INSIDE: u32 = 16;

/// Answers for the type parameters of one copy.
pub struct Fill<'a> {
    /// Size, alignment, stride.
    pub types: &'a [(u64, u64, u64)],
    /// Number of the finished type in the unit's table.
    pub known: &'a [u64],
    pub method: &'a dyn Fn(u32, u32) -> u64,
    pub drop: &'a dyn Fn(u32) -> u64,
}

/// One function. All arrays are plain data; `clear` keeps the memory for the next function.
#[derive(Clone, PartialEq, Eq, Default, Debug)]
pub struct Body {
    pub insts: Vec<Inst>,
    pub blocks: Vec<Block>,
    /// Lists: a length, then that many words.
    pub lists: Vec<u32>,
    pub consts: Vec<Const>,
    pub syms: Vec<Sym>,
    pub slots: Vec<Slot>,
    pub types: Vec<Type>,
    /// Entry 0 is the function's own.
    pub sigs: Vec<Sig>,
    pub args: Vec<Arg>,
    /// Beside `insts`, empty when nothing is known, else as long as `insts`.
    pub fact_of: Vec<u32>,
    pub facts: Vec<Fact>,
    /// Beside `insts`, numbers into the unit's table of places.
    pub place: Vec<u32>,
    /// What the processor must have beyond SSE2 to run this function, one bit for each `vector::Needs`. A body may only be inlined into
    /// one that has all of its bits. With `Needs::Avx` all its vector instructions are encoded with VEX.
    pub needs: u32,
}

impl Body {
    pub fn clear(&mut self) {
        self.needs = 0;
        self.insts.clear();
        self.blocks.clear();
        self.lists.clear();
        self.consts.clear();
        self.syms.clear();
        self.slots.clear();
        self.types.clear();
        self.sigs.clear();
        self.args.clear();
        self.fact_of.clear();
        self.facts.clear();
        self.place.clear();
    }
    #[inline]
    pub fn list(&self, at: u32) -> &[u32] {
        let n = self.lists[at as usize] as usize;
        &self.lists[at as usize + 1..][..n]
    }
    pub fn add_list(&mut self, words: &[u32]) -> u32 {
        let at = self.lists.len() as u32;
        self.lists.push(words.len() as u32);
        self.lists.extend_from_slice(words);
        at
    }
    #[inline]
    pub fn push(&mut self, i: Inst, place: u32) -> Ref {
        self.insts.push(i);
        self.place.push(place);
        Ref::value(self.insts.len() as u32 - 1)
    }
    pub fn begin(&mut self, cold: bool, landing: bool) -> u32 {
        let start = self.insts.len() as u32;
        self.blocks.push(Block { start, end: start, params: 0, cold: cold as u8, landing: landing as u8 });
        self.blocks.len() as u32 - 1
    }
    pub fn end(&mut self) {
        let n = self.insts.len() as u32;
        let b = self.blocks.last_mut().unwrap();
        b.end = n;
        b.params = self.insts[b.start as usize..n as usize].iter().take_while(|i| i.op == Op::Param).count() as u16;
    }
    pub fn int(&mut self, v: i64) -> Ref {
        Ref::int(v).unwrap_or_else(|| self.constant(Const::Bits(v as u64)))
    }
    pub fn constant(&mut self, c: Const) -> Ref {
        // A body has a handful of constants, so a search beats a table.
        let i = self.consts.iter().position(|x| *x == c).unwrap_or_else(|| {
            self.consts.push(c);
            self.consts.len() - 1
        });
        Ref::constant(i as u32)
    }
    pub fn sym(&mut self, s: Sym) -> Ref {
        let i = self.syms.iter().position(|x| *x == s).unwrap_or_else(|| {
            self.syms.push(s);
            self.syms.len() - 1
        });
        Ref::sym(i as u32)
    }
    pub fn add_sig(&mut self, conv: Conv, flags: u8, args: &[Arg], results: &[Arg]) -> Ref {
        let same = |s: &Sig| (s.conv, s.flags) == (conv, flags) && self.sig_args(s) == args && self.sig_results(s) == results;
        let i = self.sigs.iter().position(same).unwrap_or_else(|| {
            let first = self.args.len() as u32;
            self.args.extend_from_slice(args);
            self.args.extend_from_slice(results);
            self.sigs.push(Sig { conv, flags, args: args.len() as u16, results: results.len() as u16, first });
            self.sigs.len() - 1
        });
        Ref::int(i as i64).unwrap()
    }
    pub fn sig(&self, call: &Inst) -> &Sig {
        &self.sigs[(call.b.0 & 0x3fff_ffff) as usize]
    }
    pub fn sig_args(&self, s: &Sig) -> &[Arg] {
        &self.args[s.first as usize..][..s.args as usize]
    }
    pub fn sig_results(&self, s: &Sig) -> &[Arg] {
        &self.args[s.first as usize + s.args as usize..][..s.results as usize]
    }
    pub fn add_type(&mut self, t: Type) -> u32 {
        self.types.iter().position(|x| *x == t).unwrap_or_else(|| {
            self.types.push(t);
            self.types.len() - 1
        }) as u32
    }
    /// From now on `old` is `new`, everywhere. The value `new` must be valid wherever `old` is.
    pub fn replace(&mut self, old: u32, new: Ref) {
        let i = &mut self.insts[old as usize];
        *i = Inst { op: Op::Same, ty: i.ty, aux: 0, a: new, b: Ref::NONE, c: 0 };
    }
    pub fn know(&mut self, value: u32, f: Fact) {
        if self.facts.is_empty() {
            self.facts.push(Fact::default());
        }
        self.fact_of.resize(self.insts.len(), 0);
        let i = self.facts.iter().position(|x| *x == f).unwrap_or_else(|| {
            self.facts.push(f);
            self.facts.len() - 1
        });
        self.fact_of[value as usize] = i as u32;
    }
    #[inline]
    pub fn fact(&self, value: u32) -> Fact {
        self.fact_of.get(value as usize).map_or(Fact::default(), |&i| self.facts[i as usize])
    }

    /// Visit the operands of an instruction in order, including its list.
    pub fn inputs(&self, i: &Inst, mut f: impl FnMut(Ref)) {
        let [x, y, z] = i.op.operands();
        if x {
            f(i.a);
        }
        if y {
            f(i.b);
        }
        if z {
            f(Ref(i.c));
        }
        if i.op.has_list() {
            let l = self.list(i.c);
            self.list_operands(i, |k| f(Ref(l[k])));
        }
    }

    /// Which words of the list of `i` are numbers of blocks.
    pub fn list_blocks(&self, i: &Inst, mut f: impl FnMut(usize)) {
        if !matches!(i.op, Op::Invoke | Op::Jump | Op::Branch | Op::Switch) {
            return;
        }
        let l = self.list(i.c);
        let mut k = if i.op == Op::Invoke { 1 + l[0] as usize } else { 0 };
        while k < l.len() {
            f(k);
            k += 2 + l[k + 1] as usize + (i.op == Op::Switch) as usize;
        }
    }

    /// Whether word `k` of the list of `i` is an operand rather than a block, a case or a count.
    pub fn list_operands(&self, i: &Inst, mut f: impl FnMut(usize)) {
        let l = self.list(i.c);
        let edge = |mut k: usize, f: &mut dyn FnMut(usize)| {
            let n = l[k + 1] as usize;
            k += 2;
            (k..k + n).for_each(f);
            k + n
        };
        match i.op {
            Op::Call | Op::Return => (0..l.len()).for_each(f),
            Op::Invoke => {
                let n = l[0] as usize;
                (1..1 + n).for_each(&mut f);
                let k = edge(1 + n, &mut f);
                edge(k, &mut f);
            }
            Op::Jump => {
                edge(0, &mut f);
            }
            Op::Branch => {
                let k = edge(0, &mut f);
                edge(k, &mut f);
            }
            // Edge for all other values, then value and edge. The value is a constant.
            Op::Switch => {
                let mut k = edge(0, &mut f);
                while k < l.len() {
                    f(k);
                    k = edge(k + 1, &mut f);
                }
            }
            _ => {}
        }
    }

    /// The edges of a block's last instruction: target, arguments, how many parameters come before them, whether it is the exception edge.
    pub fn edges(&self, i: &Inst, mut f: impl FnMut(u32, &[u32], u32, bool)) {
        if !matches!(i.op, Op::Invoke | Op::Jump | Op::Branch | Op::Switch) {
            return;
        }
        let l = self.list(i.c);
        let mut k = if i.op == Op::Invoke { 1 + l[0] as usize } else { 0 };
        let mut n = 0;
        while k < l.len() {
            if i.op == Op::Switch && n > 0 {
                k += 1;
            }
            let args = l[k + 1] as usize;
            let (before, unwinds) = match (i.op, n) {
                (Op::Invoke, 0) => (i.aux as u32, false),
                (Op::Invoke, _) => (1, true),
                _ => (0, false),
            };
            f(l[k], &l[k + 2..][..args], before, unwinds);
            k += 2 + args;
            n += 1;
        }
    }

    /// Copies the body in order into `out`. Drops what nobody needs and every `Same`. Passes are written as such copies:
    /// `change` sees each instruction with its new operands and may alter it.
    pub fn copy_into(&self, out: &mut Body, map: &mut Vec<Ref>, uses: &mut Vec<u32>, mut change: impl FnMut(&mut Body, Inst) -> Inst) {
        out.clear();
        self.count_uses(uses);
        map.clear();
        map.resize(self.insts.len(), Ref::NONE);
        self.copy_tables(out);
        let facts = !self.fact_of.is_empty();
        // Values stand before their uses, and a back edge names a block and not its parameters, so one walk is enough.
        for b in &self.blocks {
            out.begin(b.cold != 0, false);
            out.blocks.last_mut().unwrap().landing = b.landing;
            for n in b.start..b.end {
                let mut i = self.insts[n as usize];
                if i.op == Op::Same {
                    map[n as usize] = renamed(map, i.a);
                    continue;
                }
                let volatile = i.op == Op::Load && i.aux & (Mem::ORDER | Mem::VOLATILE) != 0;
                if uses[n as usize] == 0 && !i.op.acts() && !volatile {
                    continue;
                }
                self.rename(&mut i, map, out);
                let i = change(out, i);
                if i.op == Op::Same {
                    map[n as usize] = i.a;
                    continue;
                }
                let new = out.push(i, self.place[n as usize]);
                if facts {
                    // `change` may have added instructions in front.
                    out.fact_of.resize(new.0 as usize, 0);
                    out.fact_of.push(self.fact_of[n as usize]);
                }
                map[n as usize] = new;
            }
            out.end();
        }
    }

    /// Gives `i` its new operands and moves its list to `out`.
    fn rename(&self, i: &mut Inst, map: &[Ref], out: &mut Body) {
        let [a, b, c] = i.op.operands();
        if a {
            i.a = renamed(map, i.a);
        }
        if b {
            i.b = renamed(map, i.b);
        }
        if c {
            i.c = renamed(map, Ref(i.c)).0;
        }
        if i.op.has_list() {
            let at = out.lists.len();
            let l = self.list(i.c);
            out.lists.push(l.len() as u32);
            out.lists.extend_from_slice(l);
            self.list_operands(i, |k| out.lists[at + 1 + k] = renamed(map, Ref(l[k])).0);
            i.c = at as u32;
        }
    }

    fn copy_tables(&self, out: &mut Body) {
        out.needs = self.needs;
        out.consts.extend_from_slice(&self.consts);
        out.syms.extend_from_slice(&self.syms);
        out.slots.extend_from_slice(&self.slots);
        out.types.extend_from_slice(&self.types);
        out.sigs.extend_from_slice(&self.sigs);
        out.args.extend_from_slice(&self.args);
        out.facts.extend_from_slice(&self.facts);
    }

    /// An instruction whose operand is missing: a value was dropped that somebody still reads. The next pass would compute with nothing.
    pub fn lost(&self) -> bool {
        /// By op: a, b and c as bits, where they are operands.
        static READS: [u8; 256] = {
            let (mut t, mut k) = ([0; 256], 0);
            while k < Op::ALL.len() {
                let op = Op::ALL[k];
                let [x, y, z] = op.operands();
                t[op as usize] = if matches!(op, Op::Watch) { 0 } else { x as u8 | (y as u8) << 1 | (z as u8) << 2 };
                k += 1;
            }
            t
        };
        let none = |x: u32| (x == Ref::NONE.0) as u8;
        // Without a way out in the middle, so that many are looked at together. Lists that nobody names any more count only if one does.
        self.insts.iter().fold(0, |n, i| n | READS[i.op as usize] & (none(i.a.0) | none(i.b.0) << 1 | none(i.c) << 2)) != 0
            || self.lists.iter().fold(false, |n, &x| n | (x == Ref::NONE.0)) && self.insts.iter().any(|i| i.op.has_list() && self.list(i.c).contains(&Ref::NONE.0))
    }
    pub fn count_uses(&self, uses: &mut Vec<u32>) {
        uses.clear();
        uses.resize(self.insts.len(), 0);
        let add = |r: Ref, uses: &mut [u32]| {
            if r.0 < 1 << 30 {
                uses[r.0 as usize] += 1;
            }
        };
        for i in &self.insts {
            let [a, b, c] = i.op.operands();
            if a && i.op != Op::Watch {
                add(i.a, uses);
            }
            if b {
                add(i.b, uses);
            }
            if c {
                add(Ref(i.c), uses);
            }
            if i.op.has_list() {
                let l = self.list(i.c);
                self.list_operands(i, |k| add(Ref(l[k]), uses));
            }
        }
    }

    pub fn is_template(&self) -> bool {
        self.consts.iter().any(|c| !matches!(c, Const::Bits(_)))
            || self.syms.iter().any(|s| !matches!(s, Sym::Global(_)))
            || self.types.iter().any(|t| matches!(t, Type::Param(_)))
            || self.slots.iter().any(|s| !matches!((s.size, s.align), (Const::Bits(_), Const::Bits(_))))
    }

    /// One copy of a template. Only the tables change, so the cost does not depend on the number of instructions.
    pub fn fill(&mut self, f: &Fill) {
        let answer = |c: Const| match c {
            Const::Bits(_) => c,
            Const::SizeOf(t) => Const::Bits(f.types[t as usize].0),
            Const::AlignOf(t) => Const::Bits(f.types[t as usize].1),
            Const::StrideOf(t) => Const::Bits(f.types[t as usize].2),
        };
        self.consts.iter_mut().for_each(|c| *c = answer(*c));
        self.slots.iter_mut().for_each(|s| *s = Slot { size: answer(s.size), align: answer(s.align) });
        for t in &mut self.types {
            if let Type::Param(p) = *t {
                *t = Type::Known(f.known[p as usize]);
            }
        }
        for s in &mut self.syms {
            *s = match *s {
                Sym::Method(t, m) => Sym::Global((f.method)(t, m)),
                Sym::Drop(t) => Sym::Global((f.drop)(t)),
                g => g,
            };
        }
    }

    /// Two bodies with the same hash do the same. Places do not count.
    pub fn hash(&self) -> u64 {
        let mut h = Mix(self.insts.len() as u64);
        for i in &self.insts {
            h.add((i.op as u64) << 56 | (i.ty as u64) << 48 | (i.aux as u64) << 32 | i.a.0 as u64);
            h.add((i.b.0 as u64) << 32 | i.c as u64);
        }
        for b in &self.blocks {
            h.add((b.end as u64) << 32 | (b.cold as u64) << 8 | b.landing as u64);
        }
        self.lists.iter().for_each(|&w| h.add(w as u64));
        let of = |c: Const| match c {
            Const::Bits(v) => [0, v],
            Const::SizeOf(t) => [1, t as u64],
            Const::AlignOf(t) => [2, t as u64],
            Const::StrideOf(t) => [3, t as u64],
        };
        for c in self.consts.iter().copied().chain(self.slots.iter().flat_map(|s| [s.size, s.align])) {
            of(c).into_iter().for_each(|v| h.add(v));
        }
        for s in &self.syms {
            match *s {
                Sym::Global(g) => [4, g, 0],
                Sym::Method(t, m) => [5, t as u64, m as u64],
                Sym::Drop(t) => [6, t as u64, 0],
            }
            .into_iter()
            .for_each(|v| h.add(v));
        }
        for t in &self.types {
            match *t {
                Type::Param(p) => [7, p as u64],
                Type::Known(k) => [8, k],
            }
            .into_iter()
            .for_each(|v| h.add(v));
        }
        if self.needs != 0 {
            h.add(9 << 56 | self.needs as u64);
        }
        for s in &self.sigs {
            h.add((s.conv as u64) << 48 | (s.flags as u64) << 32 | (s.args as u64) << 16 | s.results as u64);
        }
        for a in &self.args {
            h.add((a.size as u64) << 32 | (a.align as u64) << 16 | (a.how as u64) << 8 | a.ty as u64);
        }
        for f in self.fact_of.iter().map(|&i| self.facts[i as usize]) {
            [f.lo, f.hi, f.flags as u64].into_iter().for_each(|v| h.add(v));
        }
        h.0
    }
}

fn renamed(map: &[Ref], r: Ref) -> Ref {
    if r.0 < 1 << 30 { map[r.0 as usize] } else { r }
}

struct Mix(u64);
impl Mix {
    fn add(&mut self, v: u64) {
        let m = (self.0 ^ v) as u128 * 0x9e37_79b9_7f4a_7c15;
        self.0 = (m as u64) ^ (m >> 64) as u64;
    }
}
