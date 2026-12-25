//! Sistem çağrıları: `syscall` komutu girişi ve çağrı işleyicileri.

use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::arch::global_asm;
use core::sync::atomic::Ordering;

use larp_abi::{errno::*, syscall as nr};

use crate::arch::cpu::{self, msr};
use crate::arch::gdt;
use crate::arch::interrupts::TrapFrame;
use crate::fs::{self, KResult};
use crate::proc::{self, Process, copy_to_user, user_bytes, user_string};
use crate::task;

global_asm!(
    r#"
.section .text
.global syscall_entry
syscall_entry:
    swapgs
    mov gs:[8], rsp
    mov rsp, gs:[16]
    // TrapFrame ile aynı düzende kaydet: ss, rsp, rflags, cs, rip, hata kodu, vektör
    push 0x1b
    push qword ptr gs:[8]
    push r11
    push 0x23
    push rcx
    push 0
    push 0x100
    push rax
    push rbx
    push rcx
    push rdx
    push rsi
    push rdi
    push rbp
    push r8
    push r9
    push r10
    push r11
    push r12
    push r13
    push r14
    push r15
    mov rdi, rsp
    cld
    sti
    call syscall_dispatch
    cli
    jmp isr_return
"#
);

unsafe extern "C" {
    fn syscall_entry();
}

/// Bu CPU için `syscall` MSR'lerini ayarlar.
pub fn init_cpu() {
    unsafe {
        // STAR[47:32] = kernel CS, STAR[63:48] = kullanıcı tabanı (sysret: +16 = CS, +8 = SS)
        let star = ((gdt::KERNEL_CS as u64) << 32) | (((gdt::USER_DS as u64 - 8) & !3) << 48);
        cpu::wrmsr(msr::IA32_STAR, star);
        cpu::wrmsr(
            msr::IA32_LSTAR,
            syscall_entry as unsafe extern "C" fn() as usize as u64,
        );
        // Girişte temizlenecek bayraklar: TF, IF, DF, AC
        cpu::wrmsr(msr::IA32_FMASK, (1 << 8) | (1 << 9) | (1 << 10) | (1 << 18));
    }
}

#[unsafe(no_mangle)]
extern "C" fn syscall_dispatch(frame: &mut TrapFrame) {
    let (n, a) = (
        frame.rax as usize,
        [
            frame.rdi, frame.rsi, frame.rdx, frame.r10, frame.r8, frame.r9,
        ],
    );
    // exit geri dönmez: süreç referansı tutulmadan çağrılmalı, yoksa süreç
    // (ve görevlerinin kernel yığınları) hiç serbest kalmaz.
    if n == nr::EXIT {
        proc::exit_current(a[0] as i32 as i64);
    }
    if n == nr::THREAD_EXIT {
        proc::thread_exit(a[0] as i32 as i64, a[1], a[2], a[3] as usize);
    }
    // Sinyalle kesilirse yeniden başlatmak için çağrı numarası saklanır.
    frame.error_code = n as u64;
    if n == nr::SIGRETURN {
        crate::signal::sigreturn(frame);
        crate::arch::interrupts::disable();
        proc::on_user_return(frame);
        return;
    }
    let result = match proc::current() {
        Some(p) if n == nr::EXEC => sys_exec(&p, frame, a[0] as usize),
        Some(p) => handle(&p, n, a.map(|x| x as usize)),
        None => Err(ENOSYS),
    };
    frame.rax = match result {
        Ok(v) => v as u64,
        Err(e) => (-e) as u64,
    };
    // Dönüşte bekleyen sonlandırma / görev değişimi.
    crate::arch::interrupts::disable();
    proc::on_user_return(frame);
    let cpu = crate::smp::percpu();
    if cpu.need_resched.load(Ordering::Relaxed) && cpu.preempt_count.load(Ordering::Relaxed) == 0 {
        task::schedule();
    }
}

fn path_arg(p: &Process, ptr: usize, len: usize) -> KResult<String> {
    let s = user_string(ptr as u64, len)?;
    if s.is_empty() {
        return Err(ENOENT);
    }
    Ok(fs::normalize(&p.cwd.lock(), &s))
}

