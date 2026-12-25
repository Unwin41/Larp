//! 4 seviyeli sayfa tabloları (PML4 → PDPT → PD → PT).
//!
//! Sanal adres alanının üst yarısı (PML4 girişleri 256..512) kernel'e aittir ve
//! tüm adres alanlarında aynıdır: bu girişlerin gösterdiği PDPT tabloları açılışta
//! bir kez ayrılır ve her yeni adres alanına kopyalanır. Böylece kernel eşlemeleri
//! sonradan değişse bile tüm süreçlerde otomatik olarak görünür.

use core::ptr;

use super::{PAGE_SIZE, frame, phys_to_virt};
use crate::arch::cpu;

/// Basit bit bayrakları (harici crate olmadan).
mod bitflags_lite {
    #[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
    pub struct PageFlags(pub u64);

    impl PageFlags {
        pub const PRESENT: Self = Self(1 << 0);
        pub const WRITABLE: Self = Self(1 << 1);
        pub const USER: Self = Self(1 << 2);
        pub const WRITE_THROUGH: Self = Self(1 << 3);
        pub const NO_CACHE: Self = Self(1 << 4);
        pub const ACCESSED: Self = Self(1 << 5);
        pub const DIRTY: Self = Self(1 << 6);
        pub const HUGE: Self = Self(1 << 7);
        pub const GLOBAL: Self = Self(1 << 8);
        /// Yazılıma ayrılmış bit: fiziksel sayfa sürece ait değil (aygıt belleği), serbest bırakılmaz.
        pub const DEVICE: Self = Self(1 << 9);
        /// Yazılım biti: çerçeve paylaşılan bir nesneye ait, adres alanı bırakılırken serbest bırakılmaz
        pub const SHARED: Self = Self(1 << 10);
        pub const NO_EXECUTE: Self = Self(1 << 63);

        pub const fn empty() -> Self {
            Self(0)
        }
        pub const fn contains(self, other: Self) -> bool {
            self.0 & other.0 == other.0
        }
        pub const fn union(self, other: Self) -> Self {
            Self(self.0 | other.0)
        }
        pub const fn without(self, other: Self) -> Self {
            Self(self.0 & !other.0)
        }
    }

    impl core::ops::BitOr for PageFlags {
        type Output = Self;
        fn bitor(self, rhs: Self) -> Self {
            Self(self.0 | rhs.0)
        }
    }

    impl core::ops::BitOrAssign for PageFlags {
        fn bitor_assign(&mut self, rhs: Self) {
            self.0 |= rhs.0;
        }
    }
}

pub use bitflags_lite::PageFlags;

pub const ADDR_MASK: u64 = 0x000F_FFFF_FFFF_F000;
const ENTRIES: usize = 512;

/// Takastaki sayfanın girdisi: PRESENT=0, 11. yazılım biti 1 (9 ve 10
/// DEVICE/SHARED için kullanılır), 12..51. bitler
/// takas yuvası kimliği.
pub const SWAP_MARK: u64 = 1 << 11;

/// Girdi takastaki bir sayfayı mı gösteriyor? Yuva kimliğini döner.
pub fn swap_id(entry: u64) -> Option<u64> {
    (entry & 1 == 0 && entry & SWAP_MARK != 0).then_some((entry & ADDR_MASK) >> 12)
}

/// Yuva kimliğinden takas girdisi.
pub fn swap_entry(id: u64) -> u64 {
    ((id << 12) & ADDR_MASK) | SWAP_MARK
}

/// Önbellek türleri (PAT ile birlikte).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CacheMode {
    WriteBack,
    /// Framebuffer için: yazmalar birleştirilir (PAT girdisi 1).
    WriteCombining,
    /// MMIO için.
    Uncached,
}

impl CacheMode {
    fn flags(self) -> PageFlags {
        match self {
            CacheMode::WriteBack => PageFlags::empty(),
            CacheMode::WriteCombining => PageFlags::WRITE_THROUGH,
            CacheMode::Uncached => PageFlags::NO_CACHE | PageFlags::WRITE_THROUGH,
        }
    }
}

/// PAT'i ayarlar: girdi 1 = Write-Combining (diğerleri varsayılan).
pub fn init_pat() {
    // WB, WC, UC-, UC, WB, WT, UC-, UC
    const PAT: u64 = 0x0007_0406_0007_0106;
    unsafe { cpu::wrmsr(0x277, PAT) };
}

