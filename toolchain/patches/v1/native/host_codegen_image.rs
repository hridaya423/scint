use std::env::consts::{DLL_PREFIX, DLL_SUFFIX};
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

const PLUGIN_PREFIX: &str = "hostcodegen-";
const WINDOW: usize = 4096;

/// The host image layout accepted for the code generator shared library.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ImageKind {
    ElfX86_64,
    MachOArm64,
    PeX8664,
}

impl ImageKind {
    pub(super) fn for_host_triple(triple: &str) -> Option<Self> {
        match triple {
            "x86_64-unknown-linux-gnu" => Some(Self::ElfX86_64),
            "aarch64-apple-darwin" => Some(Self::MachOArm64),
            "x86_64-pc-windows-msvc" => Some(Self::PeX8664),
            _ => None,
        }
    }

    pub(super) fn validate(self, path: &Path) -> bool {
        is_complete_library(path, self)
    }
}

/// Whether `name` is the commit-bound library name passed from Cargo to rustc.
pub(super) fn valid_plugin_name(name: &str, commit: &str) -> bool {
    let Some(hash) = name
        .strip_prefix(commit)
        .and_then(|rest| rest.strip_prefix('-'))
    else {
        return false;
    };
    hash.len() == 16 && hash.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// The plugin's `COMMIT-HASH` name under the host's library naming convention.
pub(super) fn plugin_name<'a>(
    file_name: &'a str,
    prefix: &str,
    suffix: &str,
    commit: &str,
) -> Option<&'a str> {
    let name = file_name
        .strip_prefix(prefix)?
        .strip_prefix(PLUGIN_PREFIX)?
        .strip_suffix(suffix)?;
    valid_plugin_name(name, commit).then_some(name)
}

/// The single complete plugin in `folder` whose name binds it to `commit`.
pub(super) fn installed_plugin_for_host(
    host: &str,
    folder: &Path,
    commit: &str,
) -> Option<(String, PathBuf)> {
    let kind = ImageKind::for_host_triple(host)?;
    installed_plugin(folder, kind, commit)
}

pub(super) fn installed_plugin(
    folder: &Path,
    kind: ImageKind,
    commit: &str,
) -> Option<(String, PathBuf)> {
    installed_plugin_with(folder, kind, commit, DLL_PREFIX, DLL_SUFFIX)
}

pub(super) fn installed_plugin_with(
    folder: &Path,
    kind: ImageKind,
    commit: &str,
    prefix: &str,
    suffix: &str,
) -> Option<(String, PathBuf)> {
    let mut found = fs::read_dir(folder).ok()?.filter_map(|entry| {
        let entry = entry.ok()?;
        let file_name = entry.file_name().into_string().ok()?;
        let name = plugin_name(&file_name, prefix, suffix, commit)?;
        Some((name.to_owned(), entry.path()))
    });
    let (name, path) = found.next()?;
    (found.next().is_none() && kind.validate(&path)).then_some((name, path))
}

struct Reader<R: Read + Seek> {
    source: R,
    length: u64,
    start: u64,
    filled: usize,
    buffer: [u8; WINDOW],
}

impl<R: Read + Seek> Reader<R> {
    fn new(source: R, length: u64) -> Self {
        Self {
            source,
            length,
            start: 0,
            filled: 0,
            buffer: [0; WINDOW],
        }
    }

    fn fill(&mut self, offset: u64) -> Option<()> {
        if offset >= self.length {
            return None;
        }
        let size = (self.length - offset).min(WINDOW as u64) as usize;
        self.source.seek(SeekFrom::Start(offset)).ok()?;
        self.source.read_exact(&mut self.buffer[..size]).ok()?;
        self.start = offset;
        self.filled = size;
        Some(())
    }

    fn bytes<const N: usize>(&mut self, offset: u64) -> Option<[u8; N]> {
        let end = offset.checked_add(N as u64)?;
        if N > WINDOW || end > self.length {
            return None;
        }
        if self.filled == 0 || offset < self.start || end > self.start + self.filled as u64 {
            self.fill(offset)?;
        }
        let start = (offset - self.start) as usize;
        self.buffer.get(start..start + N)?.try_into().ok()
    }
}

fn require(condition: bool) -> Option<()> {
    condition.then_some(())
}

fn in_file(offset: u64, size: u64, length: u64) -> bool {
    offset.checked_add(size).is_some_and(|end| end <= length)
}

fn u16_at(bytes: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes(bytes[offset..offset + 2].try_into().unwrap())
}

fn u32_at(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
}

fn u64_at(bytes: &[u8], offset: usize) -> u64 {
    u64::from_le_bytes(bytes[offset..offset + 8].try_into().unwrap())
}

/// Checks the image's headers, tables and load commands through one small read window.
fn is_complete_library(path: &Path, kind: ImageKind) -> bool {
    let Ok(file) = File::open(path) else {
        return false;
    };
    let Ok(length) = file.metadata().map(|metadata| metadata.len()) else {
        return false;
    };
    validate_image(file, length, kind)
}

