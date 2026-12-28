//! Arayüz dili: metinler Türkçe ve İngilizce yan yana yazılır, hangisinin
//! kullanılacağı programın dil ayarıyla çalışma anında seçilir.
//!
//! ```ignore
//! dil!("Kaydet", "Save")
//! dil!(println!("{n} dosya" => "{n} files"))
//! dil!(write!(f, "sayfa {}" => "page {}", self.page))
//! ```
//!
//! Ayarı `larp` kütüphanesi program başlarken okur (`larp::dil`); çekirdek
//! hiç ayarlamaz ve Türkçe kalır.

use core::sync::atomic::{AtomicBool, Ordering};

static ENGLISH: AtomicBool = AtomicBool::new(false);

/// Metinler İngilizce mi yazılacak
#[inline]
pub fn en() -> bool {
    ENGLISH.load(Ordering::Relaxed)
}

pub fn set_en(on: bool) {
    ENGLISH.store(on, Ordering::Relaxed);
}

/// Geçerli dildeki metin; bkz. modül açıklaması
#[macro_export]
macro_rules! dil {
    ($tr:expr, $en:literal) => {
        if $crate::dil::en() { $en } else { $tr }
    };
    ($($m:ident)::+ ! ($tr:literal => $en:literal $($rest:tt)*)) => {
        if $crate::dil::en() { $($m)::+!($en $($rest)*) } else { $($m)::+!($tr $($rest)*) }
    };
    ($($m:ident)::+ ! ($to:expr, $tr:literal => $en:literal $($rest:tt)*)) => {
        if $crate::dil::en() { $($m)::+!($to, $en $($rest)*) } else { $($m)::+!($to, $tr $($rest)*) }
    };
}
