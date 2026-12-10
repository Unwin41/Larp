//! Sayfalı bayt deposu: bellek içi dosyaların içeriği.
//!
//! İçerik 4 KiB'lık ayrı sayfalarda tutulur; büyük dosyalar için bitişik
//! bellek gerekmez, büyürken kopyalanmaz. Hiç yazılmamış sayfalar (seyrek
//! dosyalar) yer kaplamaz ve sıfır okunur. Yalnızca `alloc` kullanır;
//! ana makinede birim testleriyle de derlenir (tools/hosttest).

use alloc::alloc::{Layout, alloc_zeroed, dealloc};
use alloc::vec::Vec;
use core::ptr::NonNull;

pub const PAGE: usize = 4096;

/// Bellek yetmediğinde dönen hata
#[derive(Debug, PartialEq, Eq)]
pub struct OutOfMemory;

struct Page(NonNull<[u8; PAGE]>);

unsafe impl Send for Page {}
unsafe impl Sync for Page {}

impl Page {
    fn new() -> Result<Page, OutOfMemory> {
        let p = unsafe { alloc_zeroed(Layout::new::<[u8; PAGE]>()) } as *mut [u8; PAGE];
        NonNull::new(p).map(Page).ok_or(OutOfMemory)
    }
    fn bytes(&self) -> &[u8; PAGE] {
        unsafe { self.0.as_ref() }
    }
    fn bytes_mut(&mut self) -> &mut [u8; PAGE] {
        unsafe { self.0.as_mut() }
    }
}

impl Drop for Page {
    fn drop(&mut self) {
        unsafe { dealloc(self.0.as_ptr() as *mut u8, Layout::new::<[u8; PAGE]>()) };
    }
}

#[derive(Default)]
pub struct PagedBuf {
    len: usize,
    pages: Vec<Option<Page>>,
}

impl PagedBuf {
    pub const fn new() -> PagedBuf {
        PagedBuf { len: 0, pages: Vec::new() }
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Bellekte gerçekten ayrılmış sayfa sayısı.
    pub fn resident_pages(&self) -> usize {
        self.pages.iter().filter(|p| p.is_some()).count()
    }

    pub fn read_at(&self, off: usize, buf: &mut [u8]) -> usize {
        if off >= self.len {
            return 0;
        }
        let n = buf.len().min(self.len - off);
        let mut done = 0;
        while done < n {
            let pos = off + done;
            let (pi, po) = (pos / PAGE, pos % PAGE);
            let k = (PAGE - po).min(n - done);
            match self.pages.get(pi).and_then(|p| p.as_ref()) {
                Some(p) => buf[done..done + k].copy_from_slice(&p.bytes()[po..po + k]),
                None => buf[done..done + k].fill(0),
            }
            done += k;
        }
        n
    }

    pub fn write_at(&mut self, off: usize, buf: &[u8]) -> Result<(), OutOfMemory> {
        let end = off.checked_add(buf.len()).ok_or(OutOfMemory)?;
        let need = end.div_ceil(PAGE);
        if self.pages.len() < need {
            self.pages.try_reserve(need - self.pages.len()).map_err(|_| OutOfMemory)?;
            self.pages.resize_with(need, || None);
        }
        let mut done = 0;
        while done < buf.len() {
            let pos = off + done;
            let (pi, po) = (pos / PAGE, pos % PAGE);
            let k = (PAGE - po).min(buf.len() - done);
            let slot = &mut self.pages[pi];
            if slot.is_none() {
                *slot = Some(Page::new()?);
            }
            if let Some(p) = slot {
                p.bytes_mut()[po..po + k].copy_from_slice(&buf[done..done + k]);
            }
            done += k;
        }
        self.len = self.len.max(end);
        Ok(())
    }

    /// Boyu değiştirir; büyütülen kısım sıfırdır (yer ayrılmaz).
    pub fn truncate(&mut self, size: usize) {
        if size < self.len {
            let keep = size.div_ceil(PAGE);
            self.pages.truncate(keep);
            self.pages.shrink_to_fit();
            // Son sayfanın kesilen kuyruğunu sıfırla: sonra büyütülürse sıfır okunmalı.
            if size % PAGE != 0
                && let Some(Some(p)) = self.pages.last_mut()
            {
                p.bytes_mut()[size % PAGE..].fill(0);
            }
        }
        self.len = size;
    }

    pub fn clear(&mut self) {
        self.pages.clear();
        self.len = 0;
    }
}