pub(super) fn validate_image<R: Read + Seek>(source: R, length: u64, kind: ImageKind) -> bool {
    let mut reader = Reader::new(source, length);
    match kind {
        ImageKind::ElfX86_64 => check_elf(&mut reader).is_some(),
        ImageKind::MachOArm64 => check_macho(&mut reader).is_some(),
        ImageKind::PeX8664 => check_pe(&mut reader).is_some(),
    }
}

fn check_elf<R: Read + Seek>(reader: &mut Reader<R>) -> Option<()> {
    require(reader.length >= 64)?;
    let header = reader.bytes::<64>(0)?;
    require(&header[0..4] == b"\x7fELF" && header[4] == 2 && header[5] == 1 && header[6] == 1)?;
    require(u16_at(&header, 16) == 3 && u16_at(&header, 18) == 62)?;
    let phoff = u64_at(&header, 32);
    let shoff = u64_at(&header, 40);
    let phentsize = u16_at(&header, 54);
    let phnum = u16_at(&header, 56);
    let shentsize = u16_at(&header, 58);
    let shnum = u16_at(&header, 60);
    require(
        u16_at(&header, 52) == 64 && phentsize == 56 && shentsize == 64 && phnum != 0 && shnum != 0,
    )?;
    let ph_end = u64::from(phnum)
        .checked_mul(u64::from(phentsize))
        .and_then(|n| phoff.checked_add(n))?;
    let sh_end = u64::from(shnum)
        .checked_mul(u64::from(shentsize))
        .and_then(|n| shoff.checked_add(n))?;
    require(phoff >= 64 && ph_end <= reader.length && shoff >= 64 && sh_end <= reader.length)?;

    for index in 0..u64::from(phnum) {
        let program = reader.bytes::<56>(phoff + index * u64::from(phentsize))?;
        let file_size = u64_at(&program, 32);
        require(file_size == 0 || in_file(u64_at(&program, 8), file_size, reader.length))?;
    }
    for index in 0..u64::from(shnum) {
        let section = reader.bytes::<64>(shoff + index * u64::from(shentsize))?;
        let section_type = u32_at(&section, 4);
        let section_size = u64_at(&section, 32);
        // SHT_NULL and SHT_NOBITS have no file contents.
        require(
            matches!(section_type, 0 | 8)
                || section_size == 0
                || in_file(u64_at(&section, 24), section_size, reader.length),
        )?;
    }
    Some(())
}

fn check_macho<R: Read + Seek>(reader: &mut Reader<R>) -> Option<()> {
    require(reader.length >= 32)?;
    let header = reader.bytes::<32>(0)?;
    require(header[0..4] == [0xcf, 0xfa, 0xed, 0xfe])?;
    let command_count = u32_at(&header, 16);
    let commands_size = u32_at(&header, 20);
    // CPU_TYPE_ARM64, MH_DYLIB, and a nonempty command table.
    require(
        u32_at(&header, 4) == 0x0100_000c
            && u32_at(&header, 12) == 6
            && command_count != 0
            && commands_size != 0,
    )?;
    let commands_end = 32u64.checked_add(u64::from(commands_size))?;
    require(
        commands_end <= reader.length && u64::from(command_count) <= u64::from(commands_size) / 8,
    )?;

    let mut consumed = 0u64;
    for _ in 0..command_count {
        let remaining = u64::from(commands_size) - consumed;
        require(remaining >= 8)?;
        let offset = 32 + consumed;
        let command = reader.bytes::<8>(offset)?;
        let size = u64::from(u32_at(&command, 4));
        require(size >= 8 && size <= remaining && size % 8 == 0)?;
        check_macho_command(reader, offset, u32_at(&command, 0), size)?;
        consumed += size;
    }
    require(consumed == u64::from(commands_size))
}