fn handle(p: &Arc<Process>, n: usize, a: [usize; 6]) -> KResult<usize> {
    match n {
        nr::WRITE => sys_write(p, a[0], a[1] as u64, a[2]),
        nr::READ => sys_read(p, a[0], a[1] as u64, a[2]),
        nr::OPEN => {
            let path = path_arg(p, a[0], a[1])?;
            let mut flags = a[2];
            if flags & (larp_abi::open::READ | larp_abi::open::WRITE) == 0 {
                flags |= larp_abi::open::READ;
            }
            let f = fs::open_path(&path, flags)?;
            p.alloc_fd(f)
        }
        nr::CLOSE => p.close_fd(a[0]).map(|_| 0),
        nr::SPAWN => sys_spawn(p, a),
        nr::SPAWN_EX => {
            let mut req = SpawnArgs::read(p, a[0] as u64)?;
            let fds = core::mem::take(&mut req.fds);
            let args: Vec<&str> = req.argv(&req.path);
            let env: Vec<&str> = req.env.iter().map(String::as_str).collect();
            let opts = proc::SpawnOpts {
                env: &env,
                pgid: match req.pgid {
                    larp_abi::spawn::PGID_INHERIT => None,
                    g if g < 0 => return Err(EINVAL),
                    g => Some(g as u64),
                },
                reset_signals: req.flags & larp_abi::spawn::RESET_SIGNALS != 0,
                foreground: req.flags & larp_abi::spawn::FOREGROUND != 0,
            };
            proc::spawn_with(&req.path, &args, fds, Some(p), &opts).map(|pid| pid as usize)
        }
        nr::WAIT => {
            // (pid, &mut i64 çıkış kodu, bayraklar, &mut u32 durdurma sinyali)
            let (pid, code, stop) = proc::wait(p, a[0] as u64, a[2])?;
            if a[1] != 0 {
                proc::write_user(a[1] as u64, &code)?;
            }
            if a[3] != 0 {
                proc::write_user(a[3] as u64, &stop)?;
            }
            Ok(pid as usize)
        }
        nr::MMAP => proc::mmap(p, a[1], a[2]).map(|v| v as usize),
        nr::MUNMAP => proc::munmap(p, a[0] as u64, a[1]).map(|_| 0),
        nr::MMAP_FILE => {
            let f = p.get_fd(a[0])?;
            proc::mmap_file(p, &f, a[1] as u64, a[2], a[3], a[4]).map(|v| v as usize)
        }
        nr::MPROTECT => proc::mprotect(p, a[0] as u64, a[1], a[2]).map(|_| 0),
        nr::MEMFD_CREATE => {
            let name = user_string(a[0] as u64, a[1])?;
            let obj = crate::shm::ShmObject::new(&name);
            let path = alloc::format!("memfd:{name}");
            let f = crate::fs::File::new(Arc::new(crate::shm::ShmInode(obj)), path, larp_abi::open::READ | larp_abi::open::WRITE);
            p.alloc_fd(f)
        }
        nr::SHM_OPEN => {
            let name = user_string(a[0] as u64, a[1])?;
            let fl = a[2];
            let obj = crate::shm::open(&name, fl & larp_abi::shm::CREATE != 0, fl & larp_abi::shm::EXCL != 0)?;
            let path = alloc::format!("/dev/shm/{name}");
            let f = crate::fs::File::new(Arc::new(crate::shm::ShmInode(obj)), path, larp_abi::open::READ | larp_abi::open::WRITE);
            p.alloc_fd(f)
        }
        nr::LOCAL_LISTEN => crate::local::listen(p, &user_string(a[0] as u64, a[1])?),
        nr::LOCAL_CONNECT => crate::local::connect(p, &user_string(a[0] as u64, a[1])?),
        nr::LOCAL_ACCEPT => crate::local::accept(p, a[0], a[1] != 0),
        nr::LOCAL_SENDFD => crate::local::send_fd(p, a[0], a[1]),
        nr::LOCAL_RECVFD => crate::local::recv_fd(p, a[0]),
        nr::LOCAL_PEER => crate::local::peer_pid(p, a[0]),
        nr::SHM_UNLINK => crate::shm::unlink(&user_string(a[0] as u64, a[1])?).map(|_| 0),
        nr::SLEEP => {
            if task::sleep_ns_interruptible(a[0] as u64) {
                Ok(0)
            } else {
                Err(EINTR)
            }
        }
        nr::GETPID => Ok(p.pid as usize),
        nr::GETTID => Ok(task::current().id as usize),
        nr::SET_PRIORITY | nr::GET_PRIORITY => {
            let threads = priority_targets(p, a[0], a[1] as u64)?;
            if n == nr::GET_PRIORITY {
                return Ok((threads.first().map_or(0, |t| t.nice()) as i64 + 20) as usize);
            }
            let nice = (a[2] as i64).clamp(-20, 19) as i8;
            // Başka kullanıcının sürecine dokunmak ve önceliği yükseltmek kök işi.
            let c = *p.creds.lock();
            if !c.is_root() {
                for t in &threads {
                    let owner = proc::get(t.pid.load(Ordering::Relaxed)).ok_or(ESRCH)?;
                    if !crate::signal::may_signal(p, &owner, 0) {
                        return Err(EPERM);
                    }
                    if nice < t.nice() {
                        return Err(EACCES);
                    }
                }
            }
            for t in &threads {
                task::set_nice(t, nice);
            }
            Ok(0)
        }
        nr::THREAD_SPAWN => proc::thread_spawn(p, a[0] as u64, a[1] as u64, a[2] as u64, a[3] as u64),
        nr::FUTEX_WAIT => crate::futex::wait(p, a[0] as u64, a[1] as u32, a[2] as u64),
        nr::FUTEX_WAKE => Ok(crate::futex::wake(p.pid, a[0] as u64, a[1])),
        nr::GETPPID => Ok(p.ppid.load(Ordering::Relaxed) as usize),
        nr::CLOCK => match a[0] {
            larp_abi::clock::MONOTONIC => Ok(crate::time::uptime_ns() as usize),
            larp_abi::clock::REALTIME => Ok(crate::time::now_unix() as usize),
            larp_abi::clock::REALTIME_NS => Ok(crate::time::now_unix_ns() as usize),
            _ => Err(EINVAL),
        },
        nr::NETCONF => {
            if !p.creds.lock().is_root() {
                return Err(EPERM);
            }
            let cfg = match a[1] {
                0 => {
                    let c: larp_abi::net::NetConf = crate::proc::read_user(a[2] as u64)?;
                    Some(crate::net::IpConfig { ip: c.ip, mask: c.netmask, gateway: c.gateway, dns: c.dns })
                }
                1 => None,
                _ => return Err(EINVAL),
            };
            crate::net::configure(a[0], cfg).map(|_| 0)
        }
        nr::SETTIME => {
            if !p.creds.lock().is_root() {
                return Err(EPERM);
            }
            // 2000 ile 2200 arası makul kabul edilir.
            let t = a[0] as u64;
            if !(946_684_800_000_000_000..7_258_118_400_000_000_000).contains(&t) {
                return Err(EINVAL);
            }
            crate::time::set_unix_ns(t, a[1] & 1 != 0);
            Ok(0)
        }
        nr::YIELD => {
            task::yield_now();
            Ok(0)
        }
        nr::STAT => {
            let path = path_arg(p, a[0], a[1])?;
            let st = fs::resolve(&path)?.stat();
            proc::write_user(a[2] as u64, &st).map(|_| 0)
        }
        nr::LSTAT => {
            let path = path_arg(p, a[0], a[1])?;
            let st = fs::resolve_nofollow(&path)?.stat();
            proc::write_user(a[2] as u64, &st).map(|_| 0)
        }
        nr::SYMLINK => {
            let target = user_string(a[0] as u64, a[1])?;
            let link = path_arg(p, a[2], a[3])?;
            fs::symlink(&target, &link).map(|_| 0)
        }
        nr::READLINK => {
            let path = path_arg(p, a[0], a[1])?;
            let target = fs::resolve_nofollow(&path)?.readlink()?;
            let n = target.len().min(a[3]);
            copy_to_user(a[2] as u64, &target.as_bytes()[..n])?;
            Ok(n)
        }
        nr::LINK => {
            let old = path_arg(p, a[0], a[1])?;
            let new = path_arg(p, a[2], a[3])?;
            fs::link(&old, &new).map(|_| 0)
        }
        nr::UTIMES => {
            let path = path_arg(p, a[0], a[1])?;
            let inode = fs::resolve(&path)?;
            let st = inode.stat();
            let c = *p.creds.lock();
            let now = crate::time::now_unix();
            let pick = |v: usize| if v as u64 == u64::MAX { Some(now) } else { Some(v as u64) };
            // Şimdiki zamanı yazma izni olan herkes koyabilir; belirli zamanı sahibi.
            if !c.is_root() && c.euid != st.uid {
                if a[2] as u64 != u64::MAX || a[3] as u64 != u64::MAX {
                    return Err(EPERM);
                }
                fs::check_access(&inode, larp_abi::mode::W)?;
            }
            inode.set_times(pick(a[2]), pick(a[3])).map(|_| 0)
        }
        nr::SWAPON | nr::SWAPOFF => {
            if !p.creds.lock().is_root() {
                return Err(EPERM);
            }
            let path = path_arg(p, a[0], a[1])?;
            if n == nr::SWAPON { crate::mm::swap::swapon(&path) } else { crate::mm::swap::swapoff(&path) }.map(|_| 0)
        }
        nr::RESCAN => {
            if !p.creds.lock().is_root() {
                return Err(EPERM);
            }
            let dev = user_string(a[0] as u64, a[1])?;
            crate::block::rescan(dev.trim_start_matches("/dev/"))
        }
        nr::FSTAT => {
            let st = p.get_fd(a[0])?.inode.stat();
            proc::write_user(a[1] as u64, &st).map(|_| 0)
        }
        nr::READDIR => sys_readdir(p, a),
        nr::SEEK => p.get_fd(a[0])?.seek(a[1] as i64, a[2]).map(|v| v as usize),
        nr::DUP2 => {
            let f = p.get_fd(a[0])?;
            if a[0] != a[1] {
                p.set_fd(a[1], f)?;
            }
            Ok(a[1])
        }
        nr::PIPE => {
            let (r, w) = fs::pipe::new();
            let rf = fs::File::new(r, String::from("pipe:[r]"), larp_abi::open::READ);
            let wf = fs::File::new(w, String::from("pipe:[w]"), larp_abi::open::WRITE);
            let rfd = p.alloc_fd(rf)?;
            let wfd = match p.alloc_fd(wf) {
                Ok(fd) => fd,
                Err(e) => {
                    let _ = p.close_fd(rfd);
                    return Err(e);
                }
            };
            proc::write_user(a[0] as u64, &[rfd as u32, wfd as u32]).map(|_| 0)
        }
        nr::OPENPTY => {
            let (m, sl) = crate::drivers::pty::open();
            let mfd = p.alloc_fd(m)?;
            let sfd = match p.alloc_fd(sl) {
                Ok(fd) => fd,
                Err(e) => {
                    let _ = p.close_fd(mfd);
                    return Err(e);
                }
            };
            proc::write_user(a[0] as u64, &[mfd as u32, sfd as u32]).map(|_| 0)
        }
        nr::CHDIR => {
            let path = path_arg(p, a[0], a[1])?;
            let dir = fs::resolve(&path)?;
            if dir.kind() != fs::FileType::Directory {
                return Err(ENOTDIR);
            }
            fs::check_access(&dir, larp_abi::mode::X)?;
            *p.cwd.lock() = path;
            Ok(0)
        }
        nr::GETCWD => {
            let cwd = p.cwd.lock().clone();
            if cwd.len() > a[1] {
                return Err(ERANGE);
            }
            copy_to_user(a[0] as u64, cwd.as_bytes())?;
            Ok(cwd.len())
        }
        nr::MKDIR => fs::mkdir(&path_arg(p, a[0], a[1])?).map(|_| 0),
        nr::UNLINK => fs::unlink(&path_arg(p, a[0], a[1])?).map(|_| 0),
        nr::RENAME => {
            let from = path_arg(p, a[0], a[1])?;
            let to = path_arg(p, a[2], a[3])?;
            fs::rename(&from, &to).map(|_| 0)
        }
        nr::TRUNCATE => {
            let f = p.get_fd(a[0])?;
            f.inode.truncate(a[1] as u64).map(|_| 0)
        }
        nr::KILL => {
            // (pid, sinyal): pid > 0 süreç, 0 kendi grubu, < 0 grup -pid
            let sig = a[1] as u32;
            let target = a[0] as i64;
            if target > 0 {
                let t = proc::get(target as u64).ok_or(ESRCH)?;
                if !crate::signal::may_signal(p, &t, sig) {
                    return Err(EPERM);
                }
                crate::signal::send(&t, sig).map(|_| 0)
            } else {
                let pgid = if target == 0 { p.pgid.load(Ordering::Relaxed) } else { (-target) as u64 };
                if sig >= larp_abi::signal::NSIG {
                    return Err(EINVAL);
                }
                match crate::signal::send_group_from(p, pgid, sig) {
                    (0, 0) => Err(ESRCH),
                    (0, _) => Err(EPERM),
                    _ => Ok(0),
                }
            }
        }
        nr::TKILL => {
            let t = task::find(a[0] as u64).ok_or(ESRCH)?;
            if t.pid.load(Ordering::Relaxed) != p.pid {
                return Err(ESRCH);
            }
            crate::signal::send_thread(p, &t, a[1] as u32).map(|_| 0)
        }
        nr::SIGACTION => crate::signal::sigaction(p, a[0], a[1] as u64, a[2] as u64),
        nr::SIGPROCMASK => crate::signal::sigprocmask(p, a[0], a[1] as u64),
        nr::SIGPENDING => Ok(crate::signal::pending(p)),
        nr::ALARM => Ok(crate::signal::alarm(p, a[0] as u64)),
        nr::SETPGID => {
            let pid = if a[0] == 0 { p.pid } else { a[0] as u64 };
            let target = proc::get(pid).ok_or(ESRCH)?;
            // Yalnızca kendisi ya da kendi alt süreci
            if pid != p.pid && target.ppid.load(Ordering::Relaxed) != p.pid {
                return Err(ESRCH);
            }
            let pgid = if a[1] == 0 { pid } else { a[1] as u64 };
            target.pgid.store(pgid, Ordering::Release);
            Ok(0)
        }
        nr::GETPGID => {
            let pid = if a[0] == 0 { p.pid } else { a[0] as u64 };
            let target = proc::get(pid).ok_or(ESRCH)?;
            Ok(target.pgid.load(Ordering::Relaxed) as usize)
        }
        nr::IOCTL => p.get_fd(a[0])?.inode.ioctl(a[1], a[2]),
        nr::SYSINFO => sys_sysinfo(a[0] as u64),
        nr::PROCLIST => sys_proclist(a[0] as u64, a[1]),
        nr::POWER => crate::power::request(a[0]),
        nr::MOUNT | nr::UMOUNT if !p.creds.lock().is_root() => Err(EPERM),
        nr::GETCREDS => {
            let c = *p.creds.lock();
            proc::write_user(a[0] as u64, &c).map(|_| 0)
        }
        nr::SETUID | nr::SETGID => {
            let id = u32::try_from(a[0]).map_err(|_| EINVAL)?;
            let mut c = p.creds.lock();
            let (real, eff) = if n == nr::SETUID { (c.uid, c.euid) } else { (c.gid, c.egid) };
            let (nr_, ne) = if c.is_root() {
                // Kök kimliğini tamamen bırakır (geri dönüş yok).
                (id, id)
            } else if id == real || id == eff {
                // Etkin kimliği gerçek/etkin olanlardan birine çevirebilir.
                (real, id)
            } else {
                return Err(EPERM);
            };
            if n == nr::SETUID {
                c.uid = nr_;
                c.euid = ne;
            } else {
                c.gid = nr_;
                c.egid = ne;
            }
            Ok(0)
        }
        nr::SETGROUPS => {
            if !p.creds.lock().is_root() {
                return Err(EPERM);
            }
            if a[1] > larp_abi::NGROUPS {
                return Err(EINVAL);
            }
            let raw = user_bytes(a[0] as u64, a[1] * 4)?;
            let mut c = p.creds.lock();
            c.groups = [0; larp_abi::NGROUPS];
            for (i, ch) in raw.chunks(4).enumerate() {
                c.groups[i] = u32::from_le_bytes(ch.try_into().unwrap());
            }
            c.ngroups = a[1] as u32;
            Ok(0)
        }
        nr::CHMOD => {
            let path = path_arg(p, a[0], a[1])?;
            let inode = fs::resolve(&path)?;
            let st = inode.stat();
            let c = *p.creds.lock();
            if !c.is_root() && c.euid != st.uid {
                return Err(EPERM);
            }
            let mut mode = a[2] as u32 & larp_abi::mode::ALL;
            // Üyesi olmadığı grubun setgid bitini sıradan kullanıcı koyamaz.
            if !c.is_root() && !c.in_group(st.gid) {
                mode &= !larp_abi::mode::SETGID;
            }
            inode.set_attr(Some(mode), None, None).map(|_| 0)
        }
        nr::CHOWN => {
            let path = path_arg(p, a[0], a[1])?;
            if !p.creds.lock().is_root() {
                return Err(EPERM);
            }
            let inode = fs::resolve(&path)?;
            let uid = (a[2] as u32 != u32::MAX).then_some(a[2] as u32);
            let gid = (a[3] as u32 != u32::MAX).then_some(a[3] as u32);
            // Sahip değişince setuid/setgid bitleri düşer (güvenlik).
            let mode = inode.stat().mode & !(larp_abi::mode::SETUID | larp_abi::mode::SETGID);
            inode.set_attr(Some(mode), uid, gid).map(|_| 0)
        }
        nr::MOUNT => {
            let dev = user_string(a[0] as u64, a[1])?;
            let dev = dev.as_str();
            let target = path_arg(p, a[2], a[3])?;
            fs::mount_device(dev, &target).map(|_| 0)
        }
        nr::UMOUNT => fs::unmount(&path_arg(p, a[0], a[1])?).map(|_| 0),
        nr::SYNC => {
            fs::sync_all();
            Ok(0)
        }
        nr::STATFS => {
            let path = path_arg(p, a[0], a[1])?;
            fs::resolve(&path)?;
            let m = fs::mount_of(&path).ok_or(ENOENT)?;
            let mut st = larp_abi::StatFs::default();
            if let Some((t, f)) = m.usage {
                st.total = t;
                st.free = f;
            }
            let copy = |dst: &mut [u8], src: &str| {
                let n = src.len().min(dst.len());
                dst[..n].copy_from_slice(&src.as_bytes()[..n]);
            };
            copy(&mut st.fs_name, m.fs_name);
            copy(&mut st.source, &m.source);
            copy(&mut st.mount_point, &m.path);
            proc::write_user(a[2] as u64, &st).map(|_| 0)
        }
        nr::POLL => sys_poll(p, a),
        nr::FB_INFO => crate::drivers::fbdev::info(a[0] as u64),
        nr::FB_MAP => crate::drivers::fbdev::map(p),
        n if (nr::SOCKET..=nr::SHUTDOWN).contains(&n) => crate::net::syscall(p, n, a),
        _ => Err(ENOSYS),
    }
}

