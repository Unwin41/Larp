use std::fmt::Write;
use std::path::PathBuf;

/// Hata kodu (error code) iten CPU istisnaları.
const HAS_ERROR_CODE: [u8; 10] = [8, 10, 11, 12, 13, 14, 17, 21, 29, 30];

/// 256 kesme vektörü için giriş stub'larını üretir.
/// Her stub (gerekirse) sahte hata kodu ve vektör numarasını iter, ortak girişe atlar.
fn generate_isr_stubs() -> String {
    let mut s = String::new();
    writeln!(s, ".section .text.isr, \"ax\"").unwrap();
    for v in 0..256u32 {
        writeln!(s, ".p2align 4").unwrap();
        writeln!(s, "isr_stub_{v}:").unwrap();
        if !HAS_ERROR_CODE.contains(&(v as u8)) || v > 31 {
            writeln!(s, "    push 0").unwrap();
        }
        writeln!(s, "    push {v}").unwrap();
        writeln!(s, "    jmp isr_common").unwrap();
    }
    writeln!(s, ".section .rodata.isr, \"a\"").unwrap();
    writeln!(s, ".p2align 3").unwrap();
    writeln!(s, ".global isr_stub_table").unwrap();
    writeln!(s, "isr_stub_table:").unwrap();
    for v in 0..256u32 {
        writeln!(s, "    .quad isr_stub_{v}").unwrap();
    }
    s
}

fn main() {
    let dir = std::env::var("CARGO_MANIFEST_DIR").unwrap();
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    std::fs::write(out.join("isr_stubs.s"), generate_isr_stubs()).unwrap();

    println!("cargo:rustc-link-arg=-T{dir}/linker.ld");
    println!("cargo:rustc-link-arg=--no-dynamic-linker");
    println!("cargo:rerun-if-changed=linker.ld");
    println!("cargo:rerun-if-changed=build.rs");
}
