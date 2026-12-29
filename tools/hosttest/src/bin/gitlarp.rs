//! Larp'ın git'i, ana makinede. `tools/gittest.py` bunu gerçek git'le karşılaştırır.

fn main() {
    larp_hosttest::dil::set_en(true);
    let args: Vec<String> = std::env::args().skip(1).collect();
    std::process::exit(larp_hosttest::git::main(&args));
}
