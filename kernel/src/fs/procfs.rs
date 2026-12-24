//! /proc: çekirdek bilgilerini metin dosyaları olarak sunar.

use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::any::Any;
use core::fmt::Write;

use larp_abi::{Stat, errno::*};

use super::{DirEntry, FileType, Inode, KResult, alloc_inode_number};
use crate::util::Bytes;

type Generator = fn() -> String;
type BinGenerator = fn() -> Vec<u8>;
type StaticGenerator = fn() -> &'static [u8];

/// İkili içerikli dosyalar
const BIN_FILES: &[(&str, BinGenerator)] = &[("acpi.bin", crate::acpi::raw_tables)];

/// Bellekte sabit duran içerik (kopyalanmadan okunur)
const STATIC_FILES: &[(&str, StaticGenerator)] = &[("cekirdek", crate::boot::kernel_file)];

const FILES: &[(&str, Generator)] = &[
    ("version", gen_version),
    ("uptime", gen_uptime),
    ("meminfo", gen_meminfo),
    ("cpuinfo", gen_cpuinfo),
    ("mounts", gen_mounts),
    ("tasks", gen_tasks),
    ("kmsg", gen_kmsg),
    ("interrupts", gen_interrupts),
    ("pci", crate::drivers::pci::describe),
    ("disks", crate::block::describe),
    ("cache", gen_cache),
    ("takas", crate::mm::swap::report),
    ("net", crate::net::describe),
    ("sound", crate::drivers::hda::describe),
    ("codec", crate::drivers::hda::describe_codecs),
    ("acpi", gen_acpi),
    ("aml", crate::acpi_rt::dump),
    ("pil", crate::acpi_rt::power_report),
    ("usb", crate::drivers::usb::describe),
    ("zamanlayici", crate::task::sched_report),
    ("shm", crate::shm::report),
    ("cmdline", gen_cmdline),
];

fn gen_cmdline() -> String {
    let mut s = String::from(crate::boot::cmdline());
    s.push('\n');
    s
}

fn gen_acpi() -> String {
    crate::acpi::describe() + &crate::acpi_rt::summary()
}

fn gen_cache() -> String {
    let (blocks, dirty, hits, misses) = crate::block::cache::stats();
    alloc::format!(
        "bloklar: {blocks} ({})\nkirli: {dirty}\nisabet: {hits}\nıska: {misses}\n",
        Bytes(blocks as u64 * 4096)
    )
}

pub struct ProcDir {
    ino: u64,
    files: Vec<Arc<ProcFile>>,
}

pub struct ProcFile {
    ino: u64,
    name: &'static str,
    generate: Gen,
}

#[derive(Clone, Copy)]
enum Gen {
    Text(Generator),
    Bin(BinGenerator),
    Static(StaticGenerator),
}

/// Üretilen ya da sabit içerik
enum Content {
    Owned(Vec<u8>),
    Static(&'static [u8]),
}

impl core::ops::Deref for Content {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        match self {
            Content::Owned(v) => v,
            Content::Static(s) => s,
        }
    }
}

impl Gen {
    fn bytes(self) -> Content {
        match self {
            Gen::Text(f) => Content::Owned(f().into_bytes()),
            Gen::Bin(f) => Content::Owned(f()),
            Gen::Static(f) => Content::Static(f()),
        }
    }
}

pub fn new() -> Arc<ProcDir> {
    Arc::new(ProcDir {
        ino: alloc_inode_number(),
        files: FILES
            .iter()
            .map(|&(name, g)| (name, Gen::Text(g)))
            .chain(BIN_FILES.iter().map(|&(name, g)| (name, Gen::Bin(g))))
            .chain(STATIC_FILES.iter().map(|&(name, g)| (name, Gen::Static(g))))
            .map(|(name, generate)| Arc::new(ProcFile { ino: alloc_inode_number(), name, generate }))
            .collect(),
    })
}

