# Virtual file system

The VFS is in `kernel/src/fs/mod.rs`. It connects path lookup, mounts, open
files and the concrete file systems. Every object implements the `Inode` trait:
stat, read/write, truncate, lookup, create, unlink, rename, readdir, link,
symlink, readlink, ioctl, poll, and setting attributes and times.

## Paths and mounts

`kernel/src/fs/path.rs` normalizes paths (`.`, `..`, repeated slashes). Mounts
are kept in a table and lookup starts at the longest matching mount point.
Symbolic links are followed during lookup, while `lstat` and `readlink` see the
link itself. Following stops with `ELOOP` after 40 links.

## File systems

| File system | Location | Notes |
|---|---|---|
| ramfs | `fs/ramfs.rs` | Root of the live system, and `/tmp`. File contents are stored in separate pages (`fs/paged.rs`), so sparse files take no space for holes. |
| initramfs | `fs/tar.rs` | USTAR archives loaded as Limine modules (`initrd.tar`, `oyunlar.tar`). The directory tree is built in ramfs; file contents are read in place. |
| devfs | `fs/devfs.rs` | `/dev/tty`, `/dev/console`, `/dev/null`, `/dev/zero`, `/dev/random`, `/dev/input`, `/dev/dsp`, and disks and partitions |
| procfs | `fs/procfs.rs` | Read-only files generated on demand (`/proc/net`, `/proc/tasks`, ...) |
| FAT32 | `fs/fat.rs` | Read/write, long names (`fs/fatname.rs`), directories, rename, truncate |
| ext2 | `fs/ext2.rs` | Read/write, permissions, symlinks, hard links, 1/2/4 KiB blocks, indirect blocks up to triple, sparse files, clean-unmount flag. No journal. Unknown read-only-compatible features mount read-only; unknown incompatible features are refused. |

FAT32 and ext2 partitions are mounted automatically under `/mnt/<disk>`.

With `root=PARTUUID=…`, `root=LABEL=…` or `root=vda3` on the kernel command
line, an ext2 partition becomes `/`. If it cannot be found or has no
`/bin/init`, the system continues with the initrd root. `kur` installs Larp
this way.

## Block layer and caches

`kernel/src/block/` has the block device interface, MBR/GPT parsing and a 4 KiB
write-back LRU cache (1 to 16 MiB depending on RAM). The `bdflush` task writes
dirty blocks every 5 seconds; `sync` flushes file systems and caches. ext2 file
contents are cached separately in the page cache (see
[memory.md](memory.md#page-cache)).

## Pipes and terminals

Pipes are 64 KiB ring buffers with blocking reads and writes and `poll`
support. Pseudo terminals (`drivers/pty.rs`) connect a master side to the TTY
line discipline, with canonical and raw modes and job-control signals.

## Users and permissions

Files have uid, gid and mode bits. The process credentials (real and effective
uid and gid, supplementary groups) decide access. Setuid and setgid bits change
the effective id on execution. In sticky directories such as `/tmp`, users
cannot delete each other's files. `/etc/shadow` holds salted, iterated SHA-256
password hashes and is readable only by root.