fn check_macho_command<R: Read + Seek>(
    reader: &mut Reader<R>,
    offset: u64,
    kind: u32,
    size: u64,
) -> Option<()> {
    let length = reader.length;
    match kind {
        // LC_SEGMENT_64
        0x19 => {
            require(size >= 72)?;
            let segment = reader.bytes::<72>(offset)?;
            let file_offset = u64_at(&segment, 40);
            let file_size = u64_at(&segment, 48);
            let section_count = u32_at(&segment, 64);
            let expected = u64::from(section_count)
                .checked_mul(80)
                .and_then(|n| n.checked_add(72))?;
            require(
                size == expected
                    && file_offset <= length
                    && in_file(file_offset, file_size, length),
            )?;
            let segment_end = file_offset.checked_add(file_size)?;
            for index in 0..u64::from(section_count) {
                let section = reader.bytes::<80>(offset + 72 + index * 80)?;
                let section_size = u64_at(&section, 40);
                let section_offset = u64::from(u32_at(&section, 48));
                // S_ZEROFILL, S_GB_ZEROFILL and S_THREAD_LOCAL_ZEROFILL occupy no file bytes.
                let has_file_bytes = !matches!(u32_at(&section, 64) & 0xff, 0x1 | 0xc | 0x12);
                if has_file_bytes && section_size > 0 {
                    let end = section_offset.checked_add(section_size)?;
                    require(section_offset >= file_offset && end <= segment_end && end <= length)?;
                }
            }
            Some(())
        }
        // LC_SYMTAB
        0x2 => {
            require(size >= 24)?;
            let command = reader.bytes::<24>(offset)?;
            require(
                in_file(
                    u64::from(u32_at(&command, 8)),
                    u64::from(u32_at(&command, 12)) * 16,
                    length,
                ) && in_file(
                    u64::from(u32_at(&command, 16)),
                    u64::from(u32_at(&command, 20)),
                    length,
                ),
            )?;
            Some(())
        }
        // LC_DYSYMTAB
        0xb => require(size >= 80),
        // LC_DYLD_INFO and LC_DYLD_INFO_ONLY
        0x22 | 0x8000_0022 => {
            require(size >= 48)?;
            let command = reader.bytes::<48>(offset)?;
            for pair in 0..5 {
                let start = 8 + pair * 8;
                require(in_file(
                    u64::from(u32_at(&command, start)),
                    u64::from(u32_at(&command, start + 4)),
                    length,
                ))?;
            }
            Some(())
        }
        // LC_CODE_SIGNATURE, LC_SEGMENT_SPLIT_INFO, LC_FUNCTION_STARTS, LC_DATA_IN_CODE,
        // LC_DYLIB_CODE_SIGN_DRS, LC_LINKER_OPTIMIZATION_HINT, LC_DYLD_EXPORTS_TRIE,
        // LC_DYLD_CHAINED_FIXUPS
        0x1d | 0x1e | 0x26 | 0x29 | 0x2b | 0x2e | 0x8000_0033 | 0x8000_0034 => {
            require(size >= 16)?;
            let command = reader.bytes::<16>(offset)?;
            require(in_file(
                u64::from(u32_at(&command, 8)),
                u64::from(u32_at(&command, 12)),
                length,
            ))?;
            Some(())
        }
        _ => Some(()),
    }
}

fn check_pe<R: Read + Seek>(reader: &mut Reader<R>) -> Option<()> {
    require(reader.length >= 64)?;
    let dos = reader.bytes::<64>(0)?;
    require(&dos[0..2] == b"MZ")?;
    let pe_offset = u64::from(u32_at(&dos, 0x3c));
    require(pe_offset >= 64 && in_file(pe_offset, 24, reader.length))?;
    let coff = reader.bytes::<24>(pe_offset)?;
    require(&coff[0..4] == b"PE\0\0")?;
    let section_count = u16_at(&coff, 6);
    let optional_size = u16_at(&coff, 20);
    // IMAGE_FILE_MACHINE_AMD64, IMAGE_FILE_DLL.
    require(
        u16_at(&coff, 4) == 0x8664
            && u16_at(&coff, 22) & 0x2000 != 0
            && section_count != 0
            && optional_size >= 112,
    )?;
    let optional_offset = pe_offset + 24;
    let optional_end = optional_offset + u64::from(optional_size);
    require(optional_end <= reader.length)?;
    let optional = reader.bytes::<112>(optional_offset)?;
    require(u16_at(&optional, 0) == 0x20b)?; // PE32+
    let size_of_headers = u64::from(u32_at(&optional, 60));
    let directory_count = u32_at(&optional, 108);
    let section_table_size = u64::from(section_count).checked_mul(40)?;
    let section_table_end = optional_end.checked_add(section_table_size)?;
    require(
        section_table_end <= reader.length
            && size_of_headers >= section_table_end
            && size_of_headers <= reader.length,
    )?;
    let available_directories = (u64::from(optional_size) - 112) / 8;
    require(u64::from(directory_count) <= available_directories)?;
    if directory_count > 4 {
        // The certificate table is the only data directory that is a file offset.
        let certificate = reader.bytes::<8>(optional_offset + 112 + 4 * 8)?;
        let certificate_size = u64::from(u32_at(&certificate, 4));
        require(
            certificate_size == 0
                || u32_at(&certificate, 0) != 0
                    && in_file(
                        u64::from(u32_at(&certificate, 0)),
                        certificate_size,
                        reader.length,
                    ),
        )?;
    }
    for index in 0..u64::from(section_count) {
        let section = reader.bytes::<40>(optional_end + index * 40)?;
        let raw_size = u64::from(u32_at(&section, 16));
        let raw_offset = u64::from(u32_at(&section, 20));
        require(raw_size == 0 || raw_offset != 0 && in_file(raw_offset, raw_size, reader.length))?;
    }
    Some(())
}
