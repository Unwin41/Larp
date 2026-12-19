//! Masaüstü panosu: kopyala / kes / yapıştır. Bütün uygulamalar `masa`
//! sürecinde çalıştığı için süreç içi bir metin yeterli.

use alloc::string::String;

use crate::sync::Mutex;

static CLIP: Mutex<String> = Mutex::new(String::new());

/// Panoya metin koyar
pub fn set(text: &str) {
    let mut c = CLIP.lock();
    c.clear();
    c.push_str(text);
}

/// Panodaki metin (boş olabilir)
pub fn get() -> String {
    CLIP.lock().clone()
}