#[inline]
fn table(phys: u64) -> *mut u64 {
    phys_to_virt(phys) as *mut u64
}

#[inline]
fn indices(virt: u64) -> [usize; 4] {
    [
        ((virt >> 39) & 0x1FF) as usize,
        ((virt >> 30) & 0x1FF) as usize,
        ((virt >> 21) & 0x1FF) as usize,
        ((virt >> 12) & 0x1FF) as usize,
    ]
}

#[derive(Debug)]
pub enum MapError {
    OutOfMemory,
    AlreadyMapped,
    HugePageConflict,
}

/// Bir sayfa tablosu hiyerarşisi (adres alanı).
#[derive(Debug)]
pub struct PageTable {
    pml4: u64,
}

/// Ara seviye tablolar için izinler: en geniş izin verilir, asıl kısıtlama yaprakta.
fn intermediate_flags(user: bool) -> u64 {
    let mut f = PageFlags::PRESENT.0 | PageFlags::WRITABLE.0;
    if user {
        f |= PageFlags::USER.0;
    }
    f
}

impl PageTable {
    /// Var olan bir PML4'ü sarmalar.
    pub const fn from_phys(pml4: u64) -> Self {
        Self { pml4 }
    }

    pub fn phys(&self) -> u64 {
        self.pml4
    }

    /// Boş yeni bir adres alanı (kernel yarısı kopyalanmış).
    pub fn new_user() -> Option<Self> {
        let pml4 = frame::alloc_zeroed()?;
        let kernel = KERNEL_PML4.load(core::sync::atomic::Ordering::Acquire);
        unsafe {
            ptr::copy_nonoverlapping(table(kernel).add(256), table(pml4).add(256), 256);
        }
        Some(Self { pml4 })
    }

    /// Bir alt tabloyu döndürür; yoksa (ve `create` ise) oluşturur.
    unsafe fn next_level(
        entry: *mut u64,
        create: bool,
        user: bool,
    ) -> Result<Option<u64>, MapError> {
        unsafe {
            let e = *entry;
            if e & PageFlags::PRESENT.0 != 0 {
                if e & PageFlags::HUGE.0 != 0 {
                    return Err(MapError::HugePageConflict);
                }
                if user && e & PageFlags::USER.0 == 0 {
                    *entry = e | PageFlags::USER.0;
                }
                return Ok(Some(e & ADDR_MASK));
            }
            if !create {
                return Ok(None);
            }
            let new = frame::alloc_zeroed().ok_or(MapError::OutOfMemory)?;
            *entry = new | intermediate_flags(user);
            Ok(Some(new))
        }
    }

    /// 4 KiB'lık bir sayfa eşler.
    pub fn map(&mut self, virt: u64, phys: u64, flags: PageFlags) -> Result<(), MapError> {
        let user = flags.contains(PageFlags::USER);
        let [i4, i3, i2, i1] = indices(virt);
        unsafe {
            let pdpt = Self::next_level(table(self.pml4).add(i4), true, user)?.unwrap();
            let pd = Self::next_level(table(pdpt).add(i3), true, user)?.unwrap();
            let pt = Self::next_level(table(pd).add(i2), true, user)?.unwrap();
            let entry = table(pt).add(i1);
            if *entry & PageFlags::PRESENT.0 != 0 {
                return Err(MapError::AlreadyMapped);
            }
            *entry = (phys & ADDR_MASK) | (flags | PageFlags::PRESENT).0;
        }
        Ok(())
    }

    /// 2 MiB'lık büyük sayfa eşler.
    pub fn map_2m(&mut self, virt: u64, phys: u64, flags: PageFlags) -> Result<(), MapError> {
        let user = flags.contains(PageFlags::USER);
        let [i4, i3, i2, _] = indices(virt);
        unsafe {
            let pdpt = Self::next_level(table(self.pml4).add(i4), true, user)?.unwrap();
            let pd = Self::next_level(table(pdpt).add(i3), true, user)?.unwrap();
            let entry = table(pd).add(i2);
            if *entry & PageFlags::PRESENT.0 != 0 {
                return Err(MapError::AlreadyMapped);
            }
            // 2M sayfalarda PAT biti 12. bittir; biz yalnız PWT/PCD kullanıyoruz.
            *entry = (phys & ADDR_MASK) | (flags | PageFlags::PRESENT | PageFlags::HUGE).0;
        }
        Ok(())
    }

