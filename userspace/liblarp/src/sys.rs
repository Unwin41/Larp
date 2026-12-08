//! Ham sistem çağrıları.

use core::arch::asm;

pub use larp_abi::syscall as nr;

use crate::Error;

#[inline(always)]
pub unsafe fn syscall6(
    n: usize,
    a0: usize,
    a1: usize,
    a2: usize,
    a3: usize,
    a4: usize,
    a5: usize,
) -> isize {
    let ret: isize;
    unsafe {
        asm!(
            "syscall",
            inlateout("rax") n as isize => ret,
            in("rdi") a0,
            in("rsi") a1,
            in("rdx") a2,
            in("r10") a3,
            in("r8") a4,
            in("r9") a5,
            lateout("rcx") _,
            lateout("r11") _,
            options(nostack)
        );
    }
    ret
}

#[inline(always)]
pub unsafe fn syscall(n: usize, args: &[usize]) -> isize {
    let a = |i: usize| args.get(i).copied().unwrap_or(0);
    unsafe { syscall6(n, a(0), a(1), a(2), a(3), a(4), a(5)) }
}

/// Dönüş değerini `Result`'a çevirir.
#[inline]
pub fn check(ret: isize) -> Result<usize, Error> {
    if ret < 0 {
        Err(Error(-ret))
    } else {
        Ok(ret as usize)
    }
}

#[inline]
pub fn call(n: usize, args: &[usize]) -> Result<usize, Error> {
    check(unsafe { syscall(n, args) })
}

pub fn exit(code: i32) -> ! {
    unsafe { syscall(nr::EXIT, &[code as usize]) };
    unreachable!()
}

pub fn write(fd: usize, buf: &[u8]) -> Result<usize, Error> {
    call(nr::WRITE, &[fd, buf.as_ptr() as usize, buf.len()])
}

pub fn read(fd: usize, buf: &mut [u8]) -> Result<usize, Error> {
    call(nr::READ, &[fd, buf.as_mut_ptr() as usize, buf.len()])
}

pub fn open(path: &str, flags: usize) -> Result<usize, Error> {
    call(nr::OPEN, &[path.as_ptr() as usize, path.len(), flags])
}

pub fn close(fd: usize) -> Result<usize, Error> {
    call(nr::CLOSE, &[fd])
}

pub fn mmap(len: usize, prot: usize) -> Result<usize, Error> {
    call(nr::MMAP, &[0, len, prot])
}

pub fn munmap(addr: usize, len: usize) -> Result<usize, Error> {
    call(nr::MUNMAP, &[addr, len])
}

pub fn seek(fd: usize, off: i64, whence: usize) -> Result<u64, Error> {
    call(nr::SEEK, &[fd, off as usize, whence]).map(|v| v as u64)
}

pub fn ioctl(fd: usize, cmd: usize, arg: usize) -> Result<usize, Error> {
    call(nr::IOCTL, &[fd, cmd, arg])
}

pub fn dup2(old: usize, new: usize) -> Result<usize, Error> {
    call(nr::DUP2, &[old, new])
}

pub fn getpid() -> u64 {
    call(nr::GETPID, &[]).unwrap_or(0) as u64
}

pub fn getppid() -> u64 {
    call(nr::GETPPID, &[]).unwrap_or(0) as u64
}

pub fn yield_now() {
    let _ = call(nr::YIELD, &[]);
}

pub fn power(cmd: usize) -> Result<usize, Error> {
    call(nr::POWER, &[cmd])
}