/// `SpawnRequest`ten okunan, çekirdeğe kopyalanmış istek
struct SpawnArgs {
    path: String,
    args: Vec<String>,
    env: Vec<String>,
    fds: Vec<(usize, Arc<crate::fs::File>)>,
    pgid: i64,
    flags: u64,
}

impl SpawnArgs {
    fn read(p: &Arc<Process>, ptr: u64) -> KResult<SpawnArgs> {
        let r: larp_abi::spawn::SpawnRequest = proc::read_user(ptr)?;
        let path = path_arg(p, r.path as usize, r.path_len as usize)?;
        let split = |ptr: u64, len: u64| -> KResult<Vec<String>> {
            if len == 0 {
                return Ok(Vec::new());
            }
            if len as usize > 128 * 1024 {
                return Err(E2BIG);
            }
            let s = String::from_utf8(user_bytes(ptr, len as usize)?).map_err(|_| EINVAL)?;
            Ok(s.split('\0').map(String::from).collect())
        };
        let args = split(r.args, r.args_len)?;
        let env = split(r.env, r.env_len)?;
        let mut fds = Vec::new();
        if r.fd_count > 0 {
            if r.fd_count > 64 {
                return Err(EINVAL);
            }
            let pairs = user_bytes(r.fds, r.fd_count as usize * 8)?;
            for c in pairs.chunks(8) {
                let child = u32::from_le_bytes(c[0..4].try_into().unwrap()) as usize;
                let parent = u32::from_le_bytes(c[4..8].try_into().unwrap()) as usize;
                fds.push((child, p.get_fd(parent)?));
            }
        }
        Ok(SpawnArgs { path, args, env, fds, pgid: r.pgid, flags: r.flags })
    }

