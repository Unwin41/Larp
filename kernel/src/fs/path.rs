//! Yol işlemleri. Yalnızca `alloc` kullanır (tools/hosttest ile test edilir).

use alloc::string::String;
use alloc::vec::Vec;

/// Göreli/mutlak yolu `cwd`'ye göre normalleştirir (`.` ve `..` çözülür).
pub fn normalize(cwd: &str, path: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    let full_iter = if path.starts_with('/') {
        "".split('/')
    } else {
        cwd.split('/')
    };
    for p in full_iter.chain(path.split('/')) {
        match p {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            p => parts.push(p),
        }
    }
    let mut s = String::from("/");
    s.push_str(&parts.join("/"));
    s
}
