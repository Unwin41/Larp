//! malloc ailesi: liblarp'ın genel ayırıcısı üzerinde.
//!
//! Her bloğun önünde 16 baytlık başlık vardır: toplam ayrılan uzunluk ve
//! kullanıcı işaretçisinin ham bloğun başından uzaklığı. Böylece `free`
//! boyutu bilir ve hizalı ayırmalar da aynı yoldan serbest bırakılır.

use alloc::alloc::{Layout, alloc, dealloc, realloc as rrealloc};
use core::ffi::{c_int, c_void};

use larp_abi::errno::{EINVAL, ENOMEM};

use crate::util::set_errno;

const HDR: usize = 16;
const ALIGN: usize = 16;

unsafe fn header(p: *mut u8) -> (usize, usize) {
    unsafe { (*(p.sub(16) as *const usize), *(p.sub(8) as *const usize)) }
}

unsafe fn alloc_aligned(n: usize, align: usize) -> *mut c_void {
    let align = align.max(ALIGN);
    let extra = if align > ALIGN { align } else { 0 };
    let Some(total) = n.checked_add(HDR + extra).filter(|t| *t <= isize::MAX as usize / 2) else {
        set_errno(ENOMEM);
        return core::ptr::null_mut();
    };
    let raw = unsafe { alloc(Layout::from_size_align_unchecked(total, ALIGN)) };
    if raw.is_null() {
        set_errno(ENOMEM);
        return core::ptr::null_mut();
    }
    let user = ((raw as usize + HDR + align - 1) & !(align - 1)) as *mut u8;
    unsafe {
        *(user.sub(16) as *mut usize) = total;
        *(user.sub(8) as *mut usize) = user as usize - raw as usize;
    }
    user as *mut c_void
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn malloc(n: usize) -> *mut c_void {
    unsafe { alloc_aligned(n, ALIGN) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn calloc(n: usize, size: usize) -> *mut c_void {
    let Some(total) = n.checked_mul(size) else {
        set_errno(ENOMEM);
        return core::ptr::null_mut();
    };
    let p = unsafe { malloc(total) };
    if !p.is_null() {
        unsafe { core::ptr::write_bytes(p as *mut u8, 0, total) };
    }
    p
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn free(p: *mut c_void) {
    if p.is_null() {
        return;
    }
    let p = p as *mut u8;
    let (total, off) = unsafe { header(p) };
    unsafe { dealloc(p.sub(off), Layout::from_size_align_unchecked(total, ALIGN)) };
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn malloc_usable_size(p: *mut c_void) -> usize {
    if p.is_null() {
        return 0;
    }
    let (total, off) = unsafe { header(p as *mut u8) };
    total - off
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn realloc(p: *mut c_void, n: usize) -> *mut c_void {
    if p.is_null() {
        return unsafe { malloc(n) };
    }
    let (total, off) = unsafe { header(p as *mut u8) };
    let have = total - off;
    if off == HDR {
        // Varsayılan hizalama: ayırıcının realloc'u yerinde büyütebilir.
        let Some(new_total) = n.checked_add(HDR).filter(|t| *t <= isize::MAX as usize / 2) else {
            set_errno(ENOMEM);
            return core::ptr::null_mut();
        };
        let raw = unsafe { (p as *mut u8).sub(HDR) };
        let r = unsafe { rrealloc(raw, Layout::from_size_align_unchecked(total, ALIGN), new_total) };
        if r.is_null() {
            set_errno(ENOMEM);
            return core::ptr::null_mut();
        }
        unsafe { *(r as *mut usize) = new_total };
        return unsafe { r.add(HDR) } as *mut c_void;
    }
    let q = unsafe { malloc(n) };
    if !q.is_null() {
        unsafe { core::ptr::copy_nonoverlapping(p as *const u8, q as *mut u8, have.min(n)) };
        unsafe { free(p) };
    }
    q
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn reallocarray(p: *mut c_void, n: usize, size: usize) -> *mut c_void {
    match n.checked_mul(size) {
        Some(t) => unsafe { realloc(p, t) },
        None => {
            set_errno(ENOMEM);
            core::ptr::null_mut()
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn aligned_alloc(align: usize, n: usize) -> *mut c_void {
    if !align.is_power_of_two() || align > 1 << 20 {
        set_errno(EINVAL);
        return core::ptr::null_mut();
    }
    unsafe { alloc_aligned(n, align) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn memalign(align: usize, n: usize) -> *mut c_void {
    unsafe { aligned_alloc(align, n) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn posix_memalign(out: *mut *mut c_void, align: usize, n: usize) -> c_int {
    if !align.is_power_of_two() || align < core::mem::size_of::<usize>() || align > 1 << 20 {
        return EINVAL as c_int;
    }
    let p = unsafe { alloc_aligned(n, align) };
    if p.is_null() {
        return ENOMEM as c_int;
    }
    unsafe { *out = p };
    0
}
