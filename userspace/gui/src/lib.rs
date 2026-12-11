//! Larp grafik arayüz kütüphanesi.
//!
//! - [`gfx`]: piksel tamponu ([`gfx::Canvas`]), şekiller, yazı çizimi
//! - [`theme`], [`icons`]: masaüstünün renkleri, ölçüleri ve simgeleri
//! - [`app`]: pencere uygulaması arayüzü ([`app::App`]) ve olaylar
//! - [`proto`]: masaüstü sunucusu (`masa`) ile uygulamalar arasındaki
//!   pencere protokolü
//! - [`client`]: bir [`app::App`]'i ayrı bir süreç olarak masaüstünde
//!   çalıştıran istemci döngüsü ([`client::run`])

#![no_std]

extern crate alloc;

pub mod app;
pub mod client;
pub mod gfx;
pub mod icons;
pub mod proto;
pub mod theme;

#[path = "../../../kernel/src/drivers/glyphs.rs"]
#[allow(dead_code)]
mod glyphs;

pub use app::{Action, App, AppKind, Ctx, KeyEv, MouseEv, MouseKind, key};
pub use gfx::{Canvas, Font, Rect};
pub use icons::Icon;
