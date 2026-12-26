//! `freefall-ui` — launches the Ann Freefall-Flash desktop window directly.

#[cfg(feature = "ui")]
fn main() {
    flash_freefall::cli::ui_main_entry();
}

#[cfg(not(feature = "ui"))]
fn main() {
    eprintln!("error: this build has no desktop UI; rebuild with default features (`cargo build`)");
    std::process::exit(2);
}
