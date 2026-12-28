//! SSH 2 (RFC 4251-4254): istemci ve sunucunun ortak protokolü.
//!
//! - `wire`: ileti alanları, base64
//! - `keys`: anahtar dosyaları, imzalar, parmak izleri
//! - `transport`: anahtar değişimi ve şifreli paketler
//! - `link`: kimlik doğrulama ve kanallar
//! - `sftp`: dosya aktarımı (SFTP 3)
//!
//! Bu modüller `core`/`alloc` ve `crate::crypto` dışında bir şey bilmez; ana
//! makine testleri onları gerçek bir OpenSSH'e karşı da dener.

pub mod keys;
pub mod link;
pub mod sftp;
pub mod transport;
pub mod wire;

pub use link::{Item, Link, Proof};
pub use transport::{Error, Transport};
