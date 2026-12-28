//! initramfs: USTAR arşivini ramfs'e açar.

use alloc::sync::Arc;

use super::{FileType, Inode};
use super::ramfs::RamInode;

fn octal(field: &[u8]) -> usize {
    field
        .iter()
        .take_while(|&&b| b != 0 && b != b' ')
        .fold(0, |acc, &b| {
            if (b'0'..=b'7').contains(&b) {
                acc * 8 + (b - b'0') as usize
            } else {
                acc
            }
        })
}

fn cstr(field: &[u8]) -> &str {
    let end = field.iter().position(|&b| b == 0).unwrap_or(field.len());
    core::str::from_utf8(&field[..end]).unwrap_or("")
}

/// Arşivi `root` altına açar; oluşturulan dosya sayısını döner.
/// Dosya içerikleri kopyalanmaz, arşivdeki yerlerinden okunur.
pub fn unpack(data: &'static [u8], root: &Arc<RamInode>) -> usize {
    let mut off = 0;
    let mut count = 0;
    while off + 512 <= data.len() {
        let h = &data[off..off + 512];
        if h.iter().all(|&b| b == 0) {
            break;
        }
        let name = cstr(&h[0..100]);
        let prefix = if &h[257..262] == b"ustar" {
            cstr(&h[345..500])
        } else {
            ""
        };
        let size = octal(&h[124..136]);
        let kind = h[156];
        let mut full = alloc::string::String::new();
        if !prefix.is_empty() {
            full.push_str(prefix);
            full.push('/');
        }
        full.push_str(name);
        let path = full.trim_start_matches("./").trim_matches('/');

        let body = off + 512;
        if !path.is_empty() {
            // Üst dizinleri oluştur.
            let mut dir = root.clone();
            let comps: alloc::vec::Vec<&str> = path.split('/').filter(|c| !c.is_empty()).collect();
            let (last, parents) = comps.split_last().unwrap();
            let mut ok = true;
            for c in parents {
                match dir.create_child(c, FileType::Directory) {
                    Ok(d) => dir = d,
                    Err(_) => {
                        ok = false;
                        break;
                    }
                }
            }
            if ok {
                // Arşivdeki kip ve sahiplik korunur.
                let mode = octal(&h[100..108]) as u32 & larp_abi::mode::ALL;
                let uid = octal(&h[108..116]) as u32;
                let gid = octal(&h[116..124]) as u32;
                match kind {
                    b'5' => {
                        if let Ok(d) = dir.create_child(last, FileType::Directory) {
                            let _ = d.set_attr(Some(mode), Some(uid), Some(gid));
                        }
                    }
                    b'0' | 0 => {
                        if let Ok(f) = dir.create_child(last, FileType::File) {
                            let end = (body + size).min(data.len());
                            f.set_static(&data[body..end]);
                            let _ = f.set_attr(Some(mode), Some(uid), Some(gid));
                            count += 1;
                        }
                    }
                    b'2' => {
                        let target = cstr(&h[157..257]);
                        if let Ok(l) = dir.create_child(last, FileType::Symlink) {
                            l.set_contents(target.as_bytes());
                            let _ = l.set_attr(None, Some(uid), Some(gid));
                        }
                    }
                    _ => {}
                }
            }
        }
        off = body + size.div_ceil(512) * 512;
    }
    count
}
