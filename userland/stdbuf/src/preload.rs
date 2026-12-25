//! The library that `stdbuf` loads into another program on Linux.
//!
//! LD_PRELOAD names it, and the program's own loader (ld.so(8)) calls its one
//! function before `main`. The function reads _STDBUF_I, _STDBUF_O, and _STDBUF_E
//! and calls setvbuf(3) for the streams they name. It takes every C function from
//! the program's own C library, so one file serves each of them.
//!
//! `stdbuf` is one file and installs no library, so it makes the bytes itself. The
//! layout follows the ELF specification (gABI) and the psABI supplements for
//! AArch64 and x86-64. The code is assembled from the instructions beside it.
use std::{
    ffi::{OsStr, OsString},
    fs::{self, File},
    io::{self, Write},
    os::unix::{
        ffi::{OsStrExt, OsStringExt},
        fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
};

/// Where the code starts. The rows and messages that it reads stand before it.
const START: usize = 0x500;
const ROWS: usize = START - 0x100;
/// "failed to allocate", with the setting as the first argument.
const FULL: usize = START - 0xa0;
/// "invalid", with the setting and the name of the stream.
const BAD: usize = START - 0x40;
/// The writable part of the file, and how much higher it is in memory, so that no
/// page is both writable and executable, whatever the size of a page.
const DATA: usize = START + 0x100;
const SHIFT: usize = 0x10000;
/// What the loader fills in, in the order of the slots at `DATA`.
const SYMBOLS: [&str; 8] = [
    "getenv", "strtoul", "malloc", "setvbuf", "dprintf", "stdin", "stdout", "stderr",
];
/// Each setting, its stream's name in a message, and its stream's slot.
const STREAMS: [(&str, &str, u64); 3] = [
    ("_STDBUF_E", "stderr", 7 * 8),
    ("_STDBUF_I", "stdin", 5 * 8),
    ("_STDBUF_O", "stdout", 6 * 8),
];

#[cfg(target_arch = "aarch64")]
mod machine {
    /// EM_AARCH64, R_AARCH64_GLOB_DAT, and R_AARCH64_RELATIVE.
    pub const ID: u16 = 183;
    pub const SYMBOL: u64 = 1025;
    pub const RELATIVE: u64 = 1027;
    #[rustfmt::skip]
    const CODE: [u32; 62] = [
        // start:
        0xa9bc7bfd, // stp x29, x30, [sp, #-0x40]!
        0x910003fd, // mov x29, sp
        0xa90153f3, // stp x19, x20, [sp, #0x10]
        0xa9025bf5, // stp x21, x22, [sp, #0x20]
        0xf9001bf7, // str x23, [sp, #0x30]
        0x10fff773, // adr x19, ROWS
        0x10080754, // adr x20, DATA + SHIFT
        0xd2800075, // mov x21, #0x3
        // next: The next row.
        0xaa1303e0, // mov x0, x19
        0xf9400288, // ldr x8, [x20]
        0xd63f0100, // blr x8
        0xb4000440, // cbz x0, skip
        0xaa0003f6, // mov x22, x0
        0x39400008, // ldrb w8, [x0]
        0x7101311f, // cmp w8, #0x4c
        0x54000280, // b.eq line
        0x5100c108, // sub w8, w8, #0x30
        0x7100251f, // cmp w8, #0x9
        0x54000468, // b.hi bad
        0x9100e3e1, // add x1, sp, #0x38
        0x52800142, // mov w2, #0xa
        0xf9400688, // ldr x8, [x20, #0x8]
        0xd63f0100, // blr x8
        0xf9401fe8, // ldr x8, [sp, #0x38]
        0x39400108, // ldrb w8, [x8]
        0x35000388, // cbnz w8, bad
        0xaa0003f7, // mov x23, x0
        0xb4000140, // cbz x0, none
        0xf9400a88, // ldr x8, [x20, #0x10]
        0xd63f0100, // blr x8
        0xb4000320, // cbz x0, full
        0xaa0003e1, // mov x1, x0
        0x52800002, // mov w2, #0x0
        0xaa1703e3, // mov x3, x23
        0x14000006, // b set
        // line: L
        0x52800022, // mov w2, #0x1
        0x14000002, // b plain
        // none: 0
        0x52800042, // mov w2, #0x2
        // plain:
        0xd2800001, // mov x1, #0x0
        0xd2800003, // mov x3, #0x0
        // set: setvbuf(*stream, buffer, mode, size)
        0xf9400e68, // ldr x8, [x19, #0x18]
        0xf8686a88, // ldr x8, [x20, x8]
        0xf9400100, // ldr x0, [x8]
        0xf9400e88, // ldr x8, [x20, #0x18]
        0xd63f0100, // blr x8
        // skip:
        0x91008273, // add x19, x19, #0x20
        0xf10006b5, // subs x21, x21, #0x1
        0x54fffb21, // b.ne next
        0xf9401bf7, // ldr x23, [sp, #0x30]
        0xa9425bf5, // ldp x21, x22, [sp, #0x20]
        0xa94153f3, // ldp x19, x20, [sp, #0x10]
        0xa8c47bfd, // ldp x29, x30, [sp], #0x40
        0xd65f03c0, // ret
        // bad:
        0x10fff761, // adr x1, BAD
        0x14000002, // b say
        // full:
        0x10fff421, // adr x1, FULL
        // say: dprintf(2, message, setting, stream)
        0x52800040, // mov w0, #0x2
        0xaa1603e2, // mov x2, x22
        0x91004263, // add x3, x19, #0x10
        0xf9401288, // ldr x8, [x20, #0x20]
        0xd63f0100, // blr x8
        0x17fffff0, // b skip
    ];
    pub fn code() -> Vec<u8> {
        CODE.iter().flat_map(|word| word.to_le_bytes()).collect()
    }
}

#[cfg(target_arch = "x86_64")]
mod machine {
    /// EM_X86_64, R_X86_64_GLOB_DAT, and R_X86_64_RELATIVE.
    pub const ID: u16 = 62;
    pub const SYMBOL: u64 = 6;
    pub const RELATIVE: u64 = 8;
    #[rustfmt::skip]
    const CODE: [u8; 200] = [
        // start:
        0x53,                                      // push rbx
        0x55,                                      // push rbp
        0x41, 0x54,                                // push r12
        0x41, 0x55,                                // push r13
        0x41, 0x56,                                // push r14
        0x48, 0x83, 0xec, 0x10,                    // sub rsp, 0x10
        0x48, 0x8d, 0x2d, 0xed, 0xfe, 0xff, 0xff,  // lea rbp, [rip -> ROWS]
        0x48, 0x8d, 0x1d, 0xe6, 0x00, 0x01, 0x00,  // lea rbx, [rip -> DATA + SHIFT]
        0x41, 0xbc, 0x03, 0x00, 0x00, 0x00,        // mov r12d, 0x3
        // next: The next row.
        0x48, 0x89, 0xef,                          // mov rdi, rbp
        0xff, 0x13,                                // call qword ptr [rbx]
        0x48, 0x85, 0xc0,                          // test rax, rax
        0x74, 0x65,                                // je skip
        0x49, 0x89, 0xc5,                          // mov r13, rax
        0x0f, 0xb6, 0x08,                          // movzx ecx, byte ptr [rax]
        0x83, 0xf9, 0x4c,                          // cmp ecx, 0x4c
        0x74, 0x3c,                                // je line
        0x83, 0xe9, 0x30,                          // sub ecx, 0x30
        0x83, 0xf9, 0x09,                          // cmp ecx, 0x9
        0x77, 0x68,                                // ja bad
        0x48, 0x89, 0xc7,                          // mov rdi, rax
        0x48, 0x89, 0xe6,                          // mov rsi, rsp
        0xba, 0x0a, 0x00, 0x00, 0x00,              // mov edx, 0xa
        0xff, 0x53, 0x08,                          // call qword ptr [rbx + 0x8]
        0x48, 0x8b, 0x0c, 0x24,                    // mov rcx, qword ptr [rsp]
        0x80, 0x39, 0x00,                          // cmp byte ptr [rcx], 0x0
        0x75, 0x51,                                // jne bad
        0x49, 0x89, 0xc6,                          // mov r14, rax
        0x48, 0x85, 0xc0,                          // test rax, rax
        0x74, 0x1c,                                // je none
        0x48, 0x89, 0xc7,                          // mov rdi, rax
        0xff, 0x53, 0x10,                          // call qword ptr [rbx + 0x10]
        0x48, 0x85, 0xc0,                          // test rax, rax
        0x74, 0x47,                                // je full
        0x48, 0x89, 0xc6,                          // mov rsi, rax
        0x31, 0xd2,                                // xor edx, edx
        0x4c, 0x89, 0xf1,                          // mov rcx, r14
        0xeb, 0x10,                                // jmp set
        // line: L
        0xba, 0x01, 0x00, 0x00, 0x00,              // mov edx, 0x1
        0xeb, 0x05,                                // jmp plain
        // none: 0
        0xba, 0x02, 0x00, 0x00, 0x00,              // mov edx, 0x2
        // plain:
        0x31, 0xf6,                                // xor esi, esi
        0x31, 0xc9,                                // xor ecx, ecx
        // set: setvbuf(*stream, buffer, mode, size)
        0x48, 0x8b, 0x45, 0x18,                    // mov rax, qword ptr [rbp + 0x18]
        0x48, 0x8b, 0x04, 0x03,                    // mov rax, qword ptr [rbx + rax]
        0x48, 0x8b, 0x38,                          // mov rdi, qword ptr [rax]
        0xff, 0x53, 0x18,                          // call qword ptr [rbx + 0x18]
        // skip:
        0x48, 0x83, 0xc5, 0x20,                    // add rbp, 0x20
        0x41, 0xff, 0xcc,                          // dec r12d
        0x75, 0x88,                                // jne next
        0x48, 0x83, 0xc4, 0x10,                    // add rsp, 0x10
        0x41, 0x5e,                                // pop r14
        0x41, 0x5d,                                // pop r13
        0x41, 0x5c,                                // pop r12
        0x5d,                                      // pop rbp
        0x5b,                                      // pop rbx
        0xc3,                                      // ret
        // bad:
        0x48, 0x8d, 0x35, 0x14, 0xff, 0xff, 0xff,  // lea rsi, BAD
        0xeb, 0x07,                                // jmp say
        // full:
        0x48, 0x8d, 0x35, 0xab, 0xfe, 0xff, 0xff,  // lea rsi, FULL
        // say: dprintf(2, message, setting, stream)
        0xbf, 0x02, 0x00, 0x00, 0x00,              // mov edi, 0x2
        0x4c, 0x89, 0xea,                          // mov rdx, r13
        0x48, 0x8d, 0x4d, 0x10,                    // lea rcx, [rbp + 0x10]
        0x31, 0xc0,                                // xor eax, eax
        0xff, 0x53, 0x20,                          // call qword ptr [rbx + 0x20]
        0xeb, 0xc7,                                // jmp skip
    ];
    pub fn code() -> Vec<u8> {
        CODE.to_vec()
    }
}

/// Write numbers of eight bytes at an offset.
fn words(file: &mut [u8], at: usize, values: &[u64]) {
    for (slot, value) in file[at..].chunks_exact_mut(8).zip(values) {
        slot.copy_from_slice(&value.to_le_bytes());
    }
}

fn text(file: &mut [u8], at: usize, bytes: &str) {
    file[at..at + bytes.len()].copy_from_slice(bytes.as_bytes());
}

/// The library's bytes.
fn library() -> Vec<u8> {
    const HEADERS: usize = 64;
    const TABLE: usize = 0x120;
    const NAMES: usize = 0x200;
    const HASH: usize = 0x250;
    const RELOCATIONS: usize = 0x280;
    const INIT: usize = DATA + 8 * SYMBOLS.len();
    const DYNAMIC: usize = INIT + 16;
    let moved = |at: usize| (at + SHIFT) as u64;

    let dynamic: Vec<u64> = [
        (4, HASH as u64),                     // DT_HASH
        (5, NAMES as u64),                    // DT_STRTAB
        (6, TABLE as u64),                    // DT_SYMTAB
        (7, RELOCATIONS as u64),              // DT_RELA
        (8, 24 * (SYMBOLS.len() as u64 + 1)), // DT_RELASZ
        (9, 24),                              // DT_RELAENT
        (10, (HASH - NAMES) as u64),          // DT_STRSZ
        (11, 24),                             // DT_SYMENT
        (25, moved(INIT)),                    // DT_INIT_ARRAY
        (27, 8),                              // DT_INIT_ARRAYSZ
        (0, 0),                               // DT_NULL
    ]
    .into_iter()
    .flat_map(|(tag, value)| [tag, value])
    .collect();
    let end = DYNAMIC + 8 * dynamic.len();

    let mut file = vec![0; end];
    file[..7].copy_from_slice(b"\x7fELF\x02\x01\x01");
    let half = |value: u16| value.to_le_bytes();
    file[16..18].copy_from_slice(&half(3)); // ET_DYN
    file[18..20].copy_from_slice(&half(machine::ID));
    file[20..24].copy_from_slice(&1u32.to_le_bytes());
    words(&mut file, 32, &[HEADERS as u64]);
    for (at, value) in [(52, 64), (54, 56), (56, 4), (58, 64)] {
        file[at..at + 2].copy_from_slice(&half(value));
    }

    // Program headers: the type and flags, then the place, size, and alignment.
    let (code, data) = (DATA as u64, (end - DATA) as u64);
    let table = (end - DYNAMIC) as u64;
    let (load, dynamic_part, stack) = (1, 2, 0x6474_e551);
    let (execute, write, read) = (1u64 << 32, 2u64 << 32, 4u64 << 32);
    let parts = [
        (load | read | execute, 0, 0, code, 0x10000),
        (load | read | write, DATA, moved(DATA), data, 0x10000),
        (
            dynamic_part | read | write,
            DYNAMIC,
            moved(DYNAMIC),
            table,
            8,
        ),
        // Without this part, a loader makes the program's stack executable.
        (stack | read | write, 0, 0, 0, 16),
    ];
    for (i, (kind, from, to, size, align)) in parts.into_iter().enumerate() {
        let part = [kind, from as u64, to, to, size, size, align];
        words(&mut file, HEADERS + 56 * i, &part);
    }

    // One bucket, which leads nowhere: the library offers no symbols.
    file[HASH] = 1;
    file[HASH + 4] = SYMBOLS.len() as u8 + 1;
    let mut name = 1;
    for (i, symbol) in SYMBOLS.into_iter().enumerate() {
        text(&mut file, NAMES + name, symbol);
        // STB_GLOBAL, and undefined here.
        let global = 1u64 << 36;
        words(&mut file, TABLE + 24 * (i + 1), &[global | name as u64]);
        let filled = [
            moved(DATA + 8 * i),
            (i as u64 + 1) << 32 | machine::SYMBOL,
            0,
        ];
        words(&mut file, RELOCATIONS + 24 * i, &filled);
        name += symbol.len() + 1;
    }
    let start = [moved(INIT), machine::RELATIVE, START as u64];
    words(&mut file, RELOCATIONS + 24 * SYMBOLS.len(), &start);

    for (i, (setting, stream, slot)) in STREAMS.into_iter().enumerate() {
        text(&mut file, ROWS + 32 * i, setting);
        text(&mut file, ROWS + 32 * i + 16, stream);
        words(&mut file, ROWS + 32 * i + 24, &[slot]);
    }
    text(
        &mut file,
        FULL,
        "failed to allocate a %s byte stdio buffer\n",
    );
    text(&mut file, BAD, "invalid buffering mode %s for %s\n");
    words(&mut file, DYNAMIC, &dynamic);
    let code = machine::code();
    file[START..START + code.len()].copy_from_slice(&code);
    file
}

/// Each kind of processor has a file of its own, for machines can share a home folder.
const NAME: &str = if cfg!(target_arch = "aarch64") {
    "libstdbuf-aarch64.so"
} else {
    "libstdbuf-x86_64.so"
};

/// Whether only this user and root can put something else in this place, now and later.
/// The path has no links.
fn safe(path: &Path) -> bool {
    let user = bu_sys::user_ids().1;
    path.ancestors().all(|part| {
        fs::symlink_metadata(part)
            .is_ok_and(|m| (m.uid() == 0 || m.uid() == user) && m.mode() & 0o022 == 0)
    })
}

/// The library as a file of this user, made when it is not there.
fn kept(library: &[u8], home: &Path) -> io::Result<PathBuf> {
    // ST_NOEXEC of statvfs(3), from the libc crate: a loader could not map the file.
    const NO_PROGRAMS: i64 = 8;
    let refused = || io::Error::from(io::ErrorKind::PermissionDenied);
    if !home.is_absolute() || !safe(&home.canonicalize()?) {
        return Err(refused());
    }
    let folder = home.join(".cache/wonderland");
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&folder)?;
    let folder = folder.canonicalize()?;
    // The loader splits LD_PRELOAD at some of these, and replaces what follows a $.
    let special = |b: &u8| b.is_ascii_whitespace() || b":$".contains(b);
    if !safe(&folder)
        || folder.as_os_str().as_bytes().iter().any(special)
        || bu_sys::statfs(&folder)?.f_flags & NO_PROGRAMS != 0
    {
        return Err(refused());
    }
    let path = folder.join(NAME);
    if safe(&path) && fs::read(&path).is_ok_and(|found| found == library) {
        return Ok(path);
    }
    let new = folder.join(format!("{NAME}.{}", std::process::id()));
    let mut file = File::options()
        .write(true)
        .create_new(true)
        .mode(0o644)
        .open(&new)?;
    let made = file
        .write_all(library)
        .and_then(|()| fs::rename(&new, &path));
    if made.is_err() {
        let _ = fs::remove_file(&new);
    }
    made.map(|()| path)
}

