//! The two packet programs of a hold, and the few calls of bpf(2) this program needs.
//!
//! The programs are ten and six instructions long, so they are written here as instructions: no compiler for BPF, no object
//! file.

use std::ffi::CString;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::path::Path;

use libc::{SYS_bpf, c_void};

/// The mark a packet carries from the far end of the hold back to the tap, so that it is not held twice.
const MARK: i32 = 0x7573_7564;
/// Where `struct __sk_buff` has the mark.
const SKB_MARK: i16 = 8;
const REDIRECT: i32 = 23;
const TCX_NEXT: i32 = -1;

const MAP_UPDATE: i32 = 2;
const PROG_LOAD: i32 = 5;
const OBJ_PIN: i32 = 6;
const OBJ_GET: i32 = 7;
const OBJ_GET_INFO: i32 = 15;
const PROG_QUERY: i32 = 16;
const LINK_CREATE: i32 = 28;
const SCHED_CLS: u32 = 3;
const TCX_INGRESS: u32 = 46;
const F_BEFORE: u32 = 1 << 3;

#[repr(C)]
#[derive(Clone, Copy)]
struct Insn {
    code: u8,
    registers: u8,
    offset: i16,
    value: i32,
}

const fn insn(code: u8, to: u8, from: u8, offset: i16, value: i32) -> Insn {
    Insn { code, registers: from << 4 | to, offset, value }
}
const fn set(register: u8, value: i32) -> Insn {
    insn(0xb7, register, 0, 0, value)
}
const fn call(helper: i32) -> Insn {
    insn(0x85, 0, 0, 0, helper)
}
const EXIT: Insn = insn(0x95, 0, 0, 0, 0);

/// First at the tap: what the machine sends goes into the hold; what comes back out of it goes on to virtax's program.
fn into_the_hold(near: u32) -> [Insn; 10] {
    [
        insn(0x61, 2, 1, SKB_MARK, 0), // r2 = skb->mark
        insn(0x55, 2, 0, 4, MARK),     // if r2 != MARK, skip 4
        set(3, 0),
        insn(0x63, 1, 3, SKB_MARK, 0), // skb->mark = 0
        set(0, TCX_NEXT),
        EXIT,
        set(1, near.cast_signed()),
        set(2, 0),
        call(REDIRECT), // out through the near end, where the queue is
        EXIT,
    ]
}

/// At the hold's far end: back to the tap, as if the machine had sent the packet just now.
fn back_to_the_tap(tap: u32) -> [Insn; 6] {
    [
        set(2, MARK),
        insn(0x63, 1, 2, SKB_MARK, 0),
        set(1, tap.cast_signed()),
        set(2, 1), // BPF_F_INGRESS
        call(REDIRECT),
        EXIT,
    ]
}

/// The part of `union bpf_attr` a call uses, as 32-bit words; the kernel takes what is not given as zero.
type Attr = [u32; 32];

fn put(attr: &mut Attr, word: usize, pointer: *const c_void) {
    let bytes = (pointer as u64).to_ne_bytes();
    for (half, at) in bytes.as_chunks().0.iter().zip(word..) {
        attr[at] = u32::from_ne_bytes(*half);
    }
}

fn bpf(command: i32, attr: &mut Attr) -> io::Result<i32> {
    // SAFETY: `attr` outlives the call, is larger than what any command used here reads, and every pointer put into it
    // is to memory that its caller keeps alive.
    let done = unsafe { libc::syscall(SYS_bpf, command, attr.as_mut_ptr(), size_of::<Attr>()) };
    if done < 0 { Err(io::Error::last_os_error()) } else { Ok(done as i32) }
}