    /// Bir sayfanın eşlemesini kaldırır; eşlenmiş fiziksel adresi döner.
    pub fn unmap(&mut self, virt: u64) -> Option<u64> {
        let entry = self.leaf_entry(virt)?;
        unsafe {
            let e = *entry;
            if e & PageFlags::PRESENT.0 == 0 {
                return None;
            }
            *entry = 0;
            cpu::invlpg(virt);
            Some(e & ADDR_MASK)
        }
    }

    /// `virt` ya da ondan sonra, son düzey tablosu olan ilk sayfanın adresi.
    /// Boş aralıkları tablo tablo atlar (yalnızca kullanıcı yarısı için).
    pub fn next_mapped_table(&self, mut virt: u64, end: u64) -> u64 {
        while virt < end {
            let [i4, i3, i2, _] = indices(virt);
            // Eksik tablonun kapsadığı aralık (2^shift bayt) geçilir.
            let shift = unsafe {
                let e4 = *table(self.pml4).add(i4);
                if e4 & 1 == 0 {
                    39
                } else {
                    let e3 = *table(e4 & ADDR_MASK).add(i3);
                    if e3 & 1 == 0 {
                        30
                    } else if *table(e3 & ADDR_MASK).add(i2) & 1 == 0 {
                        21
                    } else {
                        return virt;
                    }
                }
            };
            virt = ((virt >> shift) + 1) << shift;
        }
        end
    }

    /// Son düzey girdinin ham değeri (sayfa tablosu yoksa `None`).
    pub fn raw_entry(&self, virt: u64) -> Option<u64> {
        self.leaf_entry(virt).map(|e| unsafe { *e })
    }

    /// Son düzey girdiyi doğrudan yazar (tablo yoksa `false`). TLB
    /// temizliği çağıranın işidir (yerel `invlpg` yapılır).
    pub fn set_raw(&mut self, virt: u64, value: u64) -> bool {
        let Some(e) = self.leaf_entry(virt) else { return false };
        unsafe { *e = value };
        cpu::invlpg(virt);
        true
    }

    /// Erişildi bitini okur ve temizler (takas için saat algoritması).
    pub fn test_and_clear_accessed(&mut self, virt: u64) -> bool {
        let Some(e) = self.leaf_entry(virt) else { return false };
        unsafe {
            let v = *e;
            if v & 1 != 0 && v & PageFlags::ACCESSED.0 != 0 {
                *e = v & !PageFlags::ACCESSED.0;
                return true;
            }
        }
        false
    }

    /// Bir sayfanın izinlerini değiştirir.
    pub fn protect(&mut self, virt: u64, flags: PageFlags) -> bool {
        let Some(entry) = self.leaf_entry(virt) else {
            return false;
        };
        unsafe {
            let e = *entry;
            if e & PageFlags::PRESENT.0 == 0 {
                return false;
            }
            *entry = (e & ADDR_MASK) | (flags | PageFlags::PRESENT).0;
        }
        cpu::invlpg(virt);
        true
    }

    fn leaf_entry(&self, virt: u64) -> Option<*mut u64> {
        let [i4, i3, i2, i1] = indices(virt);
        unsafe {
            let e4 = *table(self.pml4).add(i4);
            if e4 & 1 == 0 {
                return None;
            }
            let e3 = *table(e4 & ADDR_MASK).add(i3);
            if e3 & 1 == 0 || e3 & PageFlags::HUGE.0 != 0 {
                return None;
            }
            let e2p = table(e3 & ADDR_MASK).add(i2);
            if *e2p & 1 == 0 {
                return None;
            }
            if *e2p & PageFlags::HUGE.0 != 0 {
                return None;
            }
            Some(table(*e2p & ADDR_MASK).add(i1))
        }
    }

    /// Sanal adresi fiziksel adrese çevirir (büyük sayfalar dahil).
    pub fn translate(&self, virt: u64) -> Option<(u64, PageFlags)> {
        let [i4, i3, i2, i1] = indices(virt);
        unsafe {
            let e4 = *table(self.pml4).add(i4);
            if e4 & 1 == 0 {
                return None;
            }
            let e3 = *table(e4 & ADDR_MASK).add(i3);
            if e3 & 1 == 0 {
                return None;
            }
            if e3 & PageFlags::HUGE.0 != 0 {
                let base = e3 & 0x000F_FFFF_C000_0000;
                return Some((base + (virt & 0x3FFF_FFFF), PageFlags(e3 & !ADDR_MASK)));
            }
            let e2 = *table(e3 & ADDR_MASK).add(i2);
            if e2 & 1 == 0 {
                return None;
            }
            if e2 & PageFlags::HUGE.0 != 0 {
                let base = e2 & 0x000F_FFFF_FFE0_0000;
                return Some((base + (virt & 0x1F_FFFF), PageFlags(e2 & !ADDR_MASK)));
            }
            let e1 = *table(e2 & ADDR_MASK).add(i1);
            if e1 & 1 == 0 {
                return None;
            }
            Some((
                (e1 & ADDR_MASK) + (virt & 0xFFF),
                PageFlags(e1 & !ADDR_MASK),
            ))
        }
    }