    fn argv<'a>(&'a self, path: &'a str) -> Vec<&'a str> {
        if self.args.is_empty() {
            alloc::vec![path]
        } else {
            self.args.iter().map(String::as_str).collect()
        }
    }
}

fn sys_exec(p: &Arc<Process>, frame: &mut TrapFrame, req: usize) -> KResult<usize> {
    let req = SpawnArgs::read(p, req as u64)?;
    let args = req.argv(&req.path);
    let env: Vec<&str> = req.env.iter().map(String::as_str).collect();
    proc::exec(p, frame, &req.path, &args, &env)?;
    Ok(0)
}

fn sys_spawn(p: &Arc<Process>, a: [usize; 6]) -> KResult<usize> {
    // a0/a1: yol; a2/a3: argümanlar (NUL ile ayrılmış); a4/a5: fd eşleme dizisi [(alt, üst) u32 çiftleri]
    let path = path_arg(p, a[0], a[1])?;
    if a[3] > 128 * 1024 {
        return Err(E2BIG);
    }
    let args_buf = user_bytes(a[2] as u64, a[3])?;
    let args_str = core::str::from_utf8(&args_buf).map_err(|_| EINVAL)?;
    let args: Vec<&str> = if args_str.is_empty() {
        Vec::new()
    } else {
        args_str.split('\0').collect()
    };
    let mut fd_map = Vec::new();
    if a[5] > 0 {
        if a[5] > 64 {
            return Err(EINVAL);
        }
        let pairs = user_bytes(a[4] as u64, a[5] * 8)?;
        for c in pairs.chunks(8) {
            let child = u32::from_le_bytes(c[0..4].try_into().unwrap()) as usize;
            let parent = u32::from_le_bytes(c[4..8].try_into().unwrap()) as usize;
            fd_map.push((child, p.get_fd(parent)?));
        }
    }
    let mut argv: Vec<&str> = Vec::with_capacity(args.len() + 1);
    if args.is_empty() {
        argv.push(path.as_str());
    } else {
        argv.extend(args);
    }
    proc::spawn(&path, &argv, fd_map, Some(p)).map(|pid| pid as usize)
}