fn load(program: &[Insn]) -> io::Result<OwnedFd> {
    let mut log = vec![0_u8; 4096];
    let mut attr: Attr = [0; 32];
    attr[0] = SCHED_CLS;
    attr[1] = program.len() as u32;
    put(&mut attr, 2, program.as_ptr().cast());
    put(&mut attr, 4, c"Apache-2.0".as_ptr().cast());
    attr[6] = 1;
    attr[7] = log.len() as u32;
    put(&mut attr, 8, log.as_mut_ptr().cast());
    let fd = bpf(PROG_LOAD, &mut attr).map_err(|error| {
        let said = String::from_utf8_lossy(&log);
        io::Error::new(error.kind(), format!("{error}: {}", said.trim_end_matches('\0').trim()))
    })?;
    // SAFETY: the kernel has just given this descriptor to us alone.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

/// A program that runs before every other on what comes in at a device. It stays while `pin` exists, whether this process
/// lives or not.
pub struct First {
    program: u32,
    device: u32,
}

impl First {
    fn attach(program: &[Insn], device: u32, pin: &Path) -> io::Result<Self> {
        let program = load(program)?;
        let mut attr: Attr = [0; 32];
        attr[0] = program.as_raw_fd().cast_unsigned();
        attr[1] = device;
        attr[2] = TCX_INGRESS;
        attr[3] = F_BEFORE;
        // SAFETY: as in `load`.
        let link = unsafe { OwnedFd::from_raw_fd(bpf(LINK_CREATE, &mut attr)?) };
        let path = CString::new(pin.as_os_str().as_encoded_bytes())?;
        let mut attr: Attr = [0; 32];
        put(&mut attr, 0, path.as_ptr().cast());
        attr[2] = link.as_raw_fd().cast_unsigned();
        bpf(OBJ_PIN, &mut attr)?;
        Ok(Self { program: info(&program)?[1], device })
    }

    pub fn into_the_hold(tap: u32, near: u32, pin: &Path) -> io::Result<Self> {
        Self::attach(&into_the_hold(near), tap, pin)
    }

    pub fn back_to_the_tap(far: u32, tap: u32, pin: &Path) -> io::Result<Self> {
        Self::attach(&back_to_the_tap(tap), far, pin)
    }

    /// The device at which the program pinned at `pin` runs, if it still runs at one.
    pub fn device_of(pin: &Path) -> Option<u32> {
        let link = get(pin.to_str()?).ok()?;
        // `struct bpf_link_info`: its type, its id, its program, a gap, and for a program at a device that device.
        info(&link).ok().map(|info| info[4]).filter(|device| *device != 0)
    }

    /// Whether the program is still there and still the first.
    pub fn is_first(&self) -> io::Result<bool> {
        let mut programs = [0_u32; 16];
        let mut attr: Attr = [0; 32];
        attr[0] = self.device;
        attr[1] = TCX_INGRESS;
        put(&mut attr, 4, programs.as_mut_ptr().cast());
        attr[6] = programs.len() as u32;
        bpf(PROG_QUERY, &mut attr)?;
        Ok(programs[0] == self.program)
    }
}

/// A map another program pinned, whose keys and values are of these sizes.
pub struct Map<const KEY: usize, const VALUE: usize>(OwnedFd);

impl<const KEY: usize, const VALUE: usize> Map<KEY, VALUE> {
    pub fn open(pin: &str) -> io::Result<Self> {
        let map = get(pin)?;
        let info = info(&map)?;
        if (info[2] as usize, info[3] as usize) != (KEY, VALUE) {
            return Err(io::Error::other(format!("its keys and values are of {} and {} bytes", info[2], info[3])));
        }
        Ok(Self(map))
    }

    pub fn set(&self, key: &[u8; KEY], value: &[u8; VALUE]) -> io::Result<()> {
        let mut attr: Attr = [0; 32];
        attr[0] = self.0.as_raw_fd().cast_unsigned();
        put(&mut attr, 2, key.as_ptr().cast());
        put(&mut attr, 4, value.as_ptr().cast());
        bpf(MAP_UPDATE, &mut attr).map(|_| ())
    }
}

/// What is pinned at `pin`.
fn get(pin: &str) -> io::Result<OwnedFd> {
    let path = CString::new(pin)?;
    let mut attr: Attr = [0; 32];
    put(&mut attr, 0, path.as_ptr().cast());
    // SAFETY: as in `load`.
    Ok(unsafe { OwnedFd::from_raw_fd(bpf(OBJ_GET, &mut attr)?) })
}

/// The first words of what the kernel says of a program (its type, its id), of a map (its type, its id, the sizes of its
/// keys and of its values) or of a link.
fn info(of: &OwnedFd) -> io::Result<[u32; 64]> {
    let mut info = [0_u32; 64];
    let mut attr: Attr = [0; 32];
    attr[0] = of.as_raw_fd().cast_unsigned();
    attr[1] = size_of_val(&info) as u32;
    put(&mut attr, 2, info.as_mut_ptr().cast());
    bpf(OBJ_GET_INFO, &mut attr)?;
    Ok(info)
}
