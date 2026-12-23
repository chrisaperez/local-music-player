//! `cargo run -p mp-library --example demo_library -- <folder>` writes a made-up
//! 48-track library to `<folder>/music`. Open it with
//! `MP_LIBRARY=<folder>/music MP_DATA_DIR=<folder>/data cargo run -p mp-app`.

#[path = "../tests/common/demo.rs"]
mod demo;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let Some(out) = std::env::args_os().nth(1) else {
        eprintln!("usage: demo_library <folder>");
        std::process::exit(2);
    };
    demo::build(out.as_ref())
}