    /// Kullanıcı yarısındaki tüm sayfaları ve tabloları serbest bırakır.
    ///
    /// `free_leaf`: her eşlenmiş kullanıcı sayfası için çağrılır (fiziksel adres).
    ///
    /// # Güvenlik
    /// Bu adres alanı artık hiçbir CPU'da etkin olmamalıdır.
    pub unsafe fn destroy_user(self, mut free_leaf: impl FnMut(u64)) {
        unsafe {
            let pml4 = table(self.pml4);
            for i4 in 0..256 {
                let e4 = *pml4.add(i4);
                if e4 & 1 == 0 {
                    continue;
                }
                let pdpt = table(e4 & ADDR_MASK);
                for i3 in 0..ENTRIES {
                    let e3 = *pdpt.add(i3);
                    if e3 & 1 == 0 || e3 & PageFlags::HUGE.0 != 0 {
                        continue;
                    }
                    let pd = table(e3 & ADDR_MASK);
                    for i2 in 0..ENTRIES {
                        let e2 = *pd.add(i2);
                        if e2 & 1 == 0 || e2 & PageFlags::HUGE.0 != 0 {
                            continue;
                        }
                        let pt = table(e2 & ADDR_MASK);
                        for i1 in 0..ENTRIES {
                            let e1 = *pt.add(i1);
                            if e1 & 1 != 0 && e1 & (PageFlags::DEVICE.0 | PageFlags::SHARED.0) == 0 {
                                free_leaf(e1 & ADDR_MASK);
                            } else if let Some(id) = swap_id(e1) {
                                super::swap::release(id);
                            }
                        }
                        frame::free(e2 & ADDR_MASK);
                    }
                    frame::free(e3 & ADDR_MASK);
                }
                frame::free(e4 & ADDR_MASK);
            }
            frame::free(self.pml4);
        }
    }

    /// İki adres alanının kullanıcı yarılarını (PML4 0..256) değiş tokuş eder.
    /// Kernel yarısı ve tablo kökleri yerinde kalır; `exec` bununla cr3'ü
    /// değiştirmeden yeni programa geçer.
    ///
    /// # Güvenlik
    /// Ardından etkin olan CPU'larda TLB temizlenmelidir.
    pub unsafe fn swap_user_half(&mut self, other: &mut PageTable) {
        unsafe {
            let a = table(self.pml4);
            let b = table(other.pml4);
            for i in 0..256 {
                core::ptr::swap(a.add(i), b.add(i));
            }
        }
    }

    /// Bu adres alanını etkin hale getirir.
    ///
    /// # Güvenlik
    /// Kernel eşlemeleri bu tabloda mevcut olmalıdır.
    pub unsafe fn activate(&self) {
        unsafe { cpu::write_cr3(self.pml4) };
    }
}

/// Kernel PML4'ünün fiziksel adresi.
pub static KERNEL_PML4: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// Kernel adres alanı üzerinde işlem yapar.
pub fn with_kernel<R>(f: impl FnOnce(&mut PageTable) -> R) -> R {
    static LOCK: spin::Mutex<()> = spin::Mutex::new(());
    crate::arch::without_interrupts(|| {
        let _g = LOCK.lock();
        let mut pt = PageTable::from_phys(KERNEL_PML4.load(core::sync::atomic::Ordering::Acquire));
        f(&mut pt)
    })
}

pub fn cache_flags(mode: CacheMode) -> PageFlags {
    mode.flags()
}

pub const fn page_align_down(x: u64) -> u64 {
    x & !(PAGE_SIZE as u64 - 1)
}

pub const fn page_align_up(x: u64) -> u64 {
    (x + PAGE_SIZE as u64 - 1) & !(PAGE_SIZE as u64 - 1)
}
