//! `liblarp::git`: işletim sistemi katmanı ([`os`]) dışındaki her şey olduğu gibi.
//! `gitlarp` programı bunu gerçek git'le karşılaştırmak için kullanır.

pub use cmd::main;

#[path = "../../../userspace/liblarp/src/git/cmd.rs"]
pub mod cmd;
#[path = "../../../userspace/liblarp/src/git/combined.rs"]
pub mod combined;
#[path = "../../../userspace/liblarp/src/git/config.rs"]
pub mod config;
#[path = "../../../userspace/liblarp/src/git/diff.rs"]
pub mod diff;
#[path = "../../../userspace/liblarp/src/git/history.rs"]
pub mod history;
#[path = "../../../userspace/liblarp/src/git/ignore.rs"]
pub mod ignore;
#[path = "../../../userspace/liblarp/src/git/index.rs"]
pub mod index;
#[path = "../../../userspace/liblarp/src/git/merge.rs"]
pub mod merge;
#[path = "../../../userspace/liblarp/src/git/object.rs"]
pub mod object;
#[path = "git_os.rs"]
pub mod os;
#[path = "../../../userspace/liblarp/src/git/pack.rs"]
pub mod pack;
#[path = "../../../userspace/liblarp/src/git/remote.rs"]
pub mod remote;
#[path = "../../../userspace/liblarp/src/git/repo.rs"]
pub mod repo;
#[path = "../../../userspace/liblarp/src/git/seq.rs"]
pub mod seq;
#[path = "../../../userspace/liblarp/src/git/sync.rs"]
pub mod sync;
#[path = "../../../userspace/liblarp/src/git/ui.rs"]
pub mod ui;
#[path = "../../../userspace/liblarp/src/git/worktree.rs"]
pub mod worktree;

/// Alınabilecek en büyük paket
pub const MAX_PACK: usize = 1 << 30;
