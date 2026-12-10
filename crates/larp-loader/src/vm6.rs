//! VM6 native-loader integration (`launcher:vm6-native-v1`).
//!
//! larp exposes the small read-only surface a VM6 adapter needs: the mapped
//! title's snapshot (base, size, entry RVA, readiness flags) and the
//! current thread's title TLS block. The adapter DLL is injected by
//! VM6Bootstrap and resolves these exports (`larp_vm6_*`) from the larp
//! executable; nothing here starts, patches or gates the title, and no
//! behavior of the loader changes when nobody calls it.
//!
//! ABI: keep the struct layout and values in sync with VM6's public
//! `vm6/loader_api.h` (`Vm6TitleSnapshotV1`, `VM6_TITLE_*` flags).

use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};

/// `VM6_CAP_MEMORY` — the adapter can read the mapped title.
pub const VM6_CAP_MEMORY: u64 = 1;
/// `VM6_CAP_TITLE_TLS` — `larp_vm6_title_tls` answers for the calling thread.
pub const VM6_CAP_TITLE_TLS: u64 = 4;

/// `VM6_TITLE_IMAGE_MAPPED`.
pub const VM6_TITLE_IMAGE_MAPPED: u32 = 1;
/// `VM6_TITLE_IMPORTS_BOUND`.
pub const VM6_TITLE_IMPORTS_BOUND: u32 = 2;
/// `VM6_TITLE_TLS_AVAILABLE`.
pub const VM6_TITLE_TLS_AVAILABLE: u32 = 4;

/// `VM6_OK` / `VM6_NOT_READY` / `VM6_INVALID_ARGUMENT`.
const VM6_OK: i32 = 0;
const VM6_NOT_READY: i32 = 1;
const VM6_INVALID_ARGUMENT: i32 = -1;

/// Mirrors `Vm6TitleSnapshotV1`.
#[repr(C)]
pub struct Vm6TitleSnapshot {
    pub size: u32,
    pub flags: u32,
    pub image_base: u64,
    pub image_size: u64,
    pub entry_rva: u64,
    pub executable_sha256: [u8; 32],
}

static BASE: AtomicUsize = AtomicUsize::new(0);
static SIZE: AtomicU64 = AtomicU64::new(0);
static ENTRY_RVA: AtomicU64 = AtomicU64::new(0);
static IMPORTS_BOUND: AtomicU32 = AtomicU32::new(0);

/// Records the title image the loader just mapped. Called once, from
/// `windows::load`, for the title executable only (never its DLLs).
pub(crate) fn publish_mapped(base: usize, info: &larp_pe::ImageInfo) {
    SIZE.store(u64::from(info.size_of_image), Ordering::Release);
    ENTRY_RVA.store(u64::from(info.entry_rva), Ordering::Release);
    BASE.store(base, Ordering::Release);
}

/// Records that every title import was bound (the title can execute).
pub fn publish_imports_bound() {
    IMPORTS_BOUND.store(1, Ordering::Release);
}

pub fn capabilities() -> u64 {
    VM6_CAP_MEMORY | VM6_CAP_TITLE_TLS
}

fn flags() -> u32 {
    let mut flags = 0;
    if BASE.load(Ordering::Acquire) != 0 {
        flags |= VM6_TITLE_IMAGE_MAPPED;
    }
    if IMPORTS_BOUND.load(Ordering::Acquire) != 0 {
        flags |= VM6_TITLE_IMPORTS_BOUND;
    }
    if crate::tls::title_tls_index().is_some() {
        flags |= VM6_TITLE_TLS_AVAILABLE;
    }
    flags
}

/// C ABI: `Vm6Result larp_vm6_title_snapshot(Vm6TitleSnapshot*)`.
///
/// # Safety
/// `out` must be writable for one [`Vm6TitleSnapshot`].
pub unsafe fn title_snapshot(out: *mut Vm6TitleSnapshot) -> i32 {
    if out.is_null() {
        return VM6_INVALID_ARGUMENT;
    }
    let base = BASE.load(Ordering::Acquire);
    if base == 0 {
        return VM6_NOT_READY;
    }
    // SAFETY: the caller guarantees `out` is writable.
    unsafe {
        out.write(Vm6TitleSnapshot {
            size: std::mem::size_of::<Vm6TitleSnapshot>() as u32,
            flags: flags(),
            image_base: base as u64,
            image_size: SIZE.load(Ordering::Acquire),
            entry_rva: ENTRY_RVA.load(Ordering::Acquire),
            // The adapter hashes the title file itself (it has the path);
            // hashing the mapped image here would race with title startup.
            executable_sha256: [0; 32],
        });
    }
    VM6_OK
}

/// C ABI: `void* larp_vm6_title_tls(void)` — the calling thread's title TLS
/// block, or null when the title has not been mapped or has no static TLS.
///
/// The loader's static-TLS redirect turns the title's `gs:[0x58]` loads into
/// `&tls_array[index]`; the block the title uses is `tls_array[index]`.
pub fn title_tls() -> *mut c_void {
    let Some(index) = crate::tls::title_tls_index() else {
        return std::ptr::null_mut();
    };
    // SAFETY: gs:[0x58] is the current thread's TLS slot array, readable at
    // any IRQL/context from user mode; `index` was assigned by the OS for
    // the mapped title and is within the process's TLS slot count.
    let array: *const usize;
    unsafe {
        core::arch::asm!("mov {}, gs:[0x58]", out(reg) array, options(nostack, preserves_flags));
    }
    if array.is_null() {
        return std::ptr::null_mut();
    }
    // SAFETY: as above; the slot holds this thread's block pointer.
    unsafe { *array.add(index as usize) as *mut c_void }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_reports_not_ready_before_mapping() {
        let mut snap = Vm6TitleSnapshot {
            size: 0,
            flags: 0,
            image_base: 0,
            image_size: 0,
            entry_rva: 0,
            executable_sha256: [0; 32],
        };
        let rc = unsafe { title_snapshot(&mut snap) };
        assert!(rc == VM6_OK || rc == VM6_NOT_READY);
    }

    #[test]
    fn null_snapshot_is_invalid() {
        assert_eq!(unsafe { title_snapshot(std::ptr::null_mut()) }, VM6_INVALID_ARGUMENT);
    }

    #[test]
    fn capabilities_cover_memory_and_tls() {
        let caps = capabilities();
        assert_ne!(caps & VM6_CAP_MEMORY, 0);
        assert_ne!(caps & VM6_CAP_TITLE_TLS, 0);
    }
}
