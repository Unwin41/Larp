//! Grafik arayüz kitaplığı: çizim katmanı, renk paleti, giriş olayları ve
//! bileşenler (düğme, kaydırıcı, anahtar, seçenek grubu, metin kutusu, liste,
//! kaydırma çubuğu). `masa` ve onun uygulamaları bunu kullanır.

pub mod clipboard;
pub mod event;
pub mod gfx;
pub mod theme;
pub mod ttf;
pub mod widgets;

#[path = "../../../../kernel/src/drivers/glyphs.rs"]
#[allow(dead_code)]
mod glyphs;
