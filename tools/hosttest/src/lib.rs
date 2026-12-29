//! Ana makinede (`cargo test`) çalışan birim testleri.
//!
//! Larp'ın yalnızca `core`/`alloc` kullanan modülleri buraya `#[path]` ile
//! olduğu gibi alınır; böylece QEMU açmadan saniyeler içinde denenebilir.
//! Çalıştırma: `make unit` (ya da bu dizinde `cargo test --target <ana makine>`).

#![allow(dead_code)]

extern crate alloc;
// gui modülleri liblarp'a `larp::` adıyla ulaşır; burada bu kasanın kendisi.
extern crate self as larp;
extern crate self as gui;

/// Test edilen modüller metinleri `crate::dil` ile seçer.
pub use larp_abi::dil;
#[path = "../../../kernel/src/net/frag.rs"]
pub mod frag;
#[path = "../../../kernel/src/net/dhcpwire.rs"]
pub mod dhcpwire;
#[path = "../../../kernel/src/net/ip6wire.rs"]
pub mod ip6wire;
#[path = "../../../kernel/src/net/dnswire.rs"]
pub mod dnswire;
#[path = "../../../kernel/src/net/checksum.rs"]
pub mod checksum;
#[path = "../../../kernel/src/fs/fatname.rs"]
pub mod fatname;
#[path = "../../../kernel/src/fs/paged.rs"]
pub mod paged;
#[path = "../../../kernel/src/fs/path.rs"]
pub mod path;
#[path = "../../../userspace/liblarp/src/math.rs"]
pub mod math;
#[path = "../../../userspace/liblarp/src/regex.rs"]
pub mod regex;

#[path = "../../../kernel/src/aml/mod.rs"]
pub mod aml;

#[path = "../../../userspace/liblarp/src/http.rs"]
pub mod http;
#[path = "../../../userspace/liblarp/src/web/mod.rs"]
pub mod web;
#[path = "../../../userspace/liblarp/src/prefix.rs"]
pub mod prefix;
#[path = "../../../userspace/liblarp/src/brotli.rs"]
pub mod brotli;
#[path = "../../../userspace/liblarp/src/deflate.rs"]
pub mod deflate;
#[path = "../../../userspace/liblarp/src/audio.rs"]
pub mod audio;
#[path = "../../../userspace/gui/src/gfx.rs"]
pub mod gfx;
#[path = "../../../userspace/gui/src/text.rs"]
pub mod text;
#[path = "../../../userspace/gui/src/webview.rs"]
pub mod webview;
#[path = "../../../kernel/src/drivers/glyphs.rs"]
mod glyphs;
#[path = "../../../userspace/gui/src/svg.rs"]
pub mod svg;
#[path = "../../../userspace/gui/src/tuval.rs"]
pub mod tuval;
#[path = "../../../userspace/gui/src/gif.rs"]
pub mod gif;
#[path = "../../../userspace/gui/src/webp.rs"]
pub mod webp;
#[path = "../../../userspace/gui/src/webp_tablo.rs"]
mod webp_tablo;
#[path = "../../../userspace/gui/src/woff.rs"]
pub mod woff;
#[path = "../../../userspace/gui/src/ttf.rs"]
pub mod ttf;
#[path = "../../../userspace/gui/src/image.rs"]
pub mod image;
#[path = "../../../userspace/gui/src/jpeg.rs"]
pub mod jpeg;
#[path = "../../../userspace/gui/src/cff.rs"]
pub mod cff;
#[path = "../../../userspace/gui/src/pdf/mod.rs"]
pub mod pdf;

/// Yukarıdaki modüllerin Larp'a bağlı küçük parçalarının ana makine karşılıkları
#[path = "shim.rs"]
mod shim;
pub use shim::{disk, fs, mm, sync, time};

/// Çekirdeğin TCP'si, benzetimli bir hat üzerinde
#[path = "net_mod.rs"]
pub mod net;

/// liblarp::crypto alt modülleri (mod.rs liblarp'a bağlı olduğundan tek tek)
#[path = "crypto_mod.rs"]
pub mod crypto;

/// Çekirdeğin rastgele üreteci (crate::rng) donanımdan bağımsız kısmı
#[path = "rng_mod.rs"]
pub mod rng;

/// liblarp::tls'in Larp'tan bağımsız parçaları
#[path = "tls_mod.rs"]
pub mod tls;

#[path = "../../../userspace/liblarp/src/ssh/mod.rs"]
pub mod ssh;
#[path = "../../../userspace/liblarp/src/ws.rs"]
pub mod ws;

#[path = "../../../userspace/liblarp/src/linediff.rs"]
pub mod linediff;
/// liblarp::git, Linux'un dosya sistemi üzerinde
#[path = "git_mod.rs"]
pub mod git;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod crypto_tests;
#[cfg(test)]
mod rng_tests;
#[cfg(test)]
mod image_tests;
#[cfg(test)]
mod pdf_tests;
#[cfg(test)]
mod audio_tests;
#[cfg(test)]
mod ttf_tests;
#[cfg(test)]
mod tls_tests;
#[cfg(test)]
mod ssh_tests;
#[cfg(test)]
mod brotli_tests;
#[cfg(test)]
mod webp_tests;
#[cfg(test)]
mod deflate_tests;
#[cfg(test)]
mod http_tests;
#[cfg(test)]
mod web_tests;
#[cfg(test)]
mod page_tests;
#[cfg(test)]
mod aml_tests;
#[cfg(test)]
mod tcp_tests;
#[cfg(test)]
mod js_tests;
#[cfg(test)]
mod betik_tests;
#[cfg(test)]
mod ws_tests;
