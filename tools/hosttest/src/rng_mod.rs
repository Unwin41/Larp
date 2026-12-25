//! Çekirdeğin rng alt modülü, dosya yoluyla. Kullandığı ilkeller çekirdekte de
//! liblarp::crypto'nun aynı dosyalarıdır.

pub use crate::crypto::{chacha20poly1305, sha2};

#[path = "../../../kernel/src/rng/csprng.rs"]
pub mod csprng;
