//! git ile uyumlu sürüm denetimi. Depo biçimi, dizin, paketler ve ağ
//! protokolü gerçek git'inkilerle aynıdır; ikisi aynı depoda çalışabilir.
//!
//! İşletim sistemine yalnızca [`os`] üzerinden dokunulur: aynı kod ana
//! makinede gerçek git'le karşılaştırılarak sınanır (`tools/hosttest`).

pub mod cmd;
pub mod combined;
pub mod config;
pub mod diff;
pub mod history;
pub mod ignore;
pub mod index;
pub mod merge;
pub mod object;
pub mod os;
pub mod pack;
pub mod remote;
pub mod repo;
pub mod seq;
pub mod sync;
pub mod ui;
pub mod worktree;

/// Ağdan kabul edilen en büyük paket
pub const MAX_PACK: usize = 1 << 30;

pub use cmd::main;
