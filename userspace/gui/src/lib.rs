//! Larp grafik arayüz kütüphanesi.
//!
//! - [`gfx`]: piksel tamponu ([`gfx::Canvas`]), şekiller, yazı çizimi
//! - [`ttf`], [`text`]: TrueType okuyucu/çizici ve orantılı yazı yerleşimi
//! - [`theme`], [`icons`]: masaüstünün renkleri, ölçüleri ve simgeleri
//! - [`image`], [`jpeg`]: BMP/PNG/JPEG (temel, aşamalı, CMYK)/PPM çözücüler, PNG kodlayıcı, ölçekleme
//! - [`webview`]: web sayfası çizici
//! - [`svg`], [`gif`]: SVG çizici ve GIF çözücü
//! - [`widgets`]: düğme, metin kutusu, düzenleyici, liste, menü, iletişim kutuları
//! - [`app`]: pencere uygulaması arayüzü ([`app::App`]) ve olaylar
//! - [`proto`]: masaüstü sunucusu (`masa`) ile uygulamalar arasındaki
//!   pencere protokolü
//! - [`client`]: bir [`app::App`]'i ayrı bir süreç olarak masaüstünde
//!   çalıştıran istemci döngüsü ([`client::run`])

#![no_std]

extern crate alloc;

/// Kayan nokta matematiği (sin, cos, sqrt, ...) uygulamalar için
pub use libm;

pub mod app;
pub mod cff;
pub mod client;
pub mod gfx;
pub mod gif;
pub mod icons;
pub mod image;
pub mod jpeg;
pub mod pdf;
pub mod proto;
pub mod svg;
pub mod text;
pub mod theme;
pub mod ttf;
pub mod tuval;
pub mod webp;
mod webp_tablo;
pub mod webview;
pub mod widgets;
pub mod woff;

#[path = "../../../kernel/src/drivers/glyphs.rs"]
#[allow(dead_code)]
mod glyphs;

pub use app::{Action, App, AppKind, Ctx, KeyEv, MouseEv, MouseKind, key};
pub use gfx::{Canvas, Font, Rect, Style};
pub use icons::Icon;