fn sys_readdir(p: &Arc<Process>, a: [usize; 6]) -> KResult<usize> {
    // Dizindeki girdileri dosya konumundan itibaren arabelleğe yazar; konum = girdi indeksi.
    let f = p.get_fd(a[0])?;
    let entries = f.inode.readdir()?;
    let mut out = alloc::vec![0u8; a[2].min(1 << 20)];
    let mut idx = f.offset() as usize;
    let mut written = 0;
    let hdr = core::mem::size_of::<larp_abi::DirEntryHeader>();
    while idx < entries.len() {
        let e = &entries[idx];
        let name = e.name.as_bytes();
        let rec = (hdr + name.len()).next_multiple_of(8);
        if written + rec > out.len() {
            break;
        }
        let h = larp_abi::DirEntryHeader {
            rec_len: rec as u16,
            name_len: name.len() as u16,
            kind: e.kind as u8,
            _pad: [0; 3],
            inode: e.inode,
        };
        let hb = unsafe { core::slice::from_raw_parts(&h as *const _ as *const u8, hdr) };
        out[written..written + hdr].copy_from_slice(hb);
        out[written + hdr..written + hdr + name.len()].copy_from_slice(name);
        written += rec;
        idx += 1;
    }
    if written == 0 && idx < entries.len() {
        return Err(EINVAL);
    }
    copy_to_user(a[1] as u64, &out[..written])?;
    f.set_offset(idx as u64);
    Ok(written)
}

