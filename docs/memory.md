# Memory management

Larp runs in the higher half. The kernel is linked at `0xffffffff80000000`,
and physical memory is reached through the HHDM (higher-half direct map). The
kernel builds its own page tables; it does not keep the bootloader's tables.

| Kernel range | Use |
|---|---|
| `0xffff_8000_0000_0000` | HHDM |
| `0xffff_c000_0000_0000` | MMIO and physical windows |
| `0xffff_d000_0000_0000` | Kernel stacks |
| `0xffff_e000_0000_0000` | Large virtually contiguous allocations |
| `0xffff_ffff_8000_0000` | Kernel image |

## Physical memory

`kernel/src/mm/frame.rs` implements a buddy allocator. Blocks range from
4 KiB to 8 MiB and merge with their buddy when both halves are free. The
allocator is built from the Limine memory map at boot; memory below 1 MiB is
not handed to it. Bootloader-reclaimable memory is returned to the allocator
after the initrd has been unpacked (except the pages holding the kernel file).
The initrd modules themselves stay in place: files in the root ramfs read their
contents directly from them, and only pages that are written to are copied
(`fs/paged.rs`).

## Paging

`kernel/src/mm/paging.rs` and `kernel/src/mm/mod.rs` build and edit page
tables.

- The HHDM maps RAM and ACPI regions with 2 MiB pages.
- Kernel text, rodata and data get separate W^X permissions.
- The framebuffer is mapped write-combining through PAT.
- MMIO regions are mapped uncached.
- Each process has its own address space, switched through CR3. A thread's CR3
  is cleared atomically before the page tables are freed.

NX, SMEP, SMAP and UMIP are enabled when the CPU supports them. With SMAP on,
the kernel touches user memory only through the fault-tolerant copy routine in
`arch/x86_64/uaccess.rs`.

## Kernel heap and stacks

`kernel/src/mm/heap.rs` supplies the `alloc` heap (`Vec`, `String`, `Box`,
`BTreeMap`). A slab allocator serves eight size classes from 16 B to 2 KiB;
larger requests go to the buddy allocator.

Kernel stacks are 64 KiB with an unmapped guard page below them. The stack of a
finished thread is kept on a free list and reused.

## User address space

Programs are static executables; there is no dynamic linker. Position
independent ones are loaded at a random base. The stack is 8 MiB with a
randomized top; the upper 64 KiB is mapped at load time and the rest on first
use. The `mmap` area has a random base, with a guard page between regions.
ASLR can be turned off with the `aslr=0` kernel command line option.

Anonymous memory is allocated on first access by the page fault handler.
Shared mappings are available for shared memory objects (`memfd`, named shm).
A private file mapping is not demand paged: the file contents are copied into
anonymous pages when it is mapped.

## Page cache

`kernel/src/fs/pagecache.rs` caches the contents of ext2 files in 4 KiB pages.
(FAT32 and file system metadata go through the block cache instead.) Sequential
reads use read-ahead. Writes stay dirty in the cache and are written out by the
`kpaged` task every 5 seconds, on `sync`, or when space is needed. The cache is
limited to half of RAM and shrinks when free memory runs low.

## Swap

`kernel/src/mm/swap.rs` writes rarely used anonymous user pages to a swap
partition or a file on ext2, using the Linux `SWAPSPACE2` header. `kswapd`
first shrinks the page cache, then writes pages out, skipping recently accessed
ones on its first pass. A page fault reads the page back. Pages that are still
being written stay in the swap cache and can be mapped again immediately.
Shared and device mappings are not swapped. Swap is managed with `mkswap`,
`swapon` and `swapoff`; `/proc/takas` shows the active areas.