impl Inode for ProcDir {
    fn stat(&self) -> Stat {
        Stat {
            kind: FileType::Directory as u8,
            inode: self.ino,
            mode: 0o555,
            nlink: 2,
            ..Default::default()
        }
    }
    fn kind(&self) -> FileType {
        FileType::Directory
    }
    fn lookup(&self, name: &str) -> KResult<Arc<dyn Inode>> {
        self.files
            .iter()
            .find(|f| f.name == name)
            .map(|f| f.clone() as Arc<dyn Inode>)
            .ok_or(ENOENT)
    }
    fn readdir(&self) -> KResult<Vec<DirEntry>> {
        Ok(self
            .files
            .iter()
            .map(|f| DirEntry {
                name: String::from(f.name),
                kind: FileType::File,
                inode: f.ino,
            })
            .collect())
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
}

impl Inode for ProcFile {
    fn stat(&self) -> Stat {
        Stat {
            kind: FileType::File as u8,
            inode: self.ino,
            mode: 0o444,
            nlink: 1,
            size: self.generate.bytes().len() as u64,
            mtime: crate::time::now_unix(),
            ..Default::default()
        }
    }
    fn kind(&self) -> FileType {
        FileType::File
    }
    fn read_at(&self, offset: u64, buf: &mut [u8], _: bool) -> KResult<usize> {
        let s = self.generate.bytes();
        let b = &s[..];
        let off = offset as usize;
        if off >= b.len() {
            return Ok(0);
        }
        let n = buf.len().min(b.len() - off);
        buf[..n].copy_from_slice(&b[off..off + n]);
        Ok(n)
    }
    fn write_at(&self, _: u64, _: &[u8]) -> KResult<usize> {
        Err(EROFS)
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
}

fn gen_version() -> String {
    let mut s = String::new();
    let _ = writeln!(
        s,
        "Larp {} (x86_64) — Rust ile yazılmış işletim sistemi",
        crate::VERSION
    );
    s
}

fn gen_uptime() -> String {
    let ms = crate::time::uptime_ms();
    let mut s = String::new();
    let _ = writeln!(s, "{}.{:03}", ms / 1000, ms % 1000);
    s
}

fn gen_meminfo() -> String {
    let st = crate::mm::frame::stats();
    let mut s = String::new();
    let _ = writeln!(s, "Toplam:      {}", Bytes(st.total_bytes));
    let _ = writeln!(s, "Boş:         {}", Bytes(st.free_bytes));
    let _ = writeln!(s, "Kullanılan:  {}", Bytes(st.total_bytes - st.free_bytes));
    let _ = writeln!(
        s,
        "Dosya önbelleği: {}",
        Bytes((super::pagecache::cached_pages() * super::pagecache::PAGE) as u64)
    );
    let _ = writeln!(
        s,
        "Kernel heap: {}",
        Bytes(crate::mm::heap::used_bytes() as u64)
    );
    s
}

fn gen_cpuinfo() -> String {
    let mut s = String::new();
    let mut b = [0u8; 48];
    let mut v = [0u8; 12];
    let brand = String::from(crate::arch::cpu::brand(&mut b));
    let vendor = String::from(crate::arch::cpu::vendor(&mut v));
    for i in 0..crate::smp::cpu_count() {
        if let Some(c) = crate::smp::cpu(i) {
            let ticks = c.ticks.load(core::sync::atomic::Ordering::Relaxed).max(1);
            let idle = c.idle_ticks.load(core::sync::atomic::Ordering::Relaxed);
            let _ = writeln!(
                s,
                "işlemci {i}: {brand} ({vendor}), APIC {} , yük %{}",
                c.apic_id,
                100 - (idle * 100 / ticks).min(100)
            );
        }
    }
    let _ = writeln!(s, "TSC: {} MHz", crate::time::tsc_hz() / 1_000_000);
    let _ = writeln!(s, "kayan nokta: {}", crate::arch::fpu::describe());
    let _ = writeln!(s, "boşta bekleme: {}", crate::arch::idle::describe());
    s
}

fn gen_mounts() -> String {
    let mut s = String::new();
    for m in super::mounts() {
        let (total, free) = m.usage.unwrap_or((0, 0));
        let _ = writeln!(
            s,
            "{} {} {} {} {}",
            m.source, m.path, m.fs_name, total, free
        );
    }
    s
}

fn gen_tasks() -> String {
    let mut s = String::new();
    let _ = writeln!(
        s,
        "{:>5} {:>5} {:<10} {:>4} {:>4} {:>8}  AD",
        "TID", "PID", "DURUM", "CPU", "NICE", "SÜRE(ms)"
    );
    for t in crate::task::list_threads() {
        let _ = writeln!(
            s,
            "{:>5} {:>5} {:<10} {:>4} {:>4} {:>8}  {}",
            t.id,
            t.pid,
            t.state.name(),
            t.last_cpu,
            t.nice,
            t.cpu_ticks * 1000 / crate::time::HZ,
            t.name
        );
    }
    s
}

fn gen_kmsg() -> String {
    crate::logger::history()
}

fn gen_interrupts() -> String {
    let mut s = String::new();
    for i in 0..crate::smp::cpu_count() {
        if let Some(c) = crate::smp::cpu(i) {
            let _ = writeln!(
                s,
                "CPU{i}: {} zamanlayıcı tıkı",
                c.ticks.load(core::sync::atomic::Ordering::Relaxed)
            );
        }
    }
    s
}