fn sys_sysinfo(ptr: u64) -> KResult<usize> {
    let st = crate::mm::frame::stats();
    let mut info = larp_abi::SysInfo {
        uptime_ns: crate::time::uptime_ns(),
        total_memory: st.total_bytes,
        free_memory: st.free_bytes,
        heap_used: crate::mm::heap::used_bytes() as u64,
        cache_memory: (crate::fs::pagecache::cached_pages() * crate::fs::pagecache::PAGE) as u64,
        swap_total: crate::mm::swap::stats().0,
        swap_free: crate::mm::swap::stats().1,
        cpu_count: crate::smp::cpu_count() as u32,
        process_count: proc::all().len() as u32,
        thread_count: task::thread_count() as u32,
        ..Default::default()
    };
    for i in 0..crate::smp::cpu_count() {
        if let Some(c) = crate::smp::cpu(i) {
            let t = c.ticks.load(Ordering::Relaxed);
            info.cpu_total_ticks += t;
            info.cpu_busy_ticks += t.saturating_sub(c.idle_ticks.load(Ordering::Relaxed));
        }
    }
    let v = crate::VERSION.as_bytes();
    info.kernel_version[..v.len().min(16)].copy_from_slice(&v[..v.len().min(16)]);
    let mut b = [0u8; 48];
    let brand = cpu::brand(&mut b).as_bytes();
    info.cpu_brand[..brand.len()].copy_from_slice(brand);
    proc::write_user(ptr, &info).map(|_| 0)
}