/// The library as a file in memory, whose descriptor stays open in the program and in
/// those that it starts. The path names whichever process reads it: one with a process ID
/// would lead to a stranger's file once that process has ended and its ID is used again.
fn held(library: &[u8]) -> io::Result<PathBuf> {
    // A number that neither a script nor a program with many files is likely to use.
    let fd = bu_sys::memory_file(c"libstdbuf.so", library, 900)?;
    let path = PathBuf::from(format!("/proc/self/fd/{fd}"));
    fs::metadata(&path)?;
    Ok(path)
}

/// The value of LD_PRELOAD with the library in it, or None where the program could
/// not open the library.
///
/// Every program that the program starts gets this value too, also long after both have
/// ended, so nobody else may ever be able to put another library in this place.
pub fn setting(before: Option<&OsStr>) -> Option<OsString> {
    let library = library();
    let before = before.unwrap_or_default();
    let mut parts = before.as_bytes().split(|b| b" :".contains(b));
    let path = match std::env::var_os("HOME").map(|home| kept(&library, Path::new(&home))) {
        Some(Ok(path)) => path,
        // stdbuf can start stdbuf.
        _ if parts.clone().any(|part| {
            part.starts_with(b"/proc/self/fd/")
                && fs::read(OsStr::from_bytes(part)).is_ok_and(|found| found == library)
        }) =>
        {
            return Some(before.to_owned())
        }
        _ => held(&library).ok()?,
    };
    if parts.any(|part| part == path.as_os_str().as_bytes()) {
        return Some(before.to_owned());
    }
    let mut value = before.as_bytes().to_vec();
    if !value.is_empty() {
        value.push(b':');
    }
    value.extend_from_slice(path.as_os_str().as_bytes());
    Some(OsString::from_vec(value))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn a_place_that_others_can_change_is_not_safe() {
        assert!(safe(Path::new("/")) && safe(Path::new("/usr/bin")));
        assert!(!safe(Path::new("/tmp")));
        let above = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("stdbuf-home-{}", std::process::id()));
        let folder = above.join("home");
        fs::create_dir_all(&folder).unwrap();
        fs::set_permissions(&above, fs::Permissions::from_mode(0o777)).unwrap();
        assert!(kept(b"", &folder).is_err());
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 0);
        fs::remove_dir_all(above).unwrap();
    }
}
