//! What is alive of the buffers in the PC's memory shared with the card
//! ([`crate::host::Host::shared_buffer`] by who made them, and upload buffers), for the memory
//! line: run 3 on the RTX 3050 had 4,997 MB of that memory in use and the
//! line named 2,750 MB of it (`shared_copies_made_mib` counts what was ever
//! made). Each buffer carries a small object of ours that the buffer
//! releases when it goes, which takes its bytes off again.

use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

use windows::Win32::Graphics::Direct3D12::ID3D12Resource;
use windows::core::{GUID, HRESULT, IUnknown, Interface};

/// The makers told apart: copies of title memory (`shadow.rs`), the host's
/// own (`host.rs` and below: fetches, staging, results), the memory mirror
/// (`memory.rs`), those made ahead (`ahead.rs`, whoever took them since) and all others; then, not told by
/// maker, upload buffers ([`UPLOAD`]) and upload buffers the CPU caches
/// ([`CACHED_UPLOAD`]), which lie in that memory too.
pub(crate) const KINDS: usize = 7;
pub(crate) const UPLOAD: usize = 5;
pub(crate) const CACHED_UPLOAD: usize = 6;

/// Alive now per kind: buffers, then bytes.
pub(crate) static ALIVE: [[AtomicU64; 2]; KINDS] =
    [const { [const { AtomicU64::new(0) }; 2] }; KINDS];

/// The kind of the maker at `file` (a source path).
pub(crate) fn kind(file: &str) -> usize {
    let file = file.replace('\\', "/");
    if file.ends_with("/shadow.rs") {
        0
    } else if file.ends_with("/host.rs") || file.contains("/host/") {
        1
    } else if file.ends_with("/memory.rs") {
        2
    } else if file.ends_with("/ahead.rs") {
        3
    } else {
        4
    }
}

#[repr(C)]
struct Notice {
    methods: &'static [*const (); 3],
    references: AtomicU32,
    kind: usize,
    bytes: u64,
}

struct Methods([*const (); 3]);
// SAFETY: function addresses only.
unsafe impl Sync for Methods {}
static NOTICE: Methods = Methods([
    query as *const (),
    add_ref as *const (),
    release as *const (),
]);

unsafe extern "system" fn query(
    this: *mut c_void,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> HRESULT {
    // SAFETY: COM's arguments.
    unsafe {
        if out.is_null() {
            return HRESULT(0x8000_4003_u32 as i32);
        }
        if iid.as_ref().is_some_and(|iid| *iid == IUnknown::IID) {
            add_ref(this);
            *out = this;
            return HRESULT(0);
        }
        *out = std::ptr::null_mut();
    }
    HRESULT(0x8000_4002_u32 as i32)
}

unsafe extern "system" fn add_ref(this: *mut c_void) -> u32 {
    // SAFETY: one of ours, alive while a reference to it is.
    unsafe {
        (*this.cast::<Notice>())
            .references
            .fetch_add(1, Ordering::Relaxed)
            + 1
    }
}

unsafe extern "system" fn release(this: *mut c_void) -> u32 {
    // SAFETY: as above; the last reference frees the box it was made as.
    unsafe {
        let left = (*this.cast::<Notice>())
            .references
            .fetch_sub(1, Ordering::AcqRel)
            - 1;
        if left == 0 {
            let gone = Box::from_raw(this.cast::<Notice>());
            ALIVE[gone.kind][0].fetch_sub(1, Ordering::Relaxed);
            ALIVE[gone.kind][1].fetch_sub(gone.bytes, Ordering::Relaxed);
        }
        left
    }
}

/// Counts `buffer` of `bytes` as alive for `kind` until it goes.
pub(crate) fn made(buffer: &ID3D12Resource, kind: usize, bytes: u64) {
    const KEY: GUID = GUID::from_u128(0x6f41c2d8_3b7a_4e19_a5d0_91e2c47b0a36);
    let notice = Box::into_raw(Box::new(Notice {
        methods: &NOTICE.0,
        references: AtomicU32::new(1),
        kind,
        bytes,
    }));
    ALIVE[kind][0].fetch_add(1, Ordering::Relaxed);
    ALIVE[kind][1].fetch_add(bytes, Ordering::Relaxed);
    // SAFETY: a COM object of ours with one reference, which this drops; the
    // buffer takes its own. Refused, the one reference goes here and the
    // count with it.
    unsafe {
        let notice = IUnknown::from_raw(notice.cast());
        let _ = buffer.SetPrivateDataInterface(&KEY, &notice);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn makers_are_told_apart_by_their_file() {
        assert_eq!(kind("crates/victory-gpu/src/shadow.rs"), 0);
        assert_eq!(kind("crates\\victory-gpu\\src\\host.rs"), 1);
        assert_eq!(kind("crates/victory-gpu/src/host/upcheck.rs"), 1);
        assert_eq!(kind("crates/victory-gpu/src/memory.rs"), 2);
        assert_eq!(kind("crates/victory-gpu/src/ahead.rs"), 3);
        assert_eq!(kind("crates/victory-gpu/src/descriptor/host.rs"), 1);
        assert_eq!(kind("crates/victory-gpu/src/safecopy.rs"), 4);
    }
}