fn sys_proclist(ptr: u64, max: usize) -> KResult<usize> {
    let procs = proc::all();
    let n = procs.len().min(max);
    let size = core::mem::size_of::<larp_abi::ProcInfo>();
    let mut out = alloc::vec![0u8; n * size];
    for (i, p) in procs.iter().take(n).enumerate() {
        let threads = p.threads.lock().clone();
        let mut info = larp_abi::ProcInfo {
            pid: p.pid as u32,
            ppid: p.ppid.load(Ordering::Relaxed) as u32,
            threads: threads
                .iter()
                .filter(|t| t.state() != task::State::Dead)
                .count() as u32,
            state: p.state() as u8,
            // Milisaniye cinsinden işlemci süresi
            cpu_ticks: threads
                .iter()
                .map(|t| t.cpu_ticks.load(Ordering::Relaxed))
                .sum::<u64>()
                * 1000
                / crate::time::HZ,
            memory: p.memory_usage(),
            ..Default::default()
        };
        info.uid = p.creds.lock().euid;
        info.pgid = p.pgid.load(Ordering::Relaxed) as u32;
        let name = p.name.lock().clone();
        let name = name.as_bytes();
        let l = name.len().min(31);
        info.name[..l].copy_from_slice(&name[..l]);
        let b = unsafe { core::slice::from_raw_parts(&info as *const _ as *const u8, size) };
        out[i * size..(i + 1) * size].copy_from_slice(b);
    }
    copy_to_user(ptr, &out)?;
    Ok(n)
}

/// Okuma/yazma kernel arabelleği üzerinden yapılır (kullanıcı belleğine
/// yalnızca kopya ile dokunulur). Büyük istekler parçalanır; boru, terminal
/// gibi aranamaz dosyalarda yalnızca bir parça (kısa okuma doğal).
const IO_CHUNK: usize = 256 * 1024;

