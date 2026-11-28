//! `gor-area`: build, plan and verify real-terrain exercise packs for areas of Ukraine.

fn main() {
    std::process::exit(gor_area::cli::main_with_args(std::env::args().collect()));
}