fn sys_read(p: &Arc<Process>, fd: usize, ptr: u64, len: usize) -> KResult<usize> {
    let f = p.get_fd(fd)?;
    if len == 0 {
        return f.read(&mut []);
    }
    proc::validate_user(p, ptr, len.min(IO_CHUNK), true)?;
    let mut buf = alloc::vec![0u8; len.min(IO_CHUNK)];
    let mut total = 0;
    while total < len {
        let want = (len - total).min(IO_CHUNK);
        let n = match f.read(&mut buf[..want]) {
            Ok(n) => n,
            Err(e) if total == 0 => return Err(e),
            Err(_) => break,
        };
        copy_to_user(ptr + total as u64, &buf[..n])?;
        total += n;
        if n < want || !f.inode.is_seekable() {
            break;
        }
    }
    Ok(total)
}

fn sys_write(p: &Arc<Process>, fd: usize, ptr: u64, len: usize) -> KResult<usize> {
    let f = p.get_fd(fd)?;
    let mut buf = alloc::vec![0u8; len.min(IO_CHUNK)];
    let mut total = 0;
    loop {
        let want = (len - total).min(IO_CHUNK);
        proc::copy_from_user(ptr + total as u64, &mut buf[..want])?;
        let n = match f.write(&buf[..want]) {
            Ok(n) => n,
            Err(e) if total == 0 => return Err(e),
            Err(_) => break,
        };
        total += n;
        if n < want || total >= len {
            break;
        }
    }
    Ok(total)
}

fn sys_poll(p: &Arc<Process>, a: [usize; 6]) -> KResult<usize> {
    // a0: PollFd dizisi, a1: adet, a2: zaman aşımı (ms, usize::MAX = sonsuz)
    let count = a[1];
    if count > 64 {
        return Err(EINVAL);
    }
    let size = core::mem::size_of::<larp_abi::PollFd>();
    let mut fds: Vec<larp_abi::PollFd> = Vec::with_capacity(count);
    for i in 0..count {
        fds.push(proc::read_user(a[0] as u64 + (i * size) as u64)?);
    }
    let files: Vec<Option<Arc<fs::File>>> =
        fds.iter().map(|f| if f.fd < 0 { None } else { p.get_fd(f.fd as usize).ok() }).collect();
    let deadline = if a[2] == usize::MAX {
        u64::MAX
    } else {
        crate::time::uptime_ns().saturating_add((a[2] as u64).saturating_mul(1_000_000))
    };

    loop {
        let mut ready = 0;
        for (pf, f) in fds.iter_mut().zip(files.iter()) {
            pf.revents = match f {
                Some(f) => f.inode.poll() & (pf.events | larp_abi::POLL_HUP),
                None if pf.fd < 0 => 0,
                None => larp_abi::POLL_HUP,
            };
            if pf.revents != 0 {
                ready += 1;
            }
        }
        let now = crate::time::uptime_ns();
        if ready > 0 || now >= deadline || task::current().interrupted() {
            for (i, pf) in fds.iter().enumerate() {
                proc::write_user(a[0] as u64 + (i * size) as u64, pf)?;
            }
            return Ok(ready);
        }
        // İlk kuyruğu olan dosyada (veya kısa bir süre) bekle, sonra yeniden yokla.
        let wait_ns = (deadline - now).min(10_000_000);
        match files
            .iter()
            .flatten()
            .find_map(|f| f.inode.wait_queue().map(|_| f.clone()))
        {
            Some(f) if files.iter().flatten().count() == 1 => {
                let wq = f.inode.wait_queue().unwrap();
                let ev = fds[0].events | larp_abi::POLL_HUP;
                wq.wait_until_timeout(|| f.inode.poll() & ev != 0, wait_ns);
            }
            _ => task::sleep_ns(wait_ns.min(5_000_000)),
        }
    }
}

/// Öncelik çağrılarının hedefi: süreç (tüm iş parçacıkları) ya da tek iş parçacığı.
fn priority_targets(p: &Arc<Process>, kind: usize, id: u64) -> KResult<alloc::vec::Vec<Arc<task::Thread>>> {
    match kind {
        0 => {
            let target = if id == 0 || id == p.pid { p.clone() } else { proc::get(id).ok_or(ESRCH)? };
            let v = target.threads.lock().clone();
            if v.is_empty() { Err(ESRCH) } else { Ok(v) }
        }
        1 => {
            let t = if id == 0 { task::current() } else { task::find(id).ok_or(ESRCH)? };
            if t.pid.load(Ordering::Relaxed) == 0 {
                return Err(EPERM);
            }
            Ok(alloc::vec![t])
        }
        _ => Err(EINVAL),
    }
}
